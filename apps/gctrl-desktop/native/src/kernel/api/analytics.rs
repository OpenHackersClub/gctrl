//! `/api/analytics/*`, `/api/sessions/*`, `/api/net/*`, `/api/contributions`:
//! the routes the Analytics view calls, with their wire types. Query strings
//! match the board SPA's `api/client.ts` parameter for parameter.

use crate::kernel::sse::SseEvent;
use crate::kernel::{KernelClient, KernelExt, KernelResult, Request, encode};
use serde::Deserialize;

/// The global session event stream.
pub const STREAM_PATH: &str = "/api/sessions/stream";

/// The event stream for one session.
pub fn session_stream_path(id: &str) -> String {
    format!("/api/sessions/{}/stream", encode(id))
}

// ───────────────────────── Shared vocabulary ─────────────────────────

/// The provenance filter every tab applies: `internal` is scheduler and
/// API sessions, `external` is OTLP-ingested sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionKind {
    #[default]
    All,
    Internal,
    External,
}

impl SessionKind {
    pub const ALL: [SessionKind; 3] = [
        SessionKind::All,
        SessionKind::Internal,
        SessionKind::External,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SessionKind::All => "all",
            SessionKind::Internal => "internal",
            SessionKind::External => "external",
        }
    }

    /// The `kind` query value; `All` sends no parameter.
    pub fn param(self) -> Option<&'static str> {
        match self {
            SessionKind::All => None,
            k => Some(k.label()),
        }
    }
}

/// Who created a session row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreatedBy {
    Scheduler,
    OtelIngest,
    Api,
    #[default]
    #[serde(other)]
    Unknown,
}

impl CreatedBy {
    pub fn as_str(self) -> &'static str {
        match self {
            CreatedBy::Scheduler => "scheduler",
            CreatedBy::OtelIngest => "otel_ingest",
            CreatedBy::Api => "api",
            CreatedBy::Unknown => "unknown",
        }
    }

    /// The filter vocabulary: `internal`, `external` or `unknown`.
    pub fn view(self) -> &'static str {
        match self {
            CreatedBy::Scheduler | CreatedBy::Api => "internal",
            CreatedBy::OtelIngest => "external",
            CreatedBy::Unknown => "unknown",
        }
    }
}

/// A session's lifecycle state. `/api/sessions` sends `Active`, the trace
/// tree and the stream send `active`; both decode to the same variant.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(from = "String")]
pub enum SessionStatus {
    #[default]
    Active,
    Completed,
    Failed,
    Cancelled,
    Other(String),
}

impl From<String> for SessionStatus {
    fn from(s: String) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "active" => SessionStatus::Active,
            "completed" => SessionStatus::Completed,
            "failed" => SessionStatus::Failed,
            "cancelled" => SessionStatus::Cancelled,
            _ => SessionStatus::Other(s),
        }
    }
}

impl SessionStatus {
    pub fn as_str(&self) -> &str {
        match self {
            SessionStatus::Active => "active",
            SessionStatus::Completed => "completed",
            SessionStatus::Failed => "failed",
            SessionStatus::Cancelled => "cancelled",
            SessionStatus::Other(s) => s,
        }
    }

    /// The terminal status a `session.ended` event carries: `failed` and
    /// `cancelled` keep their name, anything else is `completed`.
    pub fn ended(status: &str) -> Self {
        match SessionStatus::from(status.to_string()) {
            s @ (SessionStatus::Failed | SessionStatus::Cancelled) => s,
            _ => SessionStatus::Completed,
        }
    }
}

// ───────────────────────── Sessions ─────────────────────────

/// One row of `GET /api/sessions`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    #[serde(default)]
    pub workspace_id: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub agent_name: String,
    pub started_at: String,
    #[serde(default)]
    pub ended_at: Option<String>,
    #[serde(default)]
    pub status: SessionStatus,
    #[serde(default)]
    pub total_cost_usd: f64,
    #[serde(default)]
    pub total_input_tokens: u64,
    #[serde(default)]
    pub total_output_tokens: u64,
    #[serde(default)]
    pub created_by: CreatedBy,
}

impl SessionSummary {
    /// Still running: not ended and `active`.
    pub fn is_live(&self) -> bool {
        self.ended_at.is_none() && self.status == SessionStatus::Active
    }

