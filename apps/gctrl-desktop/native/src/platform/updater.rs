//! Updates from a feed of signed `.zip` releases (desktop-gpui.md § Updates).
//!
//! 1. At launch and every 4 h, a packaged build reads `latest.json` from the
//!    feed over HTTPS. A packaged build runs from a `.app` bundle whose
//!    signature has a stable designated requirement; a bare binary or an
//!    ad-hoc signed bundle never checks, and neither does `GCTRL_UPDATES=0`.
//! 2. The feed's `version` must be `major.minor.patch` in ASCII digits and
//!    higher than the running version. The release is downloaded, its
//!    SHA-256 checked, and the bundle extracted with `ditto` into
//!    `<cache>/update/`, a 0700 directory whose name never comes from the
//!    feed.
//! 3. The extracted bundle must carry the feed's version as its
//!    `CFBundleShortVersionString`, pass `codesign --verify --deep --strict`
//!    and satisfy the running app's designated requirement.
//! 4. At quit the same checks run again, immediately before the staged
//!    bundle replaces the installed one.

use regex::Regex;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

pub const FEED_URL: &str = "https://updates.gctrl.dev/mac/latest.json";
pub const CHECK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);
/// The staging directory under the cache; fixed, never from the feed.
pub const STAGING_DIR: &str = "update";
/// The staged bundle's name inside the staging directory.
pub const STAGED_APP: &str = "gctrl.app";

static RELEASE_VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+$").expect("static regex"));

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub version: String,
    /// HTTPS URL of the zipped `gctrl.app`.
    pub url: String,
    pub sha256: String,
}

/// The running bundle of a packaged build and its designated requirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packaged {
    pub bundle: PathBuf,
    pub requirement: String,
}

/// A verified release waiting in the staging directory for quit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub bundle: PathBuf,
    pub version: String,
    /// The running app's designated requirement the bundle must satisfy.
    pub requirement: String,
}

pub fn should_check(packaged: bool, env: Option<&str>) -> bool {
    packaged && env != Some("0")
}

/// A release version: exactly `major.minor.patch` in ASCII digits.
pub fn valid_version(v: &str) -> bool {
    v.len() <= 32 && RELEASE_VERSION.is_match(v)
}

fn parts(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim_start_matches('v').split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    Some((
        it.next()??,
        it.next().flatten().unwrap_or(0),
        it.next().flatten().unwrap_or(0),
    ))
}

/// `candidate` is a higher `major.minor.patch` than `current`.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    match (parts(current), parts(candidate)) {
        (Some(a), Some(b)) => b > a,
        _ => false,
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The running bundle (`…/gctrl.app`) from the executable path.
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let app = exe.parent()?.parent()?.parent()?;
    (app.extension()? == "app").then(|| app.to_path_buf())
}

/// The requirement in `codesign -d -r-` output; `None` for an ad-hoc
/// signature, whose requirement is only its own cdhash.
pub fn parse_requirement(codesign_output: &str) -> Option<String> {
    let req = codesign_output
        .lines()
        .find_map(|l| l.trim().strip_prefix("designated => "))?
        .trim()
        .to_string();
    (!req.is_empty() && !req.starts_with("cdhash")).then_some(req)
}

/// The `designated => …` requirement of a signed bundle; `None` when the
/// bundle is ad-hoc signed or unsigned.
pub fn designated_requirement(app: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/codesign")
        .args(["-d", "-r-"])
        .arg(app)
        .output()
        .ok()?;
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    parse_requirement(&text)
}

/// The update rule for the running executable: a packaged build is a `.app`
/// bundle with a stable designated requirement. A bare binary (`cargo run`)
/// or an ad-hoc signed bundle is a dev build and returns `None`.
pub fn packaged(exe: &Path) -> Option<Packaged> {
    let bundle = bundle_of(exe)?;
    let requirement = designated_requirement(&bundle)?;
    Some(Packaged {
        bundle,
        requirement,
    })
}

