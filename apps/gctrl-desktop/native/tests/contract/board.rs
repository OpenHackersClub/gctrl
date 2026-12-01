//! Contract tests for `kernel::api::board`.

use super::support::decode;
use gctrl_desktop::kernel::api::board::{
    AcceptanceRollup, Comment, GanttView, Issue, IssueEvent, IssueStatus, Project,
};

#[test]
fn projects_decode() {
    let projects: Vec<Project> = decode("board", "projects.json");
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].key, "SMP");
    assert_eq!(projects[0].counter, 3);
    assert_eq!(projects[0].github_repo, None);
}

#[test]
fn an_empty_project_list_decodes() {
    let projects: Vec<Project> = decode("board", "projects-empty.json");
    assert!(projects.is_empty());
}

#[test]
fn issues_decode_with_nulls_and_absent_optionals() {
    let issues: Vec<Issue> = decode("board", "issues.json");
    assert_eq!(issues.len(), 3);
    let login = issues.iter().find(|i| i.id == "SMP-1").unwrap();
    assert_eq!(login.status, IssueStatus::InProgress);
    assert_eq!(login.priority, "high");
    assert_eq!(login.labels, ["ui", "auth"]);
    assert_eq!(login.assignee_type.as_deref(), Some("agent"));
    assert_eq!(login.start_date.as_deref(), Some("2026-12-01"));
    assert!(
        login
            .acceptance_criteria
            .as_deref()
            .unwrap()
            .starts_with("- [ ]")
    );
    let bare = issues.iter().find(|i| i.id == "SMP-3").unwrap();
    assert_eq!(bare.description, None);
    assert_eq!(bare.start_date, None);
    assert_eq!(bare.github_issue_number, None);
}

#[test]
fn comments_decode() {
    let comments: Vec<Comment> = decode("board", "comments.json");
    assert_eq!(comments[0].issue_id, "SMP-1");
    assert_eq!(comments[0].session_id, None);
}

#[test]
fn events_decode() {
    let events: Vec<IssueEvent> = decode("board", "events.json");
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].event_type, "status_changed");
    assert_eq!(events[0].data["to"], "todo");
}

#[test]
fn acceptance_rollups_decode() {
    let rollup: AcceptanceRollup = decode("board", "acceptance.json");
    assert_eq!((rollup.total, rollup.pending), (2, 2));
    assert_eq!(rollup.checks[1].kind, "test");
    let empty: AcceptanceRollup = decode("board", "acceptance-empty.json");
    assert_eq!(empty, AcceptanceRollup::default());
}

#[test]
fn the_gantt_projection_decodes() {
    let gantt: GanttView = decode("board", "gantt.json");
    assert_eq!(gantt.range.min.as_deref(), Some("2026-12-01"));
    assert_eq!(gantt.range.max.as_deref(), Some("2026-12-10"));
    assert_eq!(gantt.issues.len(), 3);
    let due_only = gantt.issues.iter().find(|i| i.id == "SMP-2").unwrap();
    assert_eq!(due_only.start_date, None);
    assert_eq!(due_only.due_date.as_deref(), Some("2026-12-10"));
}