    /// The row a `session.started` event stands for until the next refetch.
    pub fn placeholder(id: &str, agent_name: &str, started_at: &str) -> Self {
        SessionSummary {
            id: id.to_string(),
            workspace_id: "default".into(),
            device_id: "local".into(),
            agent_name: agent_name.to_string(),
            started_at: started_at.to_string(),
            ended_at: None,
            status: SessionStatus::Active,
            total_cost_usd: 0.0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            created_by: CreatedBy::Unknown,
        }
    }
}

/// `GET /api/sessions` parameters, in the SPA's query order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionQuery {
    pub limit: Option<u32>,
    pub status: Option<String>,
    pub kind: SessionKind,
}

impl SessionQuery {
    pub fn path(&self) -> String {
        let mut q = Query::default();
        if let Some(limit) = self.limit {
            q.push("limit", &limit.to_string());
        }
        if let Some(status) = &self.status {
            q.push("status", status);
        }
        if let Some(kind) = self.kind.param() {
            q.push("kind", kind);
        }
        q.finish("/api/sessions")
    }
}

pub fn list_sessions(
    k: &dyn KernelClient,
    query: &SessionQuery,
) -> KernelResult<Vec<SessionSummary>> {
    k.get(&query.path())
}

pub fn get_session(k: &dyn KernelClient, id: &str) -> KernelResult<SessionSummary> {
    k.get(&format!("/api/sessions/{}", encode(id)))
}

/// `GET /api/sessions/{id}/tree`: root spans with their direct children.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TraceTree {
    pub session: TraceSession,
    #[serde(default)]
    pub spans: Vec<TraceNode>,
    #[serde(default)]
    pub span_count: u64,
    #[serde(default)]
    pub scores: Vec<TraceScore>,
    #[serde(default)]
    pub tags: Vec<TraceTag>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TraceSession {
    pub id: String,
    #[serde(default)]
    pub agent_name: String,
    #[serde(default)]
    pub status: SessionStatus,
    #[serde(default)]
    pub total_cost_usd: f64,
    #[serde(default)]
    pub total_input_tokens: u64,
    #[serde(default)]
    pub total_output_tokens: u64,
    #[serde(default)]
    pub started_at: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TraceNode {
    pub span_id: String,
    #[serde(rename = "type")]
    pub span_type: String,
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub input_tokens: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub children: Vec<TraceNode>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TraceScore {
    pub name: String,
    pub value: f64,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TraceTag {
    pub key: String,
    pub value: String,
}

pub fn session_tree(k: &dyn KernelClient, id: &str) -> KernelResult<TraceTree> {
    k.get(&format!("/api/sessions/{}/tree", encode(id)))
}

/// `GET /api/sessions/{id}/prompts`: captured turns, by `turn_ordinal`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PromptList {
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub prompts: Vec<PromptTurn>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PromptTurn {
    pub id: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub span_id: Option<String>,
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub turn_ordinal: i64,
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub tokens: Option<i64>,
    #[serde(default)]
    pub created_at: String,
}

pub fn session_prompts(k: &dyn KernelClient, id: &str) -> KernelResult<PromptList> {
    k.get(&format!("/api/sessions/{}/prompts", encode(id)))
}

// ───────────────────────── Rollups ─────────────────────────

/// `GET /api/analytics`. The kernel also sends `by_agent` and `by_model`,
/// which the view does not show.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AnalyticsOverview {
    pub total_sessions: u64,
    pub total_spans: u64,
    pub total_cost_usd: f64,
    #[serde(default)]
    pub total_input_tokens: u64,
    #[serde(default)]
    pub total_output_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CostByModel {
    pub model: String,
    pub cost: f64,
    pub calls: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CostByAgent {
    pub agent: String,
    pub cost: f64,
    pub sessions: u64,
}

/// `GET /api/analytics/cost`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CostAnalytics {
    #[serde(default)]
    pub by_model: Vec<CostByModel>,
    #[serde(default)]
    pub by_agent: Vec<CostByAgent>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LatencyByModel {
    pub model: String,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
}

/// `GET /api/analytics/latency`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LatencyAnalytics {
    #[serde(default)]
    pub by_model: Vec<LatencyByModel>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SpanTypeShare {
    #[serde(rename = "type")]
    pub span_type: String,
    pub count: u64,
    pub percentage: f64,
}

/// `GET /api/analytics/spans`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SpanAnalytics {
    #[serde(default)]
    pub distribution: Vec<SpanTypeShare>,
}

fn kind_path(base: &str, kind: SessionKind) -> String {
    let mut q = Query::default();
    if let Some(kind) = kind.param() {
        q.push("kind", kind);
    }
    q.finish(base)
}

pub fn overview(k: &dyn KernelClient, kind: SessionKind) -> KernelResult<AnalyticsOverview> {
    k.get(&kind_path("/api/analytics", kind))
}

pub fn cost(k: &dyn KernelClient, kind: SessionKind) -> KernelResult<CostAnalytics> {
    k.get(&kind_path("/api/analytics/cost", kind))
}

pub fn latency(k: &dyn KernelClient, kind: SessionKind) -> KernelResult<LatencyAnalytics> {
    k.get(&kind_path("/api/analytics/latency", kind))
}

pub fn spans(k: &dyn KernelClient, kind: SessionKind) -> KernelResult<SpanAnalytics> {
    k.get(&kind_path("/api/analytics/spans", kind))
}

// ───────────────────────── Evals ─────────────────────────

/// `GET /api/analytics/scores?name=`: pass and fail totals for one score.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ScoreSummary {
    pub name: String,
    pub pass: u64,
    pub fail: u64,
    #[serde(default)]
    pub total: u64,
    pub pass_rate: f64,
    pub avg_value: f64,
}

/// One row of `GET /api/analytics/alerts`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AlertRule {
    pub id: String,
    pub name: String,
    pub condition_type: String,
    pub threshold: f64,
    pub action: String,
    pub enabled: bool,
}

pub fn score(k: &dyn KernelClient, name: &str) -> KernelResult<ScoreSummary> {
    k.get(&format!("/api/analytics/scores?name={}", encode(name)))
}

pub fn alerts(k: &dyn KernelClient) -> KernelResult<Vec<AlertRule>> {
    k.get("/api/analytics/alerts")
}

// ───────────────────────── Sync status ─────────────────────────

/// `GET /api/analytics/sync-status`. Only the cloud Worker serves it; a
/// local kernel answers 404 and the Overview shows no sync panel.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SyncStatus {
    pub kernel_url_configured: bool,
    #[serde(default)]
    pub resources: Vec<SyncResource>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SyncResource {
    pub resource: String,
    #[serde(default)]
    pub last_synced_at: String,
    pub last_status: String,
    #[serde(default)]
    pub last_error: Option<String>,
}

impl SyncResource {
    pub fn ok(&self) -> bool {
        self.last_status == "ok"
    }
}

pub const SYNC_STATUS_PATH: &str = "/api/analytics/sync-status";
pub const SYNC_PATH: &str = "/api/analytics/sync";

pub fn sync_status(k: &dyn KernelClient) -> KernelResult<SyncStatus> {
    k.get(SYNC_STATUS_PATH)
}

/// `POST /api/analytics/sync`: run the Worker's kernel pull now.
pub fn sync(k: &dyn KernelClient) -> KernelResult<SyncStatus> {
    k.call(Request::post(SYNC_PATH, serde_json::json!({})))
}

// ───────────────────────── Contributions ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContributionType {
    Pr,
    Commit,
}

