//! Login Item, registered once per install (desktop-gpui.md § Login Item and
//! vault, rule 1). If the operator removes it in System Settings, the marker
//! file keeps the app from registering it again. [`ensure_registered`] ports
//! `apps/gctrl-desktop/src/main/login-item.ts`.

use std::path::Path;

/// The marker file the Electron build writes, so an upgrade does not
/// register again.
pub const MARKER: &str = "login-item-registered";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Registered,
    SkippedNotPackaged,
    SkippedAlreadyRegistered,
    SkippedMarkerPresent,
    Failed,
}

pub trait LoginItemPorts {
    fn is_packaged(&self) -> bool;
    fn marker_exists(&self) -> bool;
    fn write_marker(&self);
    fn is_enabled(&self) -> bool;
    fn register(&self) -> Result<(), String>;
}

pub fn ensure_registered(p: &dyn LoginItemPorts) -> Outcome {
    if !p.is_packaged() {
        return Outcome::SkippedNotPackaged;
    }
    if p.marker_exists() {
        return Outcome::SkippedMarkerPresent;
    }
    if p.is_enabled() {
        p.write_marker();
        return Outcome::SkippedAlreadyRegistered;
    }
    match p.register() {
        Ok(()) => {
            p.write_marker();
            Outcome::Registered
        }
        Err(e) => {
            log::warn!("login item registration failed: {e}");
            Outcome::Failed
        }
    }
}

/// `SMAppService.mainApp` and a marker under the app's data dir.
pub struct MacLoginItem<'a> {
    pub packaged: bool,
    pub data_dir: &'a Path,
}

impl LoginItemPorts for MacLoginItem<'_> {
    fn is_packaged(&self) -> bool {
        self.packaged
    }

    fn marker_exists(&self) -> bool {
        self.data_dir.join(MARKER).exists()
    }

    fn write_marker(&self) {
        let _ = std::fs::create_dir_all(self.data_dir);
        let _ = std::fs::write(self.data_dir.join(MARKER), "");
    }

    fn is_enabled(&self) -> bool {
        use objc2_service_management::{SMAppService, SMAppServiceStatus};
        // SAFETY: class method and property read on the main app service.
        unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
    }

    fn register(&self) -> Result<(), String> {
        use objc2_service_management::SMAppService;
        // SAFETY: registers the running bundle as its own Login Item.
        unsafe { SMAppService::mainAppService().registerAndReturnError() }
            .map_err(|e| e.localizedDescription().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Fake {
        packaged: bool,
        marker: Cell<bool>,
        enabled: bool,
        fail: bool,
        calls: RefCell<Vec<&'static str>>,
    }

    impl LoginItemPorts for Fake {
        fn is_packaged(&self) -> bool {
            self.packaged
        }
        fn marker_exists(&self) -> bool {
            self.marker.get()
        }
        fn write_marker(&self) {
            self.marker.set(true);
            self.calls.borrow_mut().push("marker");
        }
        fn is_enabled(&self) -> bool {
            self.enabled
        }
        fn register(&self) -> Result<(), String> {
            self.calls.borrow_mut().push("register");
            if self.fail {
                Err("denied".into())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn skips_when_running_from_source() {
        let f = Fake::default();
        assert_eq!(ensure_registered(&f), Outcome::SkippedNotPackaged);
        assert!(f.calls.borrow().is_empty());
    }

    #[test]
    fn registers_once_on_first_packaged_launch() {
        let f = Fake {
            packaged: true,
            ..Default::default()
        };
        assert_eq!(ensure_registered(&f), Outcome::Registered);
        assert_eq!(*f.calls.borrow(), ["register", "marker"]);
        // Second launch: the marker exists, even if the operator removed the item.
        assert_eq!(ensure_registered(&f), Outcome::SkippedMarkerPresent);
        assert_eq!(f.calls.borrow().len(), 2);
    }

    #[test]
    fn records_the_marker_when_already_enabled() {
        let f = Fake {
            packaged: true,
            enabled: true,
            ..Default::default()
        };
        assert_eq!(ensure_registered(&f), Outcome::SkippedAlreadyRegistered);
        assert_eq!(*f.calls.borrow(), ["marker"]);
    }

    #[test]
    fn a_failed_registration_writes_no_marker() {
        let f = Fake {
            packaged: true,
            fail: true,
            ..Default::default()
        };
        assert_eq!(ensure_registered(&f), Outcome::Failed);
        assert!(!f.marker.get());
    }
}
