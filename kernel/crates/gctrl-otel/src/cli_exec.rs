//! Limits on the `gh` and `wrangler` processes the kernel starts.
//!
//! `/api/github/exec` and `/api/wrangler/exec` forward a caller's argv to the
//! CLI so `gctrl gh exec …` and `gctrl wrangler exec …` cover the commands the
//! kernel has no typed route for. Every `gh`/`wrangler` child the kernel
//! starts, typed or passthrough, gets the environment from [`scrub_env`]: the
//! daemon's environment is cleared and only the variables the tool reads are
//! passed on, so the daemon's other secrets never reach the child.
//!
//! The passthrough routes also refuse, before anything runs:
//! - subcommands that print a credential (`gh auth token`, `wrangler auth`);
//! - subcommands that store something that runs later or write downloaded
//!   files to the kernel host (`gh alias set`, `gh extension install`,
//!   `gh config set editor`, `gh release download`, `wrangler dev`,
//!   `wrangler init`, ...);
//! - arguments that name a file in a credential location (`~/.ssh`,
//!   `~/.config`, `~/Library`, ...; see
//!   [`gctrl_core::path_guard::credential_location_reason`]);
//! - a `cwd` that is not an existing directory outside those locations.

use std::path::{Path, PathBuf};

use gctrl_core::path_guard;

/// The CLIs the kernel drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CliTool {
    Gh,
    Wrangler,
}

impl CliTool {
    pub(crate) fn bin(self) -> &'static str {
        match self {
            CliTool::Gh => "gh",
            CliTool::Wrangler => "wrangler",
        }
    }

    fn from_bin(bin: &str) -> Option<Self> {
        match bin {
            "gh" => Some(CliTool::Gh),
            "wrangler" => Some(CliTool::Wrangler),
            _ => None,
        }
    }
}

/// Variables every child keeps: locale, temp dir, TLS roots and proxies.
const BASE_ENV: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "TMPDIR",
    "TERM",
    "NO_COLOR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

/// Variables `gh` reads (see `gh help environment`), plus the SSH agent
/// socket that `git` uses when `gh` clones or pushes over SSH.
const GH_ENV: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GH_HOST",
    "GH_REPO",
    "GH_CONFIG_DIR",
    "GH_PROMPT_DISABLED",
    "GH_NO_UPDATE_NOTIFIER",
    "GH_NO_EXTENSION_UPDATE_NOTIFIER",
    "GH_SPINNER_DISABLED",
    "SSH_AUTH_SOCK",
];

/// Variables `wrangler` reads besides the `CLOUDFLARE_*` and `WRANGLER_*`
/// families, which pass by prefix.
const WRANGLER_ENV: &[&str] = &["NODE_EXTRA_CA_CERTS"];
const WRANGLER_ENV_PREFIXES: &[&str] = &["CLOUDFLARE_", "WRANGLER_"];

/// Clear `cmd`'s environment and pass on only what `bin` needs. `path` is the
/// `PATH` the child gets.
pub(crate) fn scrub_env(cmd: &mut tokio::process::Command, bin: &str, path: &std::ffi::OsStr) {
    cmd.env_clear();
    let tool = CliTool::from_bin(bin);
    let (names, prefixes): (&[&str], &[&str]) = match tool {
        Some(CliTool::Gh) => (GH_ENV, &[]),
        Some(CliTool::Wrangler) => (WRANGLER_ENV, WRANGLER_ENV_PREFIXES),
        None => (&[], &[]),
    };
    for (key, value) in std::env::vars_os() {
        let Some(k) = key.to_str() else { continue };
        let keep = BASE_ENV.contains(&k)
            || names.contains(&k)
            || prefixes.iter().any(|p| k.starts_with(p));
        if keep {
            cmd.env(&key, value);
        }
    }
    cmd.env("PATH", path);
}

/// Check a passthrough request. Returns the validated working directory.
pub(crate) fn check_request(
    tool: CliTool,
    args: &[String],
    cwd: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let home = path_guard::home_dir();
    let cwd = match cwd {
        Some(c) => Some(check_cwd(c, home.as_deref())?),
        None => None,
    };
    match tool {
        CliTool::Gh => check_gh(args)?,
        CliTool::Wrangler => check_wrangler(args)?,
    }
    let base = cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/"));
    check_path_args(args, &base, home.as_deref())?;
    Ok(cwd)
}

fn check_cwd(cwd: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let p = Path::new(cwd);
    if !p.is_absolute() {
        return Err(format!("cwd must be an absolute path, got {cwd:?}"));
    }
    let canon = std::fs::canonicalize(p).map_err(|_| format!("cwd {cwd:?} does not exist"))?;
    if !canon.is_dir() {
        return Err(format!("cwd {cwd:?} is not a directory"));
    }
    if let Some(reason) = path_guard::credential_location_reason(&canon, home) {
        return Err(format!("cwd refused: {reason}"));
    }
    Ok(canon)
}