/// A PR or commit joined to a session through its `Session-Id:` trailer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ContributionRow {
    #[serde(rename = "type")]
    pub kind: ContributionType,
    /// The PR number; `0` for commits.
    #[serde(default)]
    pub number: u64,
    #[serde(default)]
    pub sha: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub merged_at: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub session_agent: Option<String>,
    #[serde(default)]
    pub created_by: Option<CreatedBy>,
}

impl ContributionRow {
    /// `#42` for a PR, the 7-character SHA for a commit.
    pub fn reference(&self) -> String {
        match self.kind {
            ContributionType::Pr => format!("#{}", self.number),
            ContributionType::Commit => self.sha.as_deref().unwrap_or("").chars().take(7).collect(),
        }
    }
}

/// `GET /api/contributions`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ContributionsResponse {
    #[serde(default)]
    pub contributions: Vec<ContributionRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionQuery {
    pub repo: String,
    pub kind: SessionKind,
    pub limit: Option<u32>,
    /// `7d`, `30d`, `90d` or `YYYY-MM-DD`; `None` is all time.
    pub since: Option<String>,
}

impl ContributionQuery {
    pub fn path(&self) -> String {
        let mut q = Query::default();
        q.push("repo", &self.repo);
        if let Some(kind) = self.kind.param() {
            q.push("kind", kind);
        }
        if let Some(limit) = self.limit {
            q.push("limit", &limit.to_string());
        }
        if let Some(since) = &self.since {
            q.push("since", since);
        }
        q.finish("/api/contributions")
    }
}