/// The staged bundle is intact and from the running app's signer.
pub fn verify(staged: &Path, requirement: &str) -> Result<(), String> {
    let strict = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(staged)
        .status()
        .map_err(|e| e.to_string())?;
    if !strict.success() {
        return Err("signature does not verify".into());
    }
    let same_signer = Command::new("/usr/bin/codesign")
        .arg("--verify")
        .arg(format!("-R={requirement}"))
        .arg(staged)
        .status()
        .map_err(|e| e.to_string())?;
    if !same_signer.success() {
        return Err("signed by a different identity than the running app".into());
    }
    Ok(())
}

/// `CFBundleShortVersionString` of a bundle.
pub fn bundle_version(app: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The bundle's version is the release the feed named, and newer than the
/// running app: no downgrade and no reinstall of the same version.
pub fn check_version(bundle: Option<&str>, expected: &str, current: &str) -> Result<(), String> {
    let v = bundle.ok_or("the bundle has no CFBundleShortVersionString")?;
    if !valid_version(v) {
        return Err(format!("bundle version {v:?} is not major.minor.patch"));
    }
    if v != expected {
        return Err(format!("bundle is version {v}; the feed named {expected}"));
    }
    if !is_newer(current, v) {
        return Err(format!("bundle version {v} is not newer than {current}"));
    }
    Ok(())
}

/// Every check a staged bundle must pass: its version, then its signature.
/// Runs after extraction and again immediately before the install.
pub fn check_staged(staged: &Staged, current: &str) -> Result<(), String> {
    check_version(
        bundle_version(&staged.bundle).as_deref(),
        &staged.version,
        current,
    )?;
    verify(&staged.bundle, &staged.requirement)
}

/// The feed's release when it is a valid version newer than `current`.
pub fn newer_release(current: &str, release: Release) -> Result<Option<Release>, String> {
    if !valid_version(&release.version) {
        return Err(format!(
            "feed version {:?} is not major.minor.patch",
            release.version
        ));
    }
    if !is_newer(current, &release.version) {
        return Ok(None);
    }
    if !release.url.starts_with("https://") {
        return Err("release URL is not HTTPS".into());
    }
    Ok(Some(release))
}

/// Empty `<cache_dir>/update` and recreate it with mode 0700. A symlink or
/// file in its place is removed, never followed.
pub fn prepare_staging(cache_dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(cache_dir)?;
    let dir = cache_dir.join(STAGING_DIR);
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(&dir)?,
        Ok(_) => std::fs::remove_file(&dir)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    // `create`, not `create_dir_all`: fails if something recreated it.
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    Ok(dir)
}

/// HTTPS only, through rustls with the bundled Mozilla roots.
fn feed_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .https_only(true)
        .build()
        .into()
}

