//! `gctrl://` allowlist. The expressions are the ones in
//! `apps/gctrl-desktop/src/main/url-handler.ts`, matched against the raw URL
//! (a non-special scheme does not collapse `..`, so the literal string is
//! anchored). Every other shape is dropped. The tests port
//! `url-handler.test.ts`.
//!
//! Focus URLs go to `POST /api/comm/focus`; inbox URLs open `/agents`
//! because the inbox is deprecated.

use crate::kernel::api::comm::FocusBody;
use regex::Regex;
use std::sync::LazyLock;

pub const MAX_URL_LEN: usize = 512;

static FOCUS_ITERM2: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^gctrl://focus/iterm2/(w[0-9]{1,4}t[0-9]{1,4}p[0-9]{1,4}:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})$").unwrap()
});
static FOCUS_TERMINAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^gctrl://focus/terminal/([0-9]{1,4})/([0-9]{1,4})$").unwrap());
static FOCUS_GENERIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^gctrl://focus/(ghostty|vscode|warp)/([A-Za-z0-9_:.-]{1,64})$").unwrap()
});
static INBOX_MSG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^gctrl://inbox/messages/([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-4[0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12})$").unwrap()
});
static INBOX_THREAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^gctrl://inbox/threads/([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-4[0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12})$").unwrap()
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GctrlUrl {
    Focus(FocusBody),
    InboxMessage(String),
    InboxThread(String),
}

/// What the app does with an accepted URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatch {
    Focus(FocusBody),
    /// Open this route in the most recently focused window.
    Open(&'static str),
}

pub fn parse(raw: &str) -> Option<GctrlUrl> {
    if raw.len() > MAX_URL_LEN {
        return None;
    }
    if raw.contains(['?', '#', '\0', '\r', '\n']) {
        return None;
    }
    if let Some(c) = FOCUS_ITERM2.captures(raw) {
        return Some(GctrlUrl::Focus(FocusBody::Iterm2 {
            session_id: c[1].to_string(),
        }));
    }
    if let Some(c) = FOCUS_TERMINAL.captures(raw) {
        return Some(GctrlUrl::Focus(FocusBody::Terminal {
            window_id: c[1].to_string(),
            tab_id: c[2].to_string(),
        }));
    }
    if let Some(c) = FOCUS_GENERIC.captures(raw) {
        let session_id = c[2].to_string();
        return Some(GctrlUrl::Focus(match &c[1] {
            "ghostty" => FocusBody::Ghostty { session_id },
            "vscode" => FocusBody::Vscode { session_id },
            _ => FocusBody::Warp { session_id },
        }));
    }
    if let Some(c) = INBOX_MSG.captures(raw) {
        return Some(GctrlUrl::InboxMessage(c[1].to_string()));
    }
    if let Some(c) = INBOX_THREAD.captures(raw) {
        return Some(GctrlUrl::InboxThread(c[1].to_string()));
    }
    None
}

