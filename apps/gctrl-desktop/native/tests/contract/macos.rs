//! Contract tests for `kernel::api::macos`.

use super::support::decode;
use gctrl_desktop::kernel::api::macos::{Os, Permission, PlatformHealth, Space, SpaceKind};

#[test]
fn health_decodes() {
    let h: PlatformHealth = decode("macos", "health.json");
    assert_eq!(h.os, Os::Macos);
    assert_eq!(h.version.as_deref(), Some("26.2"));
    assert!(h.has("power"));
    assert!(!h.has("spaces"));
    assert_eq!(h.permissions.accessibility, Some(Permission::Denied));
    assert_eq!(h.permissions.notifications, None);
    assert!(!h.version_skew);
}

#[test]
fn spaces_decode() {
    let spaces: Vec<Space> = decode("macos", "spaces.json");
    assert_eq!(spaces.len(), 3);
    assert_eq!(spaces[0].id, 5);
    assert_eq!(spaces[0].system_label, "Desktop 1");
    assert!(spaces[0].is_current);
    assert_eq!(spaces[0].kind, SpaceKind::User);
    assert_eq!(spaces[0].name, None);
    assert_eq!(spaces[1].name.as_deref(), Some("Focus"));
}