fn fetch(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    if resp.status().as_u16() != 200 {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    resp.body_mut()
        .with_config()
        .limit(512 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

/// Check the feed; download, verify and stage a newer release. Returns the
/// staged release, or `None` when up to date.
pub fn check_and_stage(
    current: &str,
    running: &Packaged,
    cache_dir: &Path,
) -> Result<Option<Staged>, String> {
    let agent = feed_agent();
    let release: Release =
        serde_json::from_slice(&fetch(&agent, FEED_URL)?).map_err(|e| format!("feed: {e}"))?;
    let Some(release) = newer_release(current, release)? else {
        return Ok(None);
    };
    let zip = fetch(&agent, &release.url)?;
    if sha256_hex(&zip) != release.sha256.to_ascii_lowercase() {
        return Err("download does not match the feed's SHA-256".into());
    }
    let dir = prepare_staging(cache_dir).map_err(|e| format!("staging: {e}"))?;
    let zip_path = dir.join("gctrl.zip");
    std::fs::write(&zip_path, &zip).map_err(|e| e.to_string())?;
    let ok = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(&zip_path)
        .arg(&dir)
        .status()
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&zip_path);
    if !ok.success() {
        return Err("ditto could not extract the release".into());
    }
    let staged = Staged {
        bundle: dir.join(STAGED_APP),
        version: release.version,
        requirement: running.requirement.clone(),
    };
    check_staged(&staged, current)?;
    Ok(Some(staged))
}

/// At quit: check the staged bundle again, then replace `installed` with
/// it once this process exits.
pub fn install_at_quit(staged: &Staged, installed: &Path, current: &str) -> Result<(), String> {
    check_staged(staged, current)?;
    install_after_exit(&staged.bundle, installed, false).map_err(|e| e.to_string())
}

/// Replace `installed` with `staged` once this process exits, then open it
/// when `relaunch` is set.
pub fn install_after_exit(staged: &Path, installed: &Path, relaunch: bool) -> std::io::Result<()> {
    let pid = std::process::id();
    let old = installed.with_extension("app.old");
    let script = format!(
        "while kill -0 {pid} 2>/dev/null; do sleep 0.2; done; rm -rf {old}; mv {inst} {old} && mv {staged} {inst} && rm -rf {old}{open}",
        old = sh_quote(&old),
        inst = sh_quote(installed),
        staged = sh_quote(staged),
        open = if relaunch {
            format!("; /usr/bin/open {}", sh_quote(installed))
        } else {
            String::new()
        },
    );
    Command::new("/bin/sh").arg("-c").arg(script).spawn()?;
    Ok(())
}

fn sh_quote(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_builds_and_opt_out_never_check() {
        assert!(!should_check(false, None));
        assert!(!should_check(true, Some("0")));
        assert!(should_check(true, None));
    }

    #[test]
    fn compares_versions_numerically() {
        assert!(is_newer("0.1.0", "0.2.0"));
        assert!(is_newer("0.9.9", "0.10.0"));
        assert!(is_newer("v1.2.3", "1.2.4"));
        assert!(!is_newer("1.2.3", "1.2.3"));
        assert!(!is_newer("1.2.3", "1.2.3-beta.1"));
        assert!(!is_newer("1.2.3", "1.1.9"));
        assert!(!is_newer("1.2.3", "garbage"));
    }

    #[test]
    fn hashes_hex_lowercase() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn bundle_of_finds_the_app_dir() {
        assert_eq!(
            bundle_of(Path::new("/Applications/gctrl.app/Contents/MacOS/gctrl")),
            Some(PathBuf::from("/Applications/gctrl.app"))
        );
        assert_eq!(bundle_of(Path::new("/tmp/target/debug/gctrl")), None);
    }

    #[test]
    fn quotes_paths_for_sh() {
        assert_eq!(sh_quote(Path::new("/a b/it's.app")), r"'/a b/it'\''s.app'");
    }

    fn release(version: &str) -> Release {
        Release {
            version: version.into(),
            url: "https://updates.gctrl.dev/mac/gctrl-x-mac.zip".into(),
            sha256: "00".into(),
        }
    }

    #[test]
    fn the_feed_agent_speaks_tls_and_refuses_plain_http() {
        use std::io::Read as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let first_byte = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut b = [0u8; 1];
            conn.read_exact(&mut b).map(|_| b[0]).ok()
        });
        let err = fetch(
            &feed_agent(),
            &format!("https://127.0.0.1:{port}/latest.json"),
        );
        assert!(err.is_err());
        // 0x16: a TLS handshake record (the ClientHello).
        assert_eq!(first_byte.join().unwrap(), Some(0x16));
        let plain = fetch(&feed_agent(), "http://127.0.0.1:9/latest.json").unwrap_err();
        assert!(plain.to_lowercase().contains("https"), "{plain}");
    }

    #[test]
    fn a_release_version_is_exactly_three_ascii_numbers() {
        assert!(valid_version("1.2.3"));
        assert!(valid_version("10.20.300"));
        for bad in [
            "9.9.9/../../../LaunchAgents",
            "../1.2.3",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-beta.1",
            "1.2.3\n",
            " 1.2.3",
            "1.2.3/",
            "١.٢.٣",
            "",
        ] {
            assert!(!valid_version(bad), "{bad:?}");
        }
        assert!(!valid_version(&format!("1.2.{}", "9".repeat(40))));
    }

    #[test]
    fn a_feed_version_with_a_path_is_refused_before_any_download() {
        let err = newer_release("0.1.0", release("9.9.9/../../../LaunchAgents")).unwrap_err();
        assert!(err.starts_with("feed version"), "{err}");
    }

    #[test]
    fn only_a_newer_https_release_is_taken() {
        assert_eq!(newer_release("0.1.0", release("0.1.0")), Ok(None));
        assert_eq!(newer_release("0.2.0", release("0.1.9")), Ok(None));
        assert_eq!(
            newer_release("0.1.0", release("0.2.0")),
            Ok(Some(release("0.2.0")))
        );
        let mut http = release("0.2.0");
        http.url = "http://updates.gctrl.dev/x.zip".into();
        assert!(newer_release("0.1.0", http).is_err());
    }

    #[test]
    fn the_bundle_must_be_the_named_release_and_newer() {
        assert_eq!(check_version(Some("0.2.0"), "0.2.0", "0.1.0"), Ok(()));
        // A downgrade or a reinstall of the running version.
        assert!(check_version(Some("0.1.0"), "0.1.0", "0.1.0").is_err());
        assert!(check_version(Some("0.0.9"), "0.0.9", "0.1.0").is_err());
        // The bundle is not what the feed named.
        assert!(check_version(Some("0.1.5"), "0.2.0", "0.1.0").is_err());
        assert!(check_version(Some("0.2.0-rc1"), "0.2.0-rc1", "0.1.0").is_err());
        assert!(check_version(None, "0.2.0", "0.1.0").is_err());
    }

    #[test]
    fn reads_the_short_version_from_info_plist() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path(), "0.3.1");
        assert_eq!(bundle_version(&app).as_deref(), Some("0.3.1"));
        assert_eq!(bundle_version(&tmp.path().join("missing.app")), None);
    }

    fn fake_app(dir: &Path, version: &str) -> PathBuf {
        let app = dir.join("gctrl.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>"#
            ),
        )
        .unwrap();
        app
    }

    #[test]
    fn a_staged_bundle_is_checked_for_version_then_signature() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path(), "0.0.1");
        let staged = Staged {
            bundle: app.clone(),
            version: "0.0.1".into(),
            requirement: "anchor apple generic".into(),
        };
        let err = check_staged(&staged, "0.1.0").unwrap_err();
        assert!(err.contains("not newer"), "{err}");
        let newer = fake_app(&tmp.path().join("n"), "9.0.0");
        let staged = Staged {
            bundle: newer,
            version: "9.0.0".into(),
            ..staged
        };
        // Unsigned: refused even though the version is right.
        assert_eq!(
            check_staged(&staged, "0.1.0"),
            Err("signature does not verify".into())
        );
        let installed = tmp.path().join("installed.app");
        assert!(install_at_quit(&staged, &installed, "0.1.0").is_err());
    }

    #[test]
    fn staging_is_a_fresh_0700_directory_with_a_fixed_name() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let dir = prepare_staging(&cache).unwrap();
        assert_eq!(dir, cache.join("update"));
        std::fs::write(dir.join("leftover"), "x").unwrap();
        let dir = prepare_staging(&cache).unwrap();
        assert!(!dir.join("leftover").exists());
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn staging_removes_a_symlink_without_touching_its_target() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, cache.join("update")).unwrap();
        let dir = prepare_staging(&cache).unwrap();
        assert!(outside.join("keep").exists());
        assert!(!std::fs::symlink_metadata(&dir).unwrap().is_symlink());
    }

    #[test]
    fn an_ad_hoc_or_unsigned_bundle_is_not_packaged() {
        assert_eq!(
            parse_requirement(
                "Executable=/x/gctrl.app/Contents/MacOS/gctrl\ndesignated => cdhash H\"0123\"\n"
            ),
            None
        );
        assert_eq!(
            parse_requirement(
                "designated => identifier \"dev.gctrl.app\" and anchor apple generic\n"
            )
            .as_deref(),
            Some("identifier \"dev.gctrl.app\" and anchor apple generic")
        );
        assert_eq!(parse_requirement("code object is not signed at all"), None);
        // A bare binary is a dev build; so is an unsigned bundle.
        assert_eq!(packaged(Path::new("/tmp/target/debug/gctrl")), None);
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path(), "0.1.0");
        std::fs::write(app.join("Contents/MacOS/gctrl"), "").unwrap();
        assert_eq!(packaged(&app.join("Contents/MacOS/gctrl")), None);
    }
}
