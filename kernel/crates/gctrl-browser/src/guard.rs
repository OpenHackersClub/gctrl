//! Checks on the CDP attach: which browser origins may open the WebSocket,
//! and which client commands the proxy refuses to relay.
//!
//! CDP clients such as Playwright, Puppeteer and chromiumoxide send no
//! `Origin` header. A browser page always sends one, and a WebSocket is not
//! subject to CORS, so the upgrade accepts only an absent or loopback origin.
//!
//! The attach is browser-level (Playwright's `connectOverCDP` needs the
//! browser target), so the proxy screens client commands instead of scoping
//! the connection: a command that would load a URL outside `http`, `https`,
//! `data` and `about:blank`, or put local files into a page, gets a CDP error
//! response and never reaches Chromium. A page cannot reach `file://` by
//! itself: Chromium refuses renderer-initiated navigation to `file://` from
//! any other scheme, so the browser-initiated commands below are the way in.

use serde::Deserialize;
use url::Url;

/// True for an `Origin` the CDP upgrade accepts: `http(s)://localhost`,
/// `127.0.0.1` or `[::1]` on any port. `null`, `file://` and every other
/// host are refused.
pub fn is_loopback_origin(origin: &str) -> bool {
    let Ok(url) = Url::parse(origin) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
}

/// True for a URL a client may load through the proxy. An empty string is
/// allowed only where `empty_ok` (Target.createTarget reads it as
/// `about:blank`).
fn allowed_url(raw: &str, empty_ok: bool) -> bool {
    if raw.is_empty() {
        return empty_ok;
    }
    // The URL parser follows the WHATWG rules Chromium applies: it trims
    // leading C0 controls and spaces, drops tabs and newlines, and
    // lowercases the scheme, so `" FILE:///x"` is read as `file`.
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    match url.scheme() {
        "http" | "https" | "data" => true,
        "about" => url.path() == "blank",
        _ => false,
    }
}

/// The parts of a CDP command the screen reads. Derived deserializers
/// reject a repeated key, so a frame cannot show one `method` or `url` to
/// the screen and another to Chromium.
#[derive(Deserialize)]
struct Command {
    id: Option<serde_json::Value>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    method: Option<String>,
}

#[derive(Deserialize)]
struct WithParams<P> {
    params: Option<P>,
}

#[derive(Deserialize)]
struct UrlParams {
    url: Option<String>,
}

#[derive(Deserialize)]
struct MessageParams {
    message: Option<String>,
}

/// Why a command was refused, or `None` when it may pass.
fn refusal(frame: &str, depth: u8) -> Option<String> {
    let Ok(cmd) = serde_json::from_str::<Command>(frame) else {
        return Some("the kernel CDP proxy relays only well-formed JSON commands".into());
    };
    let method = cmd.method.as_deref().unwrap_or("");
    let url_check = |empty_ok: bool, required: bool| -> Option<String> {
        let Ok(p) = serde_json::from_str::<WithParams<UrlParams>>(frame) else {
            return Some(format!("{method}: malformed params"));
        };
        match p.params.and_then(|p| p.url) {
            Some(u) if allowed_url(&u, empty_ok) => None,
            Some(_) => Some(format!(
                "{method}: the kernel CDP proxy loads only http, https, data and about:blank URLs"
            )),
            None if required => Some(format!("{method}: url is required")),
            None => None,
        }
    };
    match method {
        "Page.navigate" | "Network.loadNetworkResource" => url_check(false, true),
        "Target.createTarget" => url_check(true, true),
        // An interception may rewrite the request URL.
        "Fetch.continueRequest" | "Network.continueInterceptedRequest" => url_check(false, false),
        "DOM.setFileInputFiles" => Some(
            "DOM.setFileInputFiles: the kernel CDP proxy does not read local files; \
             pass file contents instead"
                .into(),
        ),
        // The legacy non-flat protocol wraps a command as a JSON string.
        "Target.sendMessageToTarget" => {
            let Ok(p) = serde_json::from_str::<WithParams<MessageParams>>(frame) else {
                return Some(format!("{method}: malformed params"));
            };
            let inner = p.params.and_then(|p| p.message)?;
            if depth >= 4 {
                return Some(format!("{method}: nested too deeply"));
            }
            refusal(&inner, depth + 1)
        }
        _ => None,
    }
}

