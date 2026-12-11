//! `/api/agents*` (list, detail, open, approve, gather), plus the two routes
//! the agents board joins in: pending inbox requests (the Needs you column)
//! and the macOS Spaces a gather can target. Contract:
//! `vault/specs/architecture/apps/agent-panel.md` § HTTP API.

use crate::kernel::client::AGENTS_READ_TIMEOUT;
use crate::kernel::client::RawBody;
use crate::kernel::{KernelClient, KernelExt, KernelResult, Request, encode};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const LIST_PATH: &str = "/api/agents";
pub const GATHER_PATH: &str = "/api/agents/gather";
pub const GRAPH_PATH: &str = "/api/agents/graph";
pub const SPACES_PATH: &str = "/api/macos/spaces";
/// Pending, actionable inbox requests, as the SPA's `useAgents` asks for them.
pub const PENDING_REQUESTS_PATH: &str =
    "/api/inbox/messages?status=pending&requires_action=true&limit=500";

/// A gather stops each idle run and waits up to 5 s for it to exit, for at
/// most 32 runs.
pub const GATHER_TIMEOUT: Duration = Duration::from_secs(180);

/// The agent CLI that owns a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Harness {
    ClaudeCode,
    Codex,
    Hermes,
    Pi,
    Antigravity,
    /// A harness this build does not know yet.
    #[serde(other)]
    Other,
}

impl Harness {
    pub fn as_str(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "claude-code",
            Harness::Codex => "codex",
            Harness::Hermes => "hermes",
            Harness::Pi => "pi",
            Harness::Antigravity => "antigravity",
            Harness::Other => "other",
        }
    }
}

/// Kernel-derived state. Needs you is computed by the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    Idle,
    Resumable,
    Done,
}

impl RunState {
    pub fn as_str(self) -> &'static str {
        match self {
            RunState::Running => "running",
            RunState::Idle => "idle",
            RunState::Resumable => "resumable",
            RunState::Done => "done",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveStatus {
    Busy,
    Idle,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveInfo {
    pub pid: u32,
    pub tty: Option<String>,
    pub status: LiveStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrLink {
    pub number: u64,
    pub url: String,
    #[serde(default)]
    pub repository: Option<String>,
}

/// Where a run's work stands, as the agent last reported it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub current_step: Option<String>,
    #[serde(default)]
    pub steps_done: u32,
    #[serde(default)]
    pub steps_total: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapStep {
    pub text: String,
    /// `pending`, `in_progress` or `completed`.
    pub status: String,
}

/// One hand-off row. Approve sends the row back unchanged as `expected`, so
/// the field set and their omission rules match the kernel's `MapHandoff`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MapHandoff {
    pub who: String,
    /// `signoff`, `ops` or `task`.
    #[serde(rename = "type")]
    pub kind: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<u32>,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapRef {
    /// `pr` or `issue`.
    pub kind: String,
    pub repo: String,
    pub number: u64,
    pub url: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapReport {
    pub slug: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub unanswered: Option<u32>,
    #[serde(default)]
    pub done: bool,
}

/// The map's GitHub refs and reports plus the run's PR; only the list
/// carries it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunLinks {
    #[serde(default)]
    pub refs: Vec<MapRef>,
    #[serde(default)]
    pub reports: Vec<MapReport>,
    /// When the map last changed, else the run's `updated_at`.
    pub at: String,
}

/// What a session reports about its own work (agent-panel.md § Terms).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionMap {
    /// `session-map`, `transcript`, `kernel` or `codex-goal`.
    pub source: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub goal_pinned: bool,
    #[serde(default)]
    pub goal_paused_for: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub steps: Vec<MapStep>,
    #[serde(default)]
    pub handoffs: Vec<MapHandoff>,
    #[serde(default)]
    pub refs: Vec<MapRef>,
    #[serde(default)]
    pub reports: Vec<MapReport>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// One conversation in one harness (agent-panel.md § Model).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRun {
    pub id: String,
    pub harness: Harness,
    pub native_id: String,
    pub title: String,
    #[serde(default)]
    pub name: Option<String>,
    pub project_key: String,
    pub cwd: String,
    pub cwd_exists: bool,
    #[serde(default)]
    pub worktree: Option<String>,
    #[serde(default)]
    pub git_branch: Option<String>,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub progress: Option<Progress>,
    /// Only `GET /api/agents/{id}` carries it.
    #[serde(default)]
    pub map: Option<SessionMap>,
    /// Only the list carries it.
    #[serde(default)]
    pub links: Option<RunLinks>,
    #[serde(default)]
    pub last_prompt: Option<String>,
    #[serde(default)]
    pub pr: Option<PrLink>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub tokens: Option<i64>,
    #[serde(default)]
    pub model: Option<String>,
    pub started_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub headless: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub stale: bool,
    #[serde(default)]
    pub live: Option<LiveInfo>,
    pub state: RunState,
    #[serde(default)]
    pub resume_command: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hidden {
    pub headless: u64,
    pub stale: u64,
}

/// `GET /api/agents`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRunsResponse {
    pub generated_at: String,
    pub runs: Vec<AgentRun>,
    #[serde(default)]
    pub hidden: Hidden,
    /// Runs a gather waits on until their turn ends.
    #[serde(default)]
    pub gather_queue: Vec<String>,
}

/// An agent a hand-off names that matches no run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphAgent {
    pub id: String,
    pub label: String,
}

/// One aggregated link between two runs, or from a run to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    /// `message` or `handoff`.
    pub kind: String,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub first_at: Option<String>,
    #[serde(default)]
    pub last_at: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
}

fn complete_default() -> bool {
    true
}

/// `GET /api/agents/graph`: the agent network (agent-panel.md § Agent
/// network). `complete` is false while the first transcript scan runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphResponse {
    #[serde(default)]
    pub generated_at: String,
    #[serde(default = "complete_default")]
    pub complete: bool,
    #[serde(default)]
    pub runs: Vec<AgentRun>,
    #[serde(default)]
    pub agents: Vec<GraphAgent>,
    #[serde(default)]
    pub edges: Vec<GraphEdge>,
    #[serde(default)]
    pub unresolved: u32,
}