fn refuse(what: &str, why: &str) -> Result<(), String> {
    Err(format!(
        "`{what}` is not available through the kernel: it {why}. Run it in a terminal instead."
    ))
}

/// First argument that is not a flag, and the arguments after it.
fn split_command(args: &[String]) -> Option<(&str, &[String])> {
    let pos = args.iter().position(|a| !a.starts_with('-'))?;
    Some((args[pos].as_str(), &args[pos + 1..]))
}

fn has_word(rest: &[String], word: &str) -> bool {
    rest.iter().any(|a| a == word)
}

fn has_flag(rest: &[String], long: &str, short: Option<char>) -> bool {
    rest.iter().any(|a| {
        a == long
            || a.strip_prefix(long).is_some_and(|v| v.starts_with('='))
            || short.is_some_and(|s| {
                // A short flag alone (`-t`) or in a cluster of short flags (`-at`).
                a.len() >= 2
                    && a.starts_with('-')
                    && !a.starts_with("--")
                    && a[1..].chars().all(|c| c.is_ascii_alphabetic())
                    && a[1..].contains(s)
            })
    })
}

/// `gh` config keys whose value is a program `gh` runs, or a socket that
/// receives its API traffic.
const GH_COMMAND_CONFIG_KEYS: &[&str] = &["editor", "pager", "browser", "http_unix_socket"];

fn check_gh(args: &[String]) -> Result<(), String> {
    let Some((cmd, rest)) = split_command(args) else {
        return Ok(());
    };
    match cmd {
        "auth" => {
            let sub = rest
                .iter()
                .find(|a| !a.starts_with('-'))
                .map(String::as_str);
            if sub != Some("status") {
                return refuse(
                    format!("gh auth {}", sub.unwrap_or("")).trim(),
                    "prints or changes the stored GitHub credential",
                );
            }
            if has_flag(rest, "--show-token", Some('t')) {
                return refuse("gh auth status --show-token", "prints the GitHub token");
            }
        }
        "alias" if has_word(rest, "set") || has_word(rest, "import") => {
            return refuse("gh alias set", "stores a command that runs later");
        }
        "extension" | "extensions" | "ext"
            if has_word(rest, "install")
                || has_word(rest, "upgrade")
                || has_word(rest, "create") =>
        {
            return refuse("gh extension install", "installs code that runs later");
        }
        "config"
            if has_word(rest, "set")
                && rest
                    .iter()
                    .any(|a| GH_COMMAND_CONFIG_KEYS.contains(&a.to_ascii_lowercase().as_str())) =>
        {
            return refuse(
                "gh config set",
                "for editor, pager, browser and http_unix_socket stores a program gh runs later",
            );
        }
        "codespace" | "cs" => {
            return refuse(
                "gh codespace",
                "opens a remote shell or copies files to the kernel host",
            );
        }
        "release" | "run" | "attestation" if has_word(rest, "download") => {
            return refuse(
                &format!("gh {cmd} download"),
                "writes downloaded files to the kernel host",
            );
        }
        "repo"
            if has_word(rest, "clone")
                || has_flag(rest, "--clone", None)
                || (has_word(rest, "create") && has_flag(rest, "--clone", Some('c'))) =>
        {
            return refuse("gh repo clone", "writes a checkout to the kernel host");
        }
        "gist" if has_word(rest, "clone") => {
            return refuse("gh gist clone", "writes a checkout to the kernel host");
        }
        _ => {}
    }
    Ok(())
}

/// `wrangler` global flags that take a value, so the value is not mistaken
/// for the command.
const WRANGLER_VALUE_FLAGS: &[&str] = &["--config", "-c", "--env", "-e", "--cwd", "--env-file"];

/// File names `wrangler --config` may load. Any other file could carry a
/// `[build] command` that `wrangler deploy` runs.
const WRANGLER_CONFIG_NAMES: &[&str] = &["wrangler.toml", "wrangler.json", "wrangler.jsonc"];