/// Screen one client→browser text frame. `None` lets it through; `Some`
/// carries the CDP error response to send back to the client instead of
/// relaying the frame. A refused frame without an `id` gets an empty
/// string, which the proxy drops.
pub fn screen_client_frame(frame: &str) -> Option<String> {
    let reason = refusal(frame, 0)?;
    let head = serde_json::from_str::<Command>(frame).ok();
    let Some(id) = head.as_ref().and_then(|c| c.id.clone()) else {
        return Some(String::new());
    };
    let mut resp = serde_json::json!({
        "id": id,
        "error": { "code": -32000, "message": reason },
    });
    if let Some(sid) = head.and_then(|c| c.session_id) {
        resp["sessionId"] = serde_json::Value::String(sid);
    }
    Some(resp.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_origins_only() {
        for ok in [
            "http://localhost",
            "http://localhost:5173",
            "https://127.0.0.1:4318",
            "http://[::1]:3000",
        ] {
            assert!(is_loopback_origin(ok), "{ok}");
        }
        for bad in [
            "null",
            "",
            "file://",
            "app://gctrl",
            "https://example.com",
            "http://localhost.example.com",
            "http://127.0.0.2",
            "ws://localhost",
            "http://user@localhost",
            "chrome-extension://abc",
        ] {
            assert!(!is_loopback_origin(bad), "{bad}");
        }
    }

    fn refused(frame: serde_json::Value) -> bool {
        screen_client_frame(&frame.to_string()).is_some()
    }

    #[test]
    fn navigation_is_limited_to_web_schemes() {
        let nav = |url: &str| serde_json::json!({"id": 1, "method": "Page.navigate", "params": {"url": url}});
        for ok in [
            "https://example.com/",
            "http://127.0.0.1:8080/x",
            "data:text/html,<p>hi</p>",
            "about:blank",
        ] {
            assert!(!refused(nav(ok)), "{ok}");
        }
        for bad in [
            "file:///etc/passwd",
            "FILE:///etc/passwd",
            " file:///etc/passwd",
            "\tfi\nle:///etc/passwd",
            "file:/etc/passwd",
            "view-source:file:///etc/passwd",
            "chrome://settings",
            "javascript:alert(1)",
            "about:version",
            "/etc/passwd",
            "",
        ] {
            assert!(refused(nav(bad)), "{bad:?}");
        }
        let target = |url: &str| serde_json::json!({"id": 2, "method": "Target.createTarget", "params": {"url": url}});
        assert!(!refused(target("")));
        assert!(!refused(target("about:blank")));
        assert!(refused(target("file:///Users")));
        assert!(refused(serde_json::json!({
            "id": 3, "method": "Network.loadNetworkResource",
            "params": {"frameId": "f", "url": "file:///etc/hosts", "options": {}}
        })));
        assert!(!refused(serde_json::json!({
            "id": 4, "method": "Fetch.continueRequest", "params": {"requestId": "r"}
        })));
        assert!(refused(serde_json::json!({
            "id": 5, "method": "Fetch.continueRequest",
            "params": {"requestId": "r", "url": "file:///etc/hosts"}
        })));
    }

    #[test]
    fn local_file_inputs_are_refused() {
        assert!(refused(serde_json::json!({
            "id": 1, "method": "DOM.setFileInputFiles",
            "params": {"files": ["/etc/passwd"], "objectId": "o"}
        })));
    }

    #[test]
    fn other_commands_pass() {
        for method in [
            "Runtime.evaluate",
            "Target.setAutoAttach",
            "Browser.getVersion",
        ] {
            assert!(!refused(
                serde_json::json!({"id": 1, "method": method, "params": {}})
            ));
        }
        // Events and responses from a client are relayed untouched.
        assert!(screen_client_frame(r#"{"id":1,"result":{}}"#).is_none());
    }

    #[test]
    fn escaped_and_repeated_keys_do_not_slip_through() {
        // JSON escapes decode before the method is compared.
        let escaped = r#"{"id":1,"method":"Page.navigate","params":{"url":"file:///etc/passwd"}}"#;
        assert!(screen_client_frame(escaped).is_some());
        let twice = r#"{"id":1,"method":"Runtime.evaluate","method":"Page.navigate","params":{"url":"file:///"}}"#;
        assert!(screen_client_frame(twice).is_some());
        let two_urls = r#"{"id":1,"method":"Page.navigate","params":{"url":"file:///etc/passwd","url":"https://a.test/"}}"#;
        assert!(screen_client_frame(two_urls).is_some());
        assert!(screen_client_frame("not json").is_some());
    }

    #[test]
    fn nested_target_messages_are_screened() {
        let inner =
            serde_json::json!({"id": 9, "method": "Page.navigate", "params": {"url": "file:///"}});
        let outer = serde_json::json!({
            "id": 7, "method": "Target.sendMessageToTarget",
            "params": {"sessionId": "s", "message": inner.to_string()}
        });
        let resp: serde_json::Value =
            serde_json::from_str(&screen_client_frame(&outer.to_string()).unwrap()).unwrap();
        assert_eq!(resp["id"], 7);
        let ok_inner = serde_json::json!({"id": 9, "method": "Runtime.enable"});
        let ok = serde_json::json!({
            "id": 8, "method": "Target.sendMessageToTarget",
            "params": {"sessionId": "s", "message": ok_inner.to_string()}
        });
        assert!(screen_client_frame(&ok.to_string()).is_none());
    }

    #[test]
    fn the_error_response_answers_the_command_on_its_session() {
        let frame = serde_json::json!({
            "id": 12, "sessionId": "S1", "method": "Page.navigate",
            "params": {"url": "file:///etc/passwd"}
        });
        let resp: serde_json::Value =
            serde_json::from_str(&screen_client_frame(&frame.to_string()).unwrap()).unwrap();
        assert_eq!(resp["id"], 12);
        assert_eq!(resp["sessionId"], "S1");
        assert_eq!(resp["error"]["code"], -32000);
        assert!(resp["error"]["message"]
            .as_str()
            .unwrap()
            .contains("http, https"));
    }
}