/// One node of a run's task graph. Every field but `id`, `kind` and `label`
/// is optional.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskNode {
    pub id: String,
    /// `goal`, `step`, `task`, `subagent`, `peer`, `handoff` or `ref`.
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub done_at: Option<String>,
    /// A `peer` node's run id.
    #[serde(default)]
    pub run: Option<String>,
    /// A `ref` node's link.
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEdge {
    pub from: String,
    pub to: String,
    /// `step`, `next`, `blocks`, `spawned`, `message`, `task`, `handoff`
    /// or `ref`.
    pub kind: String,
}

/// An image a run produced, listed on the node it belongs to (agent-panel.md
/// § Captures).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capture {
    pub id: String,
    /// The task-graph node the capture belongs to.
    pub node: String,
    /// `transcript` or `posted`.
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub caption: Option<String>,
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    #[serde(default)]
    pub media_type: String,
    #[serde(default)]
    pub at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Truncated {
    #[serde(default)]
    pub tasks: u32,
    #[serde(default)]
    pub subagents: u32,
    #[serde(default)]
    pub captures: u32,
}

/// `GET /api/agents/{id}/tasks`: one run's task graph (agent-panel.md
/// § Task graph).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TasksResponse {
    #[serde(default)]
    pub id: String,
    #[serde(default = "complete_default")]
    pub complete: bool,
    #[serde(default)]
    pub nodes: Vec<TaskNode>,
    #[serde(default)]
    pub edges: Vec<TaskEdge>,
    /// Newest first. A kernel that predates captures omits it.
    #[serde(default)]
    pub captures: Vec<Capture>,
    #[serde(default)]
    pub truncated: Truncated,
}

/// `POST /api/agents/{id}/open` and `/approve`. `action` is `focused`,
/// `launched`, `typed` or `none`, prefixed `would_` on a dry run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenResult {
    pub action: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApproveBody<'a> {
    pub n: u32,
    pub expected: &'a MapHandoff,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GatherBody<'a> {
    pub ids: &'a [String],
    pub close_old: bool,
}

/// One run's outcome in a gather: `resumed`, `moved`, `queued`, `stopped`
/// or `skipped`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatherItem {
    pub id: String,
    pub action: String,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatherResult {
    #[serde(default)]
    pub window_id: Option<i64>,
    pub items: Vec<GatherItem>,
}

/// An inbox message, with the fields the Needs you join reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InboxMessage {
    pub id: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub status: String,
    #[serde(default)]
    pub requires_action: bool,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub context: serde_json::Map<String, serde_json::Value>,
}

