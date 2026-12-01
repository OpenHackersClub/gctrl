//! `GET`/`POST /api/macos/power`: the prevent-sleep assertion the status
//! item toggles.

use crate::kernel::{KernelClient, KernelExt, KernelResult, Request};
use serde::{Deserialize, Serialize};

pub const PATH: &str = "/api/macos/power";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SleepKind {
    #[default]
    Display,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerStatus {
    pub supported: bool,
    pub active: bool,
    #[serde(default)]
    pub kind: SleepKind,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SetPower<'a> {
    pub enable: bool,
    pub kind: SleepKind,
    pub reason: &'a str,
}

pub fn status(k: &dyn KernelClient) -> KernelResult<PowerStatus> {
    k.get(PATH)
}

pub fn set(k: &dyn KernelClient, enable: bool) -> KernelResult<PowerStatus> {
    k.call(Request::post(
        PATH,
        SetPower {
            enable,
            kind: SleepKind::Display,
            reason: "gctrl tray",
        },
    ))
}
