//! Wire types for `/api/agents/*`. Field meanings: spec § Model.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Harness {
    ClaudeCode,
    Codex,
    Hermes,
    Pi,
    Antigravity,
}

impl Harness {
    pub const ALL: [Harness; 5] = [
        Harness::ClaudeCode,
        Harness::Codex,
        Harness::Hermes,
        Harness::Pi,
        Harness::Antigravity,
    ];

    /// Prefix of a run id: `claude:<id>`, `codex:<id>`, `hermes:<id>`, `pi:<id>`,
    /// `antigravity:<id>`.
    pub const fn prefix(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "claude",
            Harness::Codex => "codex",
            Harness::Hermes => "hermes",
            Harness::Pi => "pi",
            Harness::Antigravity => "antigravity",
        }
    }

    /// The command that starts a new interactive run, which takes the first
    /// prompt as its last argument (spec § Start a run). None for a harness
    /// whose CLI takes a prompt only in one-shot mode.
    pub fn start_argv(self) -> Option<Vec<String>> {
        match self {
            Harness::ClaudeCode => Some(vec!["claude".into()]),
            Harness::Codex => Some(vec!["codex".into()]),
            // `agy -i` takes the prompt as its own value, so the launcher's
            // trailing `-- <prompt>` does not reach it.
            Harness::Hermes | Harness::Pi | Harness::Antigravity => None,
        }
    }

    /// The fixed resume command for `native_id` (spec § Open and resume).
    pub fn resume_argv(self, native_id: &str) -> Vec<String> {
        let argv: Vec<&str> = match self {
            Harness::ClaudeCode => vec!["claude", "--resume", native_id],
            Harness::Codex => vec!["codex", "resume", "-c", "tui.resume_cwd=current", native_id],
            Harness::Hermes => vec!["hermes", "--resume", native_id],
            Harness::Pi => vec!["pi", "--session", native_id],
            Harness::Antigravity => vec!["agy", "--conversation", native_id],
        };
        argv.into_iter().map(str::to_string).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    Idle,
    Resumable,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveStatus {
    Busy,
    Idle,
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
    pub repository: Option<String>,
}

/// Where a run's work stands, as the agent last reported it (the Claude
/// session map: `status`, one-line `summary`, step list).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// `active`, `blocked`, `handoff` or `done`.
    pub status: Option<String>,
    pub summary: Option<String>,
    /// The step marked in progress, else the first pending one.
    pub current_step: Option<String>,
    pub steps_done: u32,
    pub steps_total: u32,
}

/// One step of a session map. `status` is `pending`, `in_progress` or `completed`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapStep {
    pub text: String,
    pub status: String,
}

/// One open hand-off. `who` is `operator`, an agent, or a session (`s-<id>`);
/// `type` is `signoff`, `ops` or `task`; `n` is the `\N` the reply gave it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapHandoff {
    pub who: String,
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

/// A GitHub issue or PR the session touched; `roles` lists what it did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapRef {
    pub kind: String,
    pub repo: String,
    pub number: u64,
    pub url: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// The links a run contributes to its project's line on the board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunLinks {
    pub refs: Vec<MapRef>,
    pub reports: Vec<MapReport>,
    /// When the map last changed, else the run's `updated_at` (RFC 3339).
    pub at: String,
}

/// A report page the session drafted or opened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapReport {
    pub slug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unanswered: Option<u32>,
    #[serde(default)]
    pub done: bool,
}