pub fn dispatch(raw: &str) -> Option<Dispatch> {
    Some(match parse(raw)? {
        GctrlUrl::Focus(body) => Dispatch::Focus(body),
        GctrlUrl::InboxMessage(_) | GctrlUrl::InboxThread(_) => Dispatch::Open("/agents"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITERM2_ID: &str = "w0t0p0:6F3D8E7C-1234-4ABC-9876-FEDCBA098765";
    const UUID: &str = "11111111-2222-4333-8444-555555555555";

    fn none(raw: &str) {
        assert_eq!(parse(raw), None, "{raw:?} must be rejected");
    }

    #[test]
    fn iterm2() {
        assert_eq!(
            parse(&format!("gctrl://focus/iterm2/{ITERM2_ID}")),
            Some(GctrlUrl::Focus(FocusBody::Iterm2 {
                session_id: ITERM2_ID.into()
            }))
        );
        none("gctrl://focus/iterm2/w0t0p0:not-a-uuid");
        none(&format!("gctrl://focus/iterm2/{UUID}"));
        none("gctrl://focus/iterm2/w0t0p0:X\" & do shell script \"rm -rf /\"");
    }

    #[test]
    fn apple_terminal() {
        assert_eq!(
            parse("gctrl://focus/terminal/1/3"),
            Some(GctrlUrl::Focus(FocusBody::Terminal {
                window_id: "1".into(),
                tab_id: "3".into()
            }))
        );
        none("gctrl://focus/terminal/abc/3");
        none("gctrl://focus/terminal/1/abc");
        none("gctrl://focus/terminal/1/3/extra");
    }

    #[test]
    fn generic_targets() {
        assert_eq!(
            parse("gctrl://focus/ghostty/sess-abc"),
            Some(GctrlUrl::Focus(FocusBody::Ghostty {
                session_id: "sess-abc".into()
            }))
        );
        assert_eq!(
            parse("gctrl://focus/vscode/v1.workspace"),
            Some(GctrlUrl::Focus(FocusBody::Vscode {
                session_id: "v1.workspace".into()
            }))
        );
        assert_eq!(
            parse("gctrl://focus/warp/abc:123_xyz"),
            Some(GctrlUrl::Focus(FocusBody::Warp {
                session_id: "abc:123_xyz".into()
            }))
        );
        none("gctrl://focus/kitty/abc");
        none("gctrl://focus/xterm/abc");
        none("gctrl://focus/ghostty/abc;rm");
        none("gctrl://focus/ghostty/abc\"def");
        none("gctrl://focus/ghostty/abc def");
    }

    #[test]
    fn inbox_ids_are_uuid_v4() {
        assert_eq!(
            parse(&format!("gctrl://inbox/messages/{UUID}")),
            Some(GctrlUrl::InboxMessage(UUID.into()))
        );
        assert_eq!(
            parse(&format!("gctrl://inbox/threads/{UUID}")),
            Some(GctrlUrl::InboxThread(UUID.into()))
        );
        none("gctrl://inbox/messages/11111111-2222-5333-8444-555555555555");
        none("gctrl://inbox/messages/11111111-2222-4333-c444-555555555555");
        none("gctrl://inbox/messages/../../etc/passwd");
        none("gctrl://inbox/threads/..%2F..%2Fetc");
        none(&format!("gctrl://inbox/actions/{UUID}"));
        none(&format!("gctrl://inbox/{UUID}"));
    }

    #[test]
    fn rejected_shapes() {
        none("");
        none(&format!("gctrl://focus/iterm2/{ITERM2_ID}?evil=1"));
        none(&format!("gctrl://focus/iterm2/{ITERM2_ID}#frag"));
        none("gctrl://focus/iterm2/w0t0p0\0:abc");
        none("gctrl://focus/iterm2/w0t0p0:\nUUID");
        none("gctrl://focus/iterm2/w0t0p0:\rUUID");
        none(&format!("http://focus/iterm2/{ITERM2_ID}"));
        none(&format!("gctrl-evil://focus/iterm2/{ITERM2_ID}"));
        none(&format!("gctrl:focus/iterm2/{ITERM2_ID}"));
        none(&format!("gctrl://focus/iterm2/{}", "x".repeat(600)));
        none("gctrl://");
        none("gctrl://focus/");
        none("gctrl://focus/iterm2/");
    }

    #[test]
    fn dispatch_sends_focus_to_the_kernel_and_inbox_to_agents() {
        assert_eq!(
            dispatch(&format!("gctrl://inbox/messages/{UUID}")),
            Some(Dispatch::Open("/agents"))
        );
        assert_eq!(
            dispatch("gctrl://focus/terminal/1/3"),
            Some(Dispatch::Focus(FocusBody::Terminal {
                window_id: "1".into(),
                tab_id: "3".into()
            }))
        );
        assert_eq!(dispatch("gctrl://focus/kitty/abc"), None);
    }

    #[test]
    fn focus_body_serializes_like_the_electron_handler() {
        let body = FocusBody::Iterm2 {
            session_id: ITERM2_ID.into(),
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"target": "iterm2", "session_id": ITERM2_ID})
        );
        let body = FocusBody::Terminal {
            window_id: "1".into(),
            tab_id: "3".into(),
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"target": "terminal", "window_id": "1", "tab_id": "3"})
        );
    }
}