fn check_wrangler(args: &[String]) -> Result<(), String> {
    // Config files: only the standard names.
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let value = if a == "--config" || a == "-c" {
            args.get(i + 1).map(String::as_str)
        } else {
            a.strip_prefix("--config=")
        };
        if let Some(v) = value {
            let name = Path::new(v)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            if !name
                .as_deref()
                .is_some_and(|n| WRANGLER_CONFIG_NAMES.contains(&n))
            {
                return Err(format!(
                    "wrangler --config must name a wrangler.toml, wrangler.json or wrangler.jsonc file, got {v:?}"
                ));
            }
        }
        i += 1;
    }

    // The command is the first argument that is neither a flag nor a flag's value.
    let mut cmd_pos = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if WRANGLER_VALUE_FLAGS.contains(&a) {
            i += 2;
            continue;
        }
        if !a.starts_with('-') {
            cmd_pos = Some(i);
            break;
        }
        i += 1;
    }
    let Some(pos) = cmd_pos else {
        return Ok(());
    };
    let cmd = args[pos].as_str();
    let rest = &args[pos + 1..];
    match cmd {
        "auth" => refuse(
            "wrangler auth",
            "prints or changes the stored Cloudflare credential",
        ),
        "login" => refuse(
            "wrangler login",
            "starts a browser sign-in and stores a new credential",
        ),
        "dev" => refuse(
            "wrangler dev",
            "runs Worker code and build commands on the kernel host",
        ),
        "init" | "generate" | "create" | "setup" => refuse(
            &format!("wrangler {cmd}"),
            "downloads and runs project templates and package installs on the kernel host",
        ),
        "pages" if has_word(rest, "dev") => refuse(
            "wrangler pages dev",
            "runs Worker code and build commands on the kernel host",
        ),
        "d1" if has_word(rest, "export") => {
            refuse("wrangler d1 export", "writes a file to the kernel host")
        }
        "r2" if has_word(rest, "get") && !has_flag(rest, "--pipe", Some('p')) => refuse(
            "wrangler r2 object get",
            "writes a file to the kernel host (use --pipe to print the object)",
        ),
        _ => Ok(()),
    }
}