/// What a session reports about its own work: the session map. The shape
/// follows the Claude Code session-map mod and is harness-neutral; any
/// harness can report one through `POST /api/agents/{id}/map`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionMap {
    /// `session-map` (the Claude Code mod's store), `transcript` (parsed
    /// from the run's own records) or `kernel` (reported to the kernel).
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    /// The goal came from `/goal`; the agent's updates keep it.
    #[serde(default)]
    pub goal_pinned: bool,
    /// Why a `/goal` waits on the operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_paused_for: Option<String>,
    /// `active`, `blocked`, `handoff` or `done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub steps: Vec<MapStep>,
    #[serde(default)]
    pub handoffs: Vec<MapHandoff>,
    #[serde(default)]
    pub refs: Vec<MapRef>,
    #[serde(default)]
    pub reports: Vec<MapReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl SessionMap {
    /// The card summary: status, summary, current step and step counts.
    pub fn progress(&self) -> Progress {
        let current = self
            .steps
            .iter()
            .find(|s| s.status == "in_progress")
            .or_else(|| self.steps.iter().find(|s| s.status == "pending"))
            .map(|s| s.text.clone());
        Progress {
            status: if self.goal_paused_for.is_some() {
                Some("blocked".into())
            } else {
                self.status.clone()
            },
            summary: self.summary.clone(),
            current_step: current,
            steps_done: self
                .steps
                .iter()
                .filter(|s| s.status == "completed")
                .count() as u32,
            steps_total: self.steps.len() as u32,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRun {
    pub id: String,
    pub harness: Harness,
    pub native_id: String,
    pub title: String,
    pub name: Option<String>,
    pub project_key: String,
    pub cwd: String,
    pub cwd_exists: bool,
    pub worktree: Option<String>,
    /// The project's main Git checkout; where a new run in this project starts.
    #[serde(skip)]
    pub checkout: Option<String>,
    pub git_branch: Option<String>,
    /// The outcome the run is working toward, one line.
    pub goal: Option<String>,
    pub progress: Option<Progress>,
    /// The full session map; `GET /api/agents/{id}` carries it, the list does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<SessionMap>,
    /// The map's GitHub refs and reports and the run's PR, for the
    /// project's links line. Only the list carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<RunLinks>,
    pub last_prompt: Option<String>,
    pub pr: Option<PrLink>,
    pub cost_usd: Option<f64>,
    pub tokens: Option<i64>,
    pub model: Option<String>,
    pub started_at: String,
    pub updated_at: String,
    pub headless: bool,
    pub archived: bool,
    pub stale: bool,
    pub live: Option<LiveInfo>,
    pub state: RunState,
    pub resume_command: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Hidden {
    pub headless: usize,
    pub stale: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListResponse {
    pub generated_at: String,
    pub runs: Vec<AgentRun>,
    pub hidden: Hidden,
    /// Run ids waiting for their turn to end before a gather moves them.
    #[serde(default)]
    pub gather_queue: Vec<String>,
}

/// One run's outcome in a gather (spec § Gather into a Space).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatherItem {
    pub id: String,
    /// `resumed`, `moved`, `queued` or `skipped`.
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatherResponse {
    /// iTerm2 window id that holds the gathered tabs; None when nothing opened.
    pub window_id: Option<i64>,
    pub items: Vec<GatherItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenResponse {
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

/// One aggregated link of the agent network (spec § Agent network).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphEdge {
    /// A run id.
    pub from: String,
    /// A run id, or `who:<name>` for an agent that names no run.
    pub to: String,
    /// `message` or `handoff`.
    pub kind: String,
    pub count: u32,
    pub first_at: String,
    pub last_at: String,
    /// The newest message's summary or hand-off action, at most 120 characters.
    pub summary: String,
}

/// A hand-off recipient that names no run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphAgent {
    pub id: String,
    pub label: String,
}

/// `GET /api/agents/graph`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphResponse {
    pub generated_at: String,
    /// False while the first transcript scan runs.
    pub complete: bool,
    /// Every run at either end of an edge, in the list shape.
    pub runs: Vec<AgentRun>,
    pub agents: Vec<GraphAgent>,
    pub edges: Vec<GraphEdge>,
    /// Messages whose sender or receiver matches no run.
    pub unresolved: usize,
}

/// One node of a run's task graph (spec § Task graph). Fields other than
/// `id`, `kind` and `label` are left out when empty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskNode {
    pub id: String,
    /// `goal`, `step`, `task`, `subagent`, `peer`, `handoff` or `ref`.
    pub kind: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<String>,
    /// The run a `peer` node stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `kind` is `step`, `next`, `blocks`, `task`, `spawned`, `message`,
/// `handoff` or `ref`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskEdge {
    pub from: String,
    pub to: String,
    pub kind: String,
}

/// Tasks and sub-agents dropped past the keep limit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Truncated {
    pub tasks: usize,
    pub subagents: usize,
    #[serde(default)]
    pub captures: usize,
}

/// An image a run produced, listed with the node it belongs to (spec § Captures).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Capture {
    /// `t.<file>.<offset>.<n>` (transcript) or `p.<hash>` (posted).
    pub id: String,
    pub node: String,
    /// `transcript` or `posted`.
    pub source: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    pub media_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// `GET /api/agents/{id}/tasks`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskGraph {
    pub id: String,
    pub complete: bool,
    pub nodes: Vec<TaskNode>,
    pub edges: Vec<TaskEdge>,
    /// Newest first.
    #[serde(default)]
    pub captures: Vec<Capture>,
    pub truncated: Truncated,
}