/// A macOS Space from driver-macos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacosSpace {
    pub id: i64,
    #[serde(default)]
    pub display_id: i64,
    #[serde(default)]
    pub display_uuid: String,
    #[serde(default)]
    pub index: i64,
    /// `user`, `fullscreen` or `tiled`.
    pub kind: String,
    #[serde(default)]
    pub name: Option<String>,
    pub system_label: String,
    #[serde(default)]
    pub is_current: bool,
}

pub fn list_path(include_headless: bool, include_stale: bool) -> String {
    format!("{LIST_PATH}?include_headless={include_headless}&include_stale={include_stale}")
}

pub fn run_path(id: &str) -> String {
    format!("{LIST_PATH}/{}", encode(id))
}

pub fn tasks_path(id: &str) -> String {
    format!("{}/tasks", run_path(id))
}

pub fn capture_path(run_id: &str, capture_id: &str) -> String {
    format!("{}/captures/{}", run_path(run_id), encode(capture_id))
}

pub fn open_path(id: &str) -> String {
    format!("{}/open", run_path(id))
}

pub fn approve_path(id: &str) -> String {
    format!("{}/approve", run_path(id))
}

pub fn cancel_gather_path(id: &str) -> String {
    format!("{}/gather", run_path(id))
}

pub fn switch_space_path(space_id: i64) -> String {
    format!("{SPACES_PATH}/{space_id}/switch")
}

/// `GET /api/agents`: every indexed run, filtered by the two toggles.
pub fn list(
    k: &dyn KernelClient,
    include_headless: bool,
    include_stale: bool,
) -> KernelResult<AgentRunsResponse> {
    k.call(Request::get(list_path(include_headless, include_stale)).timeout(AGENTS_READ_TIMEOUT))
}

/// `GET /api/agents/{id}`: one run with its session map. It refreshes the
/// same index as the list, so it takes the list's timeout.
pub fn get(k: &dyn KernelClient, id: &str) -> KernelResult<AgentRun> {
    k.call(Request::get(run_path(id)).timeout(AGENTS_READ_TIMEOUT))
}

/// `GET /api/agents/graph`: the agent network. The first call starts the
/// kernel's transcript scan, so an early answer can be incomplete.
pub fn graph(k: &dyn KernelClient) -> KernelResult<GraphResponse> {
    k.call(Request::get(GRAPH_PATH).timeout(AGENTS_READ_TIMEOUT))
}

/// `GET /api/agents/{id}/tasks`: one run's task graph; 404 for an unknown id.
pub fn tasks(k: &dyn KernelClient, id: &str) -> KernelResult<TasksResponse> {
    k.call(Request::get(tasks_path(id)).timeout(AGENTS_READ_TIMEOUT))
}

/// `GET /api/agents/{id}/captures/{capture}`: one capture's image and its
/// `Content-Type`; 404 when the run's task graph lists no such capture.
pub fn capture(k: &dyn KernelClient, run_id: &str, capture_id: &str) -> KernelResult<RawBody> {
    k.send_bytes(Request::get(capture_path(run_id, capture_id)).timeout(AGENTS_READ_TIMEOUT))
}

/// `POST /api/agents/{id}/open`: focus the live pane, or resume the run in
/// a new iTerm2 tab. It re-probes liveness first.
pub fn open(k: &dyn KernelClient, id: &str) -> KernelResult<OpenResult> {
    k.call(Request::post(open_path(id), serde_json::Value::Null).timeout(AGENTS_READ_TIMEOUT))
}

/// `POST /api/agents/{id}/approve`: type `\N approve` into the run's iTerm2
/// session. `expected` is the complete displayed row.
pub fn approve(k: &dyn KernelClient, id: &str, expected: &MapHandoff) -> KernelResult<OpenResult> {
    let body = ApproveBody {
        n: expected.n.unwrap_or_default(),
        expected,
    };
    k.call(Request::post(approve_path(id), body).timeout(AGENTS_READ_TIMEOUT))
}

/// `POST /api/agents/gather`: resume `ids` as tabs of one new iTerm2 window
/// on the active Space.
pub fn gather(k: &dyn KernelClient, ids: &[String], close_old: bool) -> KernelResult<GatherResult> {
    k.call(Request::post(GATHER_PATH, GatherBody { ids, close_old }).timeout(GATHER_TIMEOUT))
}

/// `DELETE /api/agents/{id}/gather`: drop a run from the gather queue.
pub fn cancel_gather(k: &dyn KernelClient, id: &str) -> KernelResult<()> {
    k.send(Request::delete(cancel_gather_path(id))).map(|_| ())
}