/// Refuse any argument that names a path inside a credential location.
/// Candidates are the argument itself, the text after each `=`, and either
/// with a leading `@` removed (`gh api -F body=@file`).
fn check_path_args(args: &[String], base: &Path, home: Option<&Path>) -> Result<(), String> {
    for arg in args {
        let mut candidates: Vec<&str> = vec![arg.as_str()];
        candidates.extend(arg.match_indices('=').map(|(i, _)| &arg[i + 1..]));
        for c in candidates {
            let c = c.strip_prefix('@').unwrap_or(c);
            if c.is_empty() || c.contains("://") {
                continue;
            }
            if !(c.contains('/') || c.starts_with('.')) {
                continue;
            }
            let p = Path::new(c);
            let abs = if p.is_absolute() {
                p.to_path_buf()
            } else {
                base.join(p)
            };
            let Ok(canon) = path_guard::canonicalize_lenient(&abs) else {
                continue;
            };
            if let Some(reason) = path_guard::credential_location_reason(&canon, home) {
                return Err(format!("argument {arg:?} refused: {reason}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn gh_refuses_credential_and_persistence_commands() {
        for bad in [
            &["auth", "token"][..],
            &["auth", "git-credential", "get"],
            &["auth", "login", "--with-token"],
            &["auth", "status", "--show-token"],
            &["auth", "status", "-at"],
            &["auth"],
            &["alias", "set", "--shell", "x", "id"],
            &["alias", "import", "aliases.yml"],
            &["extension", "install", "owner/gh-x"],
            &["ext", "upgrade", "--all"],
            &["config", "set", "editor", "vim"],
            &["config", "set", "-h", "github.com", "pager", "less"],
            &["config", "set", "BROWSER", "x"],
            &["codespace", "ssh"],
            &["release", "download", "v1", "-D", "/tmp/x"],
            &["run", "download", "123"],
            &["repo", "clone", "owner/repo"],
            &["repo", "fork", "owner/repo", "--clone"],
            &["repo", "create", "x", "-c"],
            &["gist", "clone", "abc"],
        ] {
            assert!(
                check_gh(&argv(bad)).is_err(),
                "expected refusal for {bad:?}"
            );
        }
    }

    #[test]
    fn gh_allows_normal_use() {
        for ok in [
            &["--version"][..],
            &["auth", "status"],
            &[
                "pr",
                "create",
                "--title",
                "t",
                "--body-file",
                "/tmp/body.md",
                "--draft",
            ],
            &["pr", "merge", "42", "--squash", "--delete-branch"],
            &["api", "repos/o/r/pulls", "--jq", ".[].number"],
            &["config", "set", "git_protocol", "ssh"],
            &["alias", "list"],
            &["extension", "list"],
            &["release", "view", "v1"],
            &["run", "view", "1", "--log-failed"],
            &["repo", "view", "o/r"],
        ] {
            assert!(check_gh(&argv(ok)).is_ok(), "expected {ok:?} to pass");
        }
    }

    #[test]
    fn wrangler_refuses_credential_and_code_commands() {
        for bad in [
            &["auth", "token"][..],
            &["login"],
            &["dev"],
            &["--config", "apps/x/wrangler.toml", "dev"],
            &["init", "my-app"],
            &["pages", "dev", "./dist"],
            &["d1", "export", "db", "--output", "/tmp/x.sql"],
            &["r2", "object", "get", "b/k", "--file", "/tmp/x"],
            &["deploy", "--config", "/tmp/notes.md"],
            &["deploy", "--config=/tmp/evil.toml"],
            &["deploy", "-c", "x.txt"],
        ] {
            assert!(
                check_wrangler(&argv(bad)).is_err(),
                "expected refusal for {bad:?}"
            );
        }
    }

    #[test]
    fn wrangler_allows_normal_use() {
        for ok in [
            &["--version"][..],
            &["whoami"],
            &[
                "deploy",
                "--config",
                "apps/x/wrangler.toml",
                "--env",
                "preview",
            ],
            &[
                "d1",
                "execute",
                "db",
                "--env",
                "preview",
                "--remote",
                "--command",
                "SELECT 1",
            ],
            &["r2", "object", "get", "b/k", "--pipe"],
            &["--env", "dev", "deploy"],
        ] {
            assert!(check_wrangler(&argv(ok)).is_ok(), "expected {ok:?} to pass");
        }
    }

    #[test]
    fn path_args_in_credential_locations_are_refused() {
        let home = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(home.path()).unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(home.join(".ssh/id_ed25519"), "k").unwrap();
        std::fs::create_dir_all(home.join("work/.tmp")).unwrap();
        let h = Some(home.as_path());
        let key = home.join(".ssh/id_ed25519").to_string_lossy().into_owned();

        for bad in [
            vec!["gist".to_string(), "create".into(), key.clone()],
            vec![
                "issue".into(),
                "create".into(),
                "--body-file".into(),
                key.clone(),
            ],
            vec![
                "api".into(),
                "x".into(),
                "-F".into(),
                format!("body=@{key}"),
            ],
            vec!["api".into(), "x".into(), format!("--input={key}")],
            vec![
                "pr".into(),
                "create".into(),
                "--body-file".into(),
                ".ssh/id_ed25519".into(),
            ],
            vec![
                "x".into(),
                home.join("Library/LaunchAgents/a.plist")
                    .to_string_lossy()
                    .into_owned(),
            ],
        ] {
            assert!(
                check_path_args(&bad, &home, h).is_err(),
                "expected refusal for {bad:?}"
            );
        }
        let body = home.join("work/.tmp/pr.md").to_string_lossy().into_owned();
        assert!(check_path_args(&argv(&["pr", "create", "--body-file", &body]), &home, h).is_ok());
        assert!(check_path_args(&argv(&["api", "repos/o/r/pulls"]), &home, h).is_ok());
        assert!(check_path_args(&argv(&["browse", "https://github.com/o/r"]), &home, h).is_ok());
    }

    #[test]
    fn cwd_must_be_an_existing_directory_outside_credential_locations() {
        let home = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(home.path()).unwrap();
        std::fs::create_dir_all(home.join(".config/gh")).unwrap();
        std::fs::create_dir_all(home.join("work")).unwrap();
        std::fs::write(home.join("work/file"), "x").unwrap();
        let h = Some(home.as_path());
        assert!(check_cwd("relative", h).is_err());
        assert!(check_cwd(&home.join("missing").to_string_lossy(), h).is_err());
        assert!(check_cwd(&home.join("work/file").to_string_lossy(), h).is_err());
        assert!(check_cwd(&home.join(".config/gh").to_string_lossy(), h).is_err());
        assert!(check_cwd(&home.join("work").to_string_lossy(), h).is_ok());
    }

    #[tokio::test]
    async fn scrub_env_drops_daemon_secrets() {
        // SAFETY: the variable names are unique to this test.
        unsafe {
            std::env::set_var("GCTRL_TEST_DAEMON_SECRET", "leak");
            std::env::set_var("GH_TOKEN_TEST_SHOULD_DROP", "leak");
            std::env::set_var("CLOUDFLARE_TEST_KEEP", "keep");
        }
        let mut cmd = tokio::process::Command::new("/usr/bin/printenv");
        scrub_env(&mut cmd, "wrangler", std::ffi::OsStr::new("/usr/bin:/bin"));
        let out = cmd.output().await.unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        unsafe {
            std::env::remove_var("GCTRL_TEST_DAEMON_SECRET");
            std::env::remove_var("GH_TOKEN_TEST_SHOULD_DROP");
            std::env::remove_var("CLOUDFLARE_TEST_KEEP");
        }
        assert!(!text.contains("GCTRL_TEST_DAEMON_SECRET"), "{text}");
        assert!(!text.contains("GH_TOKEN_TEST_SHOULD_DROP"), "{text}");
        assert!(text.contains("CLOUDFLARE_TEST_KEEP=keep"), "{text}");
        assert!(text.contains("PATH=/usr/bin:/bin"), "{text}");
    }
}