/// The kernel runs `gh pr list` and `gh api …/commits` for this route.
pub fn contributions(
    k: &dyn KernelClient,
    query: &ContributionQuery,
) -> KernelResult<ContributionsResponse> {
    k.call(Request::get(query.path()).timeout(CONTRIBUTIONS_TIMEOUT))
}

/// Two `gh` round trips to GitHub sit behind `/api/contributions`.
pub const CONTRIBUTIONS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

// ───────────────────────── Network ─────────────────────────

/// `GET /api/net/stats`. `by_host` and `by_status` are `[key, count]` pairs.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NetTrafficStats {
    pub total_requests: u64,
    pub total_request_bytes: u64,
    pub total_response_bytes: u64,
    #[serde(default)]
    pub by_host: Vec<(String, u64)>,
    #[serde(default)]
    pub by_status: Vec<(u16, u64)>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NetDomain {
    pub host: String,
    pub requests: u64,
    pub request_bytes: u64,
    pub response_bytes: u64,
}

/// `GET /api/net/domains`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NetDomainsResponse {
    #[serde(default)]
    pub domains: Vec<NetDomain>,
}

/// One row of `GET /api/net/logs`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NetTrafficRecord {
    pub id: String,
    pub timestamp: String,
    pub method: String,
    pub url: String,
    pub host: String,
    pub status_code: u16,
    #[serde(default)]
    pub request_size_bytes: u64,
    #[serde(default)]
    pub response_size_bytes: u64,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub session_id: Option<String>,
}

fn since_query(since: Option<&str>) -> Query {
    let mut q = Query::default();
    if let Some(since) = since {
        q.push("since", since);
    }
    q
}

/// `since` is the kernel's shorthand (`1h`, `24h`, `7d`); `None` is all time.
pub fn net_stats(k: &dyn KernelClient, since: Option<&str>) -> KernelResult<NetTrafficStats> {
    k.get(&since_query(since).finish("/api/net/stats"))
}

pub fn net_domains(
    k: &dyn KernelClient,
    since: Option<&str>,
    top: u32,
) -> KernelResult<NetDomainsResponse> {
    let mut q = since_query(since);
    q.push("top", &top.to_string());
    k.get(&q.finish("/api/net/domains"))
}

pub fn net_logs(
    k: &dyn KernelClient,
    since: Option<&str>,
    limit: u32,
) -> KernelResult<Vec<NetTrafficRecord>> {
    let mut q = since_query(since);
    q.push("limit", &limit.to_string());
    k.get(&q.finish("/api/net/logs"))
}

// ───────────────────────── Stream events ─────────────────────────

/// The JSON payload of a named event on the session streams.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    SessionStarted {
        session_id: String,
        #[serde(default)]
        agent_name: String,
        #[serde(default)]
        started_at: String,
    },
    SessionSpan {
        session_id: String,
        span_id: String,
        #[serde(default)]
        parent_span_id: Option<String>,
        #[serde(default)]
        span_type: String,
        #[serde(default)]
        operation: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        cost_usd: f64,
        #[serde(default)]
        duration_ms: u64,
        #[serde(default)]
        status: String,
        #[serde(default)]
        ts: String,
    },
    SessionStatusChanged {
        session_id: String,
        status: String,
        #[serde(default)]
        ts: String,
    },
    SessionEnded {
        session_id: String,
        status: String,
        #[serde(default)]
        ended_at: String,
    },
}

/// The SSE event names that carry a [`StreamEvent`].
pub const STREAM_EVENT_NAMES: [&str; 4] = [
    "session.started",
    "session.span",
    "session.status_changed",
    "session.ended",
];

impl StreamEvent {
    /// Decode a named session event; `None` for other events and for
    /// malformed payloads.
    pub fn from_sse(ev: &SseEvent) -> Option<Self> {
        if !STREAM_EVENT_NAMES.contains(&ev.event.as_str()) {
            return None;
        }
        serde_json::from_str(&ev.data).ok()
    }

    pub fn session_id(&self) -> &str {
        match self {
            StreamEvent::SessionStarted { session_id, .. }
            | StreamEvent::SessionSpan { session_id, .. }
            | StreamEvent::SessionStatusChanged { session_id, .. }
            | StreamEvent::SessionEnded { session_id, .. } => session_id,
        }
    }
}

// ───────────────────────── Query building ─────────────────────────

/// A query string with percent-encoded values, built in insertion order.
#[derive(Default)]
struct Query(Vec<String>);

impl Query {
    fn push(&mut self, key: &str, value: &str) {
        self.0.push(format!("{key}={}", encode(value)));
    }