/// `GET /api/inbox/messages`: open requests for the operator.
pub fn pending_requests(k: &dyn KernelClient) -> KernelResult<Vec<InboxMessage>> {
    k.get(PENDING_REQUESTS_PATH)
}

/// `GET /api/macos/spaces`.
pub fn spaces(k: &dyn KernelClient) -> KernelResult<Vec<MacosSpace>> {
    k.get(SPACES_PATH)
}

/// `POST /api/macos/spaces/{id}/switch`: answers once the Space is active.
pub fn switch_space(k: &dyn KernelClient, space_id: i64) -> KernelResult<()> {
    k.send(Request::post(
        switch_space_path(space_id),
        serde_json::Value::Null,
    ))
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_encode_run_ids() {
        assert_eq!(
            list_path(false, true),
            "/api/agents?include_headless=false&include_stale=true"
        );
        assert_eq!(run_path("claude:abc"), "/api/agents/claude%3Aabc");
        assert_eq!(open_path("codex:x"), "/api/agents/codex%3Ax/open");
        assert_eq!(approve_path("pi:y"), "/api/agents/pi%3Ay/approve");
        assert_eq!(switch_space_path(7), "/api/macos/spaces/7/switch");
        assert_eq!(tasks_path("claude:abc"), "/api/agents/claude%3Aabc/tasks");
    }

    #[test]
    fn graph_and_task_responses_decode_the_documented_shapes() {
        let graph: GraphResponse = serde_json::from_value(serde_json::json!({
            "generated_at": "2026-12-10T09:00:00Z",
            "complete": false,
            "runs": [],
            "agents": [{"id": "who:codex", "label": "codex"}],
            "edges": [{"from": "claude:a", "to": "who:codex", "kind": "handoff",
                       "count": 1, "last_at": "2026-12-10T08:00:00Z"}],
            "unresolved": 3
        }))
        .unwrap();
        assert!(!graph.complete);
        assert_eq!(graph.edges[0].count, 1);
        assert_eq!(graph.edges[0].summary, None);

        let tasks: TasksResponse = serde_json::from_value(serde_json::json!({
            "id": "claude:a",
            "nodes": [{"id": "goal", "kind": "goal", "label": "G"}],
            "edges": [{"from": "goal", "to": "goal", "kind": "step"}]
        }))
        .unwrap();
        assert!(tasks.complete, "a response without the flag is complete");
        assert_eq!(tasks.truncated, Truncated::default());
        assert!(tasks.captures.is_empty(), "an older kernel has no captures");

        let with: TasksResponse = serde_json::from_value(serde_json::json!({
            "id": "claude:a",
            "nodes": [],
            "edges": [],
            "captures": [
                {"id": "p.3f9c", "node": "step:1", "source": "posted", "label": "a.gif",
                 "caption": "Typing", "media_type": "image/gif", "at": "2026-12-10T08:16:00Z"},
                {"id": "t.main.1.0", "node": "goal", "label": "b.png", "media_type": "image/png"}
            ],
            "truncated": {"tasks": 0, "subagents": 0, "captures": 4}
        }))
        .unwrap();
        assert_eq!(with.captures.len(), 2);
        assert_eq!(with.captures[0].caption.as_deref(), Some("Typing"));
        assert_eq!(with.captures[1].caption, None);
        assert_eq!(with.truncated.captures, 4);
        assert_eq!(
            capture_path("claude:a", "t.main.1.0"),
            "/api/agents/claude%3Aa/captures/t.main.1.0"
        );
    }

    #[test]
    fn approve_body_echoes_the_row_as_the_kernel_reads_it() {
        let row = MapHandoff {
            who: "operator".into(),
            kind: "signoff".into(),
            action: "Merge change".into(),
            why: None,
            n: Some(1),
            pinned: false,
        };
        let body = serde_json::to_value(ApproveBody {
            n: 1,
            expected: &row,
        })
        .unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "n": 1,
                "expected": {"who": "operator", "type": "signoff", "action": "Merge change", "n": 1, "pinned": false}
            })
        );
    }

    #[test]
    fn unknown_enum_values_decode_leniently() {
        let h: Harness = serde_json::from_str("\"aider\"").unwrap();
        assert_eq!(h, Harness::Other);
        let h: Harness = serde_json::from_str("\"antigravity\"").unwrap();
        assert_eq!(h, Harness::Antigravity);
        assert_eq!(h.as_str(), "antigravity");
        let s: LiveStatus = serde_json::from_str("\"sleeping\"").unwrap();
        assert_eq!(s, LiveStatus::Unknown);
    }
}
