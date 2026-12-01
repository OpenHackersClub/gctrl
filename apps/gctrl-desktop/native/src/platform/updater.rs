//! Updates from a feed of signed `.zip` releases (desktop-gpui.md § Updates).
//!
//! 1. At launch and every 4 h, a packaged build reads `latest.json` from the
//!    feed. Dev builds and `GCTRL_UPDATES=0` never check.
//! 2. A newer release is downloaded, its SHA-256 checked, and the bundle
//!    extracted with `ditto`.
//! 3. The extracted bundle must pass `codesign --verify --deep --strict` and
//!    satisfy the running app's designated requirement, so only a bundle from
//!    the same signer installs. An ad-hoc signed running app has no stable
//!    requirement and never installs updates.
//! 4. The staged bundle replaces the installed one when the operator chooses
//!    "Restart to update", or at the next quit.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const FEED_URL: &str = "https://updates.gctrl.dev/mac/latest.json";
pub const CHECK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub version: String,
    /// HTTPS URL of the zipped `gctrl.app`.
    pub url: String,
    pub sha256: String,
}

pub fn should_check(packaged: bool, env: Option<&str>) -> bool {
    packaged && env != Some("0")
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
    let req = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("designated => "))?
        .trim()
        .to_string();
    // An ad-hoc signature's requirement is only its own cdhash.
    (!req.starts_with("cdhash")).then_some(req)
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
/// staged bundle and its version, or `None` when up to date.
pub fn check_and_stage(
    current: &str,
    running_app: &Path,
    cache_dir: &Path,
) -> Result<Option<(PathBuf, String)>, String> {
    let requirement = designated_requirement(running_app)
        .ok_or("the running app is not Developer ID signed; updates are disabled")?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into();
    let release: Release =
        serde_json::from_slice(&fetch(&agent, FEED_URL)?).map_err(|e| format!("feed: {e}"))?;
    if !is_newer(current, &release.version) {
        return Ok(None);
    }
    if !release.url.starts_with("https://") {
        return Err("release URL is not HTTPS".into());
    }
    let zip = fetch(&agent, &release.url)?;
    if sha256_hex(&zip) != release.sha256.to_ascii_lowercase() {
        return Err("download does not match the feed's SHA-256".into());
    }
    let dir = cache_dir.join(format!("update-{}", release.version));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let zip_path = dir.join("gctrl.zip");
    std::fs::write(&zip_path, &zip).map_err(|e| e.to_string())?;
    let ok = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(&zip_path)
        .arg(&dir)
        .status()
        .map_err(|e| e.to_string())?;
    if !ok.success() {
        return Err("ditto could not extract the release".into());
    }
    let staged = dir.join("gctrl.app");
    verify(&staged, &requirement)?;
    Ok(Some((staged, release.version)))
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
}
