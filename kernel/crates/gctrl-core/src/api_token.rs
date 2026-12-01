//! Kernel API token — the client half of the contract.
//!
//! Every request to the kernel HTTP API carries `Authorization: Bearer
//! <token>`, except the exempt routes the daemon lists. The token lives in
//! [`api_token_path`] (`<gctrl data dir>/api-token`, mode 0600, 64 lowercase
//! hex characters) and the `GCTRL_API_TOKEN` environment variable overrides
//! the file for the daemon and for every client.
//!
//! The daemon creates the file; this module only reads it. Creation, the
//! constant-time check and the `/api/auth/proof` HMAC live in the daemon
//! binary (`gctrl-cli`).

use std::path::{Path, PathBuf};

use crate::config::gctrl_data_dir;

/// Environment variable that overrides the token file.
pub const API_TOKEN_ENV: &str = "GCTRL_API_TOKEN";

/// File name of the token inside the gctrl data directory.
pub const API_TOKEN_FILE_NAME: &str = "api-token";

/// `<gctrl data dir>/api-token` — the directory that holds the default
/// `gctrl.duckdb`, independent of any `--db` override.
pub fn api_token_path() -> PathBuf {
    gctrl_data_dir().join(API_TOKEN_FILE_NAME)
}

/// The token a client sends: `GCTRL_API_TOKEN` when set and non-empty, else
/// the trimmed contents of [`api_token_path`]. `None` when neither exists;
/// the request then goes out without a token and the daemon answers 401.
pub fn client_api_token() -> Option<String> {
    resolve_client_token(std::env::var(API_TOKEN_ENV).ok(), &api_token_path())
}

/// Pure resolver behind [`client_api_token`], separated so tests do not
/// mutate the process environment.
pub fn resolve_client_token(env_value: Option<String>, path: &Path) -> Option<String> {
    if let Some(v) = env_value {
        let v = v.trim();
        if !v.is_empty() {
            return Some(v.to_string());
        }
    }
    let raw = std::fs::read_to_string(path).ok()?;
    let token = raw.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

/// True when `host` (a URL host, IPv6 in brackets or bare) names the
/// loopback interface. Clients attach the token only to loopback targets so
/// a configurable base URL never ships it to another machine.
pub fn is_loopback_host(host: &str) -> bool {
    let h = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    h.eq_ignore_ascii_case("localhost")
        || h.parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_value_wins_over_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(API_TOKEN_FILE_NAME);
        std::fs::write(&path, "from-file\n").unwrap();
        assert_eq!(
            resolve_client_token(Some("from-env".into()), &path).as_deref(),
            Some("from-env")
        );
    }

    #[test]
    fn empty_env_value_falls_back_to_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(API_TOKEN_FILE_NAME);
        std::fs::write(&path, "from-file\n").unwrap();
        assert_eq!(
            resolve_client_token(Some("  ".into()), &path).as_deref(),
            Some("from-file")
        );
    }

    #[test]
    fn missing_file_and_env_yield_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(API_TOKEN_FILE_NAME);
        assert_eq!(resolve_client_token(None, &path), None);
        std::fs::write(&path, "\n").unwrap();
        assert_eq!(resolve_client_token(None, &path), None);
    }

    #[test]
    fn token_path_sits_next_to_default_db() {
        let cfg = crate::GctlConfig::default();
        assert_eq!(
            api_token_path().parent(),
            cfg.storage.db_path.parent(),
            "token file and default DB share the data dir"
        );
    }

    #[test]
    fn loopback_hosts() {
        for h in [
            "localhost",
            "LOCALHOST",
            "127.0.0.1",
            "127.1.2.3",
            "[::1]",
            "::1",
        ] {
            assert!(is_loopback_host(h), "{h}");
        }
        for h in [
            "example.com",
            "10.0.0.1",
            "127.0.0.1.evil.com.",
            "[::2]",
            "",
        ] {
            assert!(!is_loopback_host(h), "{h}");
        }
    }
}
