//! Contract tests for `kernel::api::agents`: the list, one run with its
//! session map, the pending inbox requests and the macOS Spaces.

use super::support;
use gctrl_desktop::kernel::api::agents::{
    AgentRun, AgentRunsResponse, Harness, InboxMessage, LiveStatus, MacosSpace, RunState,
};
use gctrl_desktop::views::agents::lanes::{Column, build_lanes, needs_you_session_ids};

#[test]
fn list_decodes_runs_hidden_counts_and_links() {
    let list: AgentRunsResponse = support::decode("agents", "list.json");
    assert_eq!(list.runs.len(), 3);
    assert!(list.hidden.headless > 0 && list.hidden.stale > 0);
    assert!(list.gather_queue.is_empty());

    let claude = &list.runs[0];
    assert_eq!(claude.harness, Harness::ClaudeCode);
    assert_eq!(claude.state, RunState::Idle);
    assert_eq!(
        claude.live.as_ref().map(|l| l.status),
        Some(LiveStatus::Idle)
    );
    assert_eq!(claude.worktree.as_deref(), Some("site-refresh"));
    assert!(claude.map.is_none(), "only the detail carries the map");
    let links = claude.links.as_ref().expect("links");
    assert!(!links.refs.is_empty() && !links.reports.is_empty());
    assert_eq!(
        claude.progress.as_ref().and_then(|p| p.status.as_deref()),
        Some("handoff")
    );

    let codex = &list.runs[1];
    assert_eq!(codex.harness, Harness::Codex);
    assert!(codex.tokens.is_some() && codex.cost_usd.is_none());
    assert!(codex.progress.is_none() && codex.live.is_none());

    assert!(list.runs[2].cost_usd.is_some());
}

#[test]
fn run_detail_decodes_the_session_map() {
    let run: AgentRun = support::decode("agents", "run.json");
    let map = run.map.expect("map");
    assert_eq!(map.source, "session-map");
    assert!(map.goal_pinned);
    assert!(!map.steps.is_empty());
    let first = &map.handoffs[0];
    assert_eq!(
        (first.who.as_str(), first.kind.as_str(), first.n),
        ("operator", "signoff", Some(1))
    );
    assert!(map.handoffs.iter().all(|h| h.n.is_some()));
    assert!(!map.refs.is_empty() && !map.reports.is_empty());
}

#[test]
fn pending_requests_decode_and_feed_needs_you() {
    let msgs: Vec<InboxMessage> = support::decode("agents", "inbox_pending.json");
    assert_eq!(msgs.len(), 2);
    assert!(
        msgs.iter()
            .all(|m| m.status == "pending" && m.requires_action)
    );

    let list: AgentRunsResponse = support::decode("agents", "list.json");
    // Before the first message expires.
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-01T08:30:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let needs = needs_you_session_ids(&msgs, now);
    assert!(needs.contains(&list.runs[0].native_id));
    let lanes = build_lanes(&list.runs, &needs);
    let web = lanes.iter().find(|l| l.project_key == "web").unwrap();
    assert_eq!(web.column(Column::NeedsYou).len(), 1);
}

#[test]
fn spaces_decode() {
    let spaces: Vec<MacosSpace> = support::decode("agents", "spaces.json");
    assert_eq!(spaces.len(), 2);
    assert_eq!(spaces.iter().filter(|s| s.is_current).count(), 1);
    assert!(spaces.iter().all(|s| s.kind == "user"));
}
