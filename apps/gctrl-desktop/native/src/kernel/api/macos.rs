//! `/api/macos/*`: Accessibility, capabilities, Spaces. The kernel's
//! driver-macos owns the OS calls; the app reads and writes through these
//! routes only. `GET`/`POST /api/macos/power` lives in [`super::power`].

use crate::kernel::{KernelClient, KernelExt, KernelResult, Request};
use serde::{Deserialize, Serialize};

pub const PATH: &str = "/api/macos";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Macos,
    Linux,
    Windows,
    #[serde(other)]
    Unknown,
}

impl Os {
    pub fn as_str(self) -> &'static str {
        match self {
            Os::Macos => "macos",
            Os::Linux => "linux",
            Os::Windows => "windows",
            Os::Unknown => "unknown",
        }
    }
}

/// A TCC permission as the kernel reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Granted,
    Denied,
    NotRequested,
    NotPromptable,
}

impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Permission::Granted => "granted",
            Permission::Denied => "denied",
            Permission::NotRequested => "not_requested",
            Permission::NotPromptable => "not_promptable",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    #[serde(default)]
    pub accessibility: Option<Permission>,
    #[serde(default)]
    pub notifications: Option<Permission>,
    #[serde(default)]
    pub screen_recording: Option<Permission>,
}

/// `GET /api/macos/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformHealth {
    pub os: Os,
    pub version: Option<String>,
    /// Live capabilities: `spaces`, `notifications`, `login_items`, `power`,
    /// `screen_capture`.
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub permissions: Permissions,
    /// The macOS build moved a private layout the Spaces overlay depends on.
    #[serde(default)]
    pub version_skew: bool,
}

impl PlatformHealth {
    pub fn has(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpaceKind {
    User,
    Fullscreen,
    Tiled,
}

/// One Mission Control Space from `GET /api/macos/spaces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    pub id: u64,
    pub display_id: u32,
    pub display_uuid: String,
    pub index: u32,
    pub kind: SpaceKind,
    /// The user's label, if any.
    pub name: Option<String>,
    /// What macOS calls it ("Desktop 2").
    pub system_label: String,
    pub is_current: bool,
}

/// `POST /api/macos/permissions/accessibility/prompt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptResult {
    pub accessibility: Permission,
}

#[derive(Debug, Clone, Serialize)]
pub struct NameBody<'a> {
    pub name: &'a str,
}

pub const HEALTH_PATH: &str = "/api/macos/health";
pub const SPACES_PATH: &str = "/api/macos/spaces";
pub const PROMPT_PATH: &str = "/api/macos/permissions/accessibility/prompt";

pub fn name_path(id: u64) -> String {
    format!("{SPACES_PATH}/{id}/name")
}

pub fn switch_path(id: u64) -> String {
    format!("{SPACES_PATH}/{id}/switch")
}

pub fn health(k: &dyn KernelClient) -> KernelResult<PlatformHealth> {
    k.get(HEALTH_PATH)
}

pub fn spaces(k: &dyn KernelClient) -> KernelResult<Vec<Space>> {
    k.get(SPACES_PATH)
}

/// Label Space `id`. The kernel rejects a blank name with 400.
pub fn name(k: &dyn KernelClient, id: u64, name: &str) -> KernelResult<()> {
    k.call(Request::post(name_path(id), NameBody { name }))
}

/// Remove Space `id`'s label. 404 when it has none.
pub fn unname(k: &dyn KernelClient, id: u64) -> KernelResult<()> {
    k.call(Request::delete(name_path(id)))
}

/// Make Space `id` the active Space. 501 on kernels built without the
/// Spaces capability.
pub fn switch_to(k: &dyn KernelClient, id: u64) -> KernelResult<()> {
    k.call(Request::post(switch_path(id), ()))
}

/// Show the system Accessibility prompt for the kernel process.
pub fn prompt_accessibility(k: &dyn KernelClient) -> KernelResult<PromptResult> {
    k.call(Request::post(PROMPT_PATH, ()))
}
