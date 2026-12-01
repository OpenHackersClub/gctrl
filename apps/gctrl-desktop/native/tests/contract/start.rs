//! Contract tests for `kernel::api::start`.

use super::support::decode;
use gctrl_desktop::kernel::api::start::{Harness, StartOptions, StartResult};

#[test]
fn project_options_decode() {
    let o: StartOptions = decode("start", "projects.json");
    assert_eq!(o.projects.len(), 2);
    assert_eq!(o.projects[0].key, "alpha");
    assert_eq!(o.harnesses, [Harness::ClaudeCode, Harness::Codex]);
}

#[test]
fn launch_result_decodes() {
    let r: StartResult = decode("start", "launched.json");
    assert_eq!(r.action, "launched");
    assert_eq!(r.detail.as_deref(), Some("iTerm2"));
    assert!(r.command.unwrap().contains("claude -- "));
}
