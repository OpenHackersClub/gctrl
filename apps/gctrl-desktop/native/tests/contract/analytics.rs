//! Contract tests for `kernel::api::analytics`.

use super::support::decode;
use gctrl_desktop::kernel::api::analytics::*;

const AREA: &str = "analytics";

#[test]
fn sessions_list() {
    let rows: Vec<SessionSummary> = decode(AREA, "sessions.json");
    assert_eq!(rows.len(), 3);
    // `/api/sessions` capitalizes the status; it still decodes as active.
    assert_eq!(rows[0].status, SessionStatus::Active);
    assert!(rows[0].is_live());
    assert_eq!(rows[0].created_by, CreatedBy::OtelIngest);
    assert!(rows.iter().all(|r| !r.started_at.is_empty()));
}

#[test]
fn session_by_id() {
    let s: SessionSummary = decode(AREA, "session.json");
    assert_eq!(s.id, "ses_example_a");
    assert_eq!(s.ended_at, None);
}

#[test]
fn trace_tree() {
    let t: TraceTree = decode(AREA, "tree.json");
    assert_eq!(t.session.status, SessionStatus::Active);
    assert_eq!(t.spans.len(), 2);
    assert_eq!(t.spans[0].span_type, "generation");
    assert_eq!(t.spans[0].duration_ms, Some(113));
    assert!(t.spans[0].children.is_empty());
}

#[test]
fn prompts() {
    let p: PromptList = decode(AREA, "prompts.json");
    assert_eq!(p.count, 2);
    assert_eq!(p.prompts[0].role, "system");
    assert_eq!(p.prompts[0].tokens, None);
    assert_eq!(p.prompts[1].tokens, Some(17008));
    let empty: PromptList = decode(AREA, "prompts_empty.json");
    assert!(empty.prompts.is_empty());
}

#[test]
fn rollups() {
    let o: AnalyticsOverview = decode(AREA, "overview.json");
    assert_eq!(o.total_sessions, 4);
    let c: CostAnalytics = decode(AREA, "cost.json");
    assert_eq!(c.by_model.len(), 1);
    assert_eq!(c.by_agent.len(), 2);
    let l: LatencyAnalytics = decode(AREA, "latency.json");
    assert!(l.by_model[0].p99_ms > l.by_model[0].p50_ms);
    let s: SpanAnalytics = decode(AREA, "spans.json");
    assert_eq!(s.distribution[0].span_type, "generation");
}

#[test]
fn evals() {
    let rules: Vec<AlertRule> = decode(AREA, "alerts.json");
    assert!(rules.is_empty());
    let s: ScoreSummary = decode(AREA, "score.json");
    assert_eq!(s.name, "tests_pass");
    assert_eq!(s.total, 0);
}

#[test]
fn network() {
    let s: NetTrafficStats = decode(AREA, "net_stats.json");
    assert_eq!(s.total_requests, 0);
    let d: NetDomainsResponse = decode(AREA, "net_domains.json");
    assert!(d.domains.is_empty());
    let logs: Vec<NetTrafficRecord> = decode(AREA, "net_logs.json");
    assert!(logs.is_empty());
}

#[test]
fn contributions() {
    let c: ContributionsResponse = decode(AREA, "contributions.json");
    assert_eq!(c.contributions.len(), 2);
    assert_eq!(c.contributions[0].kind, ContributionType::Pr);
    assert_eq!(c.contributions[0].reference(), "#12");
    assert_eq!(c.contributions[1].kind, ContributionType::Commit);
    assert_eq!(c.contributions[1].reference(), "0123456");
    assert_eq!(c.contributions[1].created_by, None);
}
