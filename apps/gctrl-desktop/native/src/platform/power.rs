//! The app's own prevent-sleep assertion, held only when the kernel reports
//! `supported: false` (desktop-gpui.md § Status item, rule 4).

use objc2_core_foundation::CFString;
use objc2_io_kit::{
    IOPMAssertionCreateWithName, IOPMAssertionID, IOPMAssertionRelease, kIOPMAssertionLevelOn,
};

/// `kIOPMAssertionTypeNoDisplaySleep`, the display assertion the kernel's
/// `kind: "display"` takes.
const NO_DISPLAY_SLEEP: &str = "NoDisplaySleepAssertion";

#[derive(Default)]
pub struct PowerAssertion {
    id: Option<IOPMAssertionID>,
}

impl PowerAssertion {
    pub fn is_held(&self) -> bool {
        self.id.is_some()
    }

    /// Take the assertion; a held one is kept.
    pub fn acquire(&mut self) -> bool {
        if self.id.is_some() {
            return true;
        }
        let kind = CFString::from_str(NO_DISPLAY_SLEEP);
        let name = CFString::from_str("gctrl tray (app fallback)");
        let mut id: IOPMAssertionID = 0;
        // SAFETY: both strings are live CFStrings and `id` is a valid out pointer.
        let rc = unsafe {
            IOPMAssertionCreateWithName(Some(&kind), kIOPMAssertionLevelOn, Some(&name), &mut id)
        };
        if rc == 0 {
            self.id = Some(id);
            true
        } else {
            log::warn!("IOPMAssertionCreateWithName failed: {rc:#x}");
            false
        }
    }

    pub fn release(&mut self) {
        if let Some(id) = self.id.take() {
            IOPMAssertionRelease(id);
        }
    }
}

impl Drop for PowerAssertion {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acquires_and_releases_a_display_assertion() {
        let mut a = PowerAssertion::default();
        assert!(a.acquire());
        assert!(a.is_held());
        let out = std::process::Command::new("/usr/bin/pmset")
            .args(["-g", "assertions"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("gctrl tray (app fallback)"));
        a.release();
        assert!(!a.is_held());
    }
}
