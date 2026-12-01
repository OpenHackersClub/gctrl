//! Opening links from kernel data in the browser (desktop-gpui.md
//! § External links). Every view opens URLs through [`open`].
//!
//! - `https://` with a host opens.
//! - `http://` opens only for a loopback host: `localhost`, `127.0.0.1` or
//!   `[::1]`, with an optional port and no user info.
//! - Every other scheme (`file:`, `smb:`, `javascript:`, app schemes), and
//!   any URL with whitespace or control characters, is refused.

use gpui_kit::App;

/// The `host[:port]` part of `rest` (the URL after `scheme://`).
fn authority(rest: &str) -> &str {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    &rest[..end]
}

fn is_loopback(authority: &str) -> bool {
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((h, port)) if port.is_empty() || port.starts_with(':') => {
                return h == "::1" && valid_port(port);
            }
            _ => return false,
        },
        None => authority,
    };
    let (name, port) = match host.split_once(':') {
        Some((n, p)) => (n, Some(p)),
        None => (host, None),
    };
    let port_ok = port.is_none_or(|p| valid_port(&format!(":{p}")));
    port_ok
        && matches!(
            name.to_ascii_lowercase().as_str(),
            "localhost" | "127.0.0.1"
        )
}

/// Empty, or `:` and 1–5 digits.
fn valid_port(p: &str) -> bool {
    p.is_empty()
        || p.strip_prefix(':')
            .is_some_and(|d| !d.is_empty() && d.len() <= 5 && d.bytes().all(|b| b.is_ascii_digit()))
}

/// `url` may be opened in the browser.
pub fn allowed(url: &str) -> bool {
    if url.len() > 8192 || url.bytes().any(|b| b <= b' ' || b == 0x7f || b == b'\\') {
        return false;
    }
    if let Some(rest) = url.strip_prefix("https://") {
        let auth = authority(rest);
        return !auth.is_empty() && !auth.starts_with([':', '@']);
    }
    if let Some(rest) = url.strip_prefix("http://") {
        return is_loopback(authority(rest));
    }
    false
}

/// Open `url` in the browser when [`allowed`]; otherwise log and drop it.
pub fn open(url: &str, cx: &App) {
    if allowed(url) {
        cx.open_url(url);
    } else {
        log::warn!("refused to open a link that is not https:// or loopback http://");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_links_open() {
        for url in [
            "https://github.com/acme/api/pull/7",
            "https://reports.example.com/plan",
            "https://host.tailnet.ts.net:4340/r/plan?x=1#top",
            "https://example.com",
        ] {
            assert!(allowed(url), "{url}");
        }
    }

    #[test]
    fn http_opens_only_for_loopback() {
        for url in [
            "http://127.0.0.1:4398/r/plan",
            "http://localhost:3000",
            "http://LOCALHOST/x",
            "http://[::1]:8080/",
            "http://127.0.0.1",
        ] {
            assert!(allowed(url), "{url}");
        }
        for url in [
            "http://example.com/",
            "http://localhost@evil.example/",
            "http://localhost.evil.example/",
            "http://127.0.0.1.evil.example/",
            "http://127.0.0.2/",
            "http://[::2]/",
            "http://[::1]evil/",
            "http://localhost:99999999/",
            "http://localhost:/",
            "http://",
        ] {
            assert!(!allowed(url), "{url}");
        }
    }

    #[test]
    fn other_schemes_are_refused() {
        for url in [
            "file:///etc/passwd",
            "file://localhost/Users/x/.ssh/id_ed25519",
            "smb://share.example/drop",
            "afp://share.example/drop",
            "ftp://example.com/x",
            "javascript:alert(1)",
            "data:text/html,hi",
            "vnc://host",
            "ssh://host",
            "x-apple.systempreferences:com.apple.preference.security",
            "gctrl://open/agents",
            "HTTPS://example.com",
            "//example.com/x",
            "/relative/path",
            "",
        ] {
            assert!(!allowed(url), "{url}");
        }
    }

    #[test]
    fn whitespace_control_characters_and_empty_hosts_are_refused() {
        for url in [
            "https://",
            "https:///etc/passwd",
            "https://:443/x",
            "https://@host/x",
            "https://example.com/a b",
            "https://example.com/\nfile:///etc/passwd",
            "https://example.com/\0",
            "https://example.com\\@evil/",
            " https://example.com",
        ] {
            assert!(!allowed(url), "{url:?}");
        }
    }
}
