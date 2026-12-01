//! `POST /api/comm/focus`: bring a terminal session to the front, for
//! `gctrl://focus/...` links.

use crate::kernel::{KernelClient, KernelResult, Request};
use serde::Serialize;

pub const FOCUS_PATH: &str = "/api/comm/focus";

/// The `/api/comm/focus` body for each accepted `gctrl://focus/...` URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "target", rename_all = "lowercase")]
pub enum FocusBody {
    Iterm2 { session_id: String },
    Terminal { window_id: String, tab_id: String },
    Ghostty { session_id: String },
    Vscode { session_id: String },
    Warp { session_id: String },
}

pub fn focus(k: &dyn KernelClient, body: &FocusBody) -> KernelResult<serde_json::Value> {
    k.send(Request::post(FOCUS_PATH, body))
}