    fn finish(self, base: &str) -> String {
        if self.0.is_empty() {
            base.to_string()
        } else {
            format!("{base}?{}", self.0.join("&"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::fake::FakeKernel;
    use crate::kernel::{Method, sse};
    use serde_json::json;

    #[test]
    fn session_query_matches_the_spa_order() {
        let overview = SessionQuery {
            limit: Some(200),
            status: Some("active".into()),
            kind: SessionKind::External,
        };
        assert_eq!(
            overview.path(),
            "/api/sessions?limit=200&status=active&kind=external"
        );
        let list = SessionQuery {
            limit: Some(100),
            ..Default::default()
        };
        assert_eq!(list.path(), "/api/sessions?limit=100");
    }

    #[test]
    fn rollups_send_kind_only_when_it_narrows() {
        let k = FakeKernel::new();
        k.on_get(
            "/api/analytics/cost",
            json!({ "by_model": [], "by_agent": [] }),
        );
        k.on_get(
            "/api/analytics/cost?kind=internal",
            json!({ "by_model": [], "by_agent": [] }),
        );
        cost(&k, SessionKind::All).unwrap();
        cost(&k, SessionKind::Internal).unwrap();
        assert_eq!(k.sent_to(Method::Get, "/api/analytics/cost").len(), 1);
        assert_eq!(
            k.sent_to(Method::Get, "/api/analytics/cost?kind=internal")
                .len(),
            1
        );
    }

    #[test]
    fn contribution_query_encodes_the_repo() {
        let q = ContributionQuery {
            repo: "acme/widgets".into(),
            kind: SessionKind::All,
            limit: Some(30),
            since: Some("30d".into()),
        };
        assert_eq!(
            q.path(),
            "/api/contributions?repo=acme%2Fwidgets&limit=30&since=30d"
        );
    }

    #[test]
    fn net_paths() {
        let k = FakeKernel::new();
        k.on_get(
            "/api/net/domains?since=24h&top=10",
            json!({ "domains": [] }),
        );
        k.on_get("/api/net/logs?limit=20", json!([]));
        k.on_get(
            "/api/net/stats?since=1h",
            json!({ "total_requests": 0, "total_request_bytes": 0, "total_response_bytes": 0, "by_host": [], "by_status": [] }),
        );
        net_domains(&k, Some("24h"), 10).unwrap();
        net_logs(&k, None, 20).unwrap();
        net_stats(&k, Some("1h")).unwrap();
    }

    #[test]
    fn status_decodes_either_case() {
        let s: SessionStatus = serde_json::from_value(json!("Active")).unwrap();
        assert_eq!(s, SessionStatus::Active);
        let s: SessionStatus = serde_json::from_value(json!("cancelled")).unwrap();
        assert_eq!(s, SessionStatus::Cancelled);
        let s: SessionStatus = serde_json::from_value(json!("Paused")).unwrap();
        assert_eq!(s.as_str(), "Paused");
        assert_eq!(SessionStatus::ended("failed"), SessionStatus::Failed);
        assert_eq!(SessionStatus::ended("ok"), SessionStatus::Completed);
    }

    #[test]
    fn decodes_named_stream_events() {
        let evs = sse::parse_all(
            "id: 1\nevent: session.started\ndata: {\"type\":\"session_started\",\"session_id\":\"s1\",\"agent_name\":\"a\",\"started_at\":\"2026-12-01T00:00:00Z\"}\n\n\
             event: heartbeat\ndata: x\n\n\
             id: 2\nevent: session.ended\ndata: {\"type\":\"session_ended\",\"session_id\":\"s1\",\"status\":\"failed\",\"ended_at\":\"2026-12-01T00:01:00Z\"}\n\n",
        );
        let decoded: Vec<_> = evs.iter().filter_map(StreamEvent::from_sse).collect();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].session_id(), "s1");
        assert!(
            matches!(&decoded[1], StreamEvent::SessionEnded { status, .. } if status == "failed")
        );
    }

    #[test]
    fn contribution_reference() {
        let pr: ContributionRow = serde_json::from_value(json!({
            "type": "pr", "number": 42, "url": "u", "state": "OPEN", "author": "a"
        }))
        .unwrap();
        assert_eq!(pr.reference(), "#42");
        let commit: ContributionRow = serde_json::from_value(json!({
            "type": "commit", "number": 0, "sha": "0123456789abcdef", "author": "a"
        }))
        .unwrap();
        assert_eq!(commit.reference(), "0123456");
    }
}
