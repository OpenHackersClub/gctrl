//! Contract tests for `kernel::api::schedule`.

use super::support::decode;
use gctrl_desktop::kernel::api::schedule::{Health, RunList, RunStatus, ScheduleList, Summary};

#[test]
fn list_decodes() {
    let list: ScheduleList = decode("schedule", "list.json");
    assert_eq!(list.schedules.len(), 1);
    let s = &list.schedules[0];
    assert_eq!(s.name, "maintenance.prune");
    assert_eq!(s.cron, "0 0 4 * * *");
    assert_eq!(s.target_kind, "http");
    assert_eq!(s.health, Some(Health::Green));
    assert!(s.enabled);
    assert_eq!((s.run_count, s.failure_count), (161, 10));
    assert!(s.next_run_at.is_some() && s.last_run_at.is_some());
    assert_eq!(s.command, None);
}

#[test]
fn summary_decodes() {
    let sum: Summary = decode("schedule", "summary.json");
    assert_eq!(sum.total, 1);
    assert_eq!(sum.by_health.green, 1);
    assert_eq!(sum.by_health.paused, 0);
    assert_eq!(sum.runs_last_24h.success, 1);
    assert_eq!(sum.runs_last_24h.failure, 0);
}

#[test]
fn runs_decode_newest_first() {
    let list: RunList = decode("schedule", "runs.json");
    assert_eq!(list.schedule_name, "maintenance.prune");
    assert_eq!(list.runs.len(), 3);
    assert!(list.runs.iter().all(|r| r.status == RunStatus::Success));
    assert!(list.runs[0].started_at > list.runs[1].started_at);
    assert_eq!(list.runs[0].duration_ms, Some(7));
    assert_eq!(list.runs[0].http_status, Some(200));
}

#[test]
fn failed_runs_decode_with_error_preview() {
    let list: RunList = decode("schedule", "runs_failure.json");
    let r = &list.runs[0];
    assert_eq!(r.status, RunStatus::Failure);
    assert_eq!(r.http_status, None);
    assert!(
        r.error_preview
            .as_deref()
            .unwrap()
            .starts_with("error sending")
    );
    assert_eq!(r.response_preview, None);
}
