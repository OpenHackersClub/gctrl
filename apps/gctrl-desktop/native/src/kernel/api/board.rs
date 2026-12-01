//! `/api/board/*` and `/api/team/*`: projects, issues, comments, gantt, dispatch.
//!
//! One function per route, with the bodies the board SPA's `api/client.ts`
//! sends. Wire types mirror the kernel's serde output (`gctrl-core`
//! `BoardProject`, `BoardIssue`, `BoardComment`, `BoardEvent`,
//! `AcceptanceRollup`, `TeamRecommendation`) and the gantt projection in
//! `board_gantt_for_project`.

use crate::kernel::{KernelClient, KernelExt, KernelResult, Request, encode};
use serde::{Deserialize, Serialize};

pub const BASE: &str = "/api/board";
pub const TEAM_RECOMMEND: &str = "/api/team/recommend";
pub const TEAM_RENDER: &str = "/api/team/render";

/// The actor the SPA sends for moves, comments and new issues. The desktop
/// app sends the same identity, so kernel audit trails read alike.
pub const ACTOR_ID: &str = "web-user";
pub const ACTOR_NAME: &str = "Web UI";
pub const ACTOR_TYPE: &str = "human";

/// The author of the auto-dispatch prompt comment, which orch reads.
pub const DISPATCH_AUTHOR: &str = "gctrl-dispatch";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueStatus {
    Backlog,
    Todo,
    InProgress,
    InReview,
    Done,
    Cancelled,
}

impl IssueStatus {
    pub const ALL: [IssueStatus; 6] = [
        IssueStatus::Backlog,
        IssueStatus::Todo,
        IssueStatus::InProgress,
        IssueStatus::InReview,
        IssueStatus::Done,
        IssueStatus::Cancelled,
    ];

    /// The wire value, as the move body carries it.
    pub fn as_str(self) -> &'static str {
        match self {
            IssueStatus::Backlog => "backlog",
            IssueStatus::Todo => "todo",
            IssueStatus::InProgress => "in_progress",
            IssueStatus::InReview => "in_review",
            IssueStatus::Done => "done",
            IssueStatus::Cancelled => "cancelled",
        }
    }

    /// `STATUS_LABELS` in the SPA's `types.ts`.
    pub fn label(self) -> &'static str {
        match self {
            IssueStatus::Backlog => "Backlog",
            IssueStatus::Todo => "To Do",
            IssueStatus::InProgress => "In Progress",
            IssueStatus::InReview => "In Review",
            IssueStatus::Done => "Done",
            IssueStatus::Cancelled => "Cancelled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub key: String,
    #[serde(default)]
    pub counter: i64,
    #[serde(default)]
    pub github_repo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub id: String,
    pub project_id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub status: IssueStatus,
    /// `urgent`, `high`, `medium`, `low` or `none`; the kernel stores free text.
    #[serde(default)]
    pub priority: String,
    #[serde(default)]
    pub assignee_id: Option<String>,
    #[serde(default)]
    pub assignee_name: Option<String>,
    /// `agent` or `human`.
    #[serde(default)]
    pub assignee_type: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub created_by_id: String,
    pub created_by_name: String,
    pub created_by_type: String,
    #[serde(default)]
    pub blocked_by: Vec<String>,
    #[serde(default)]
    pub blocking: Vec<String>,
    #[serde(default)]
    pub session_ids: Vec<String>,
    #[serde(default)]
    pub total_cost_usd: f64,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub pr_numbers: Vec<u32>,
    #[serde(default)]
    pub github_issue_number: Option<u32>,
    #[serde(default)]
    pub github_url: Option<String>,
    /// `YYYY-MM-DD`.
    #[serde(default)]
    pub start_date: Option<String>,
    /// `YYYY-MM-DD`.
    #[serde(default)]
    pub due_date: Option<String>,
    /// A Markdown checklist (`- [ ] shell: …`).
    #[serde(default)]
    pub acceptance_criteria: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoveResult {
    /// `null` when the kernel moved the issue but could not read it back.
    pub issue: Option<Issue>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub dispatched: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub issue_id: String,
    pub author_id: String,
    pub author_name: String,
    pub author_type: String,
    pub body: String,
    pub created_at: String,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IssueEvent {
    pub id: String,
    pub issue_id: String,
    pub event_type: String,
    pub actor_id: String,
    pub actor_name: String,
    pub actor_type: String,
    pub timestamp: String,
    #[serde(default)]
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcceptanceCheck {
    pub id: String,
    pub issue_id: String,
    pub check_idx: i64,
    /// `shell`, `test` or `http`.
    pub kind: String,
    pub command: String,
    /// `pending`, `running`, `pass` or `fail`.
    pub status: String,
    #[serde(default)]
    pub last_session_id: Option<String>,
    #[serde(default)]
    pub last_run_at: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcceptanceRollup {
    pub total: u64,
    pub passed: u64,
    pub failed: u64,
    pub pending: u64,
    #[serde(default)]
    pub running: u64,
    #[serde(default)]
    pub checks: Vec<AcceptanceCheck>,
}

/// One row of `GET /projects/{id}/gantt`: a narrower shape than [`Issue`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GanttIssue {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub status: IssueStatus,
    #[serde(default)]
    pub priority: String,
    #[serde(default)]
    pub assignee_id: Option<String>,
    #[serde(default)]
    pub assignee_name: Option<String>,
    #[serde(default)]
    pub assignee_type: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub start_date: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GanttRange {
    pub min: Option<String>,
    pub max: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GanttView {
    pub range: GanttRange,
    pub issues: Vec<GanttIssue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Persona {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub focus: String,
    #[serde(default)]
    pub prompt_prefix: String,
    #[serde(default)]
    pub owns: String,
    #[serde(default)]
    pub review_focus: String,
    #[serde(default)]
    pub pushes_back: String,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub key_specs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamRecommendation {
    pub personas: Vec<Persona>,
    #[serde(default)]
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderedPrompt {
    pub persona_id: String,
    pub name: String,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamRender {
    pub agents: Vec<RenderedPrompt>,
}

// ── Request bodies ──────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewProject<'a> {
    pub name: &'a str,
    pub key: &'a str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewIssue {
    pub project_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub priority: String,
    pub labels: Vec<String>,
    pub created_by_id: String,
    pub created_by_name: String,
    pub created_by_type: String,
}

impl NewIssue {
    /// A new issue created by [`ACTOR_ID`], as `useIssues.createIssue` sends it.
    pub fn by_user(
        project_id: &str,
        title: &str,
        description: Option<String>,
        priority: &str,
        labels: Vec<String>,
    ) -> Self {
        Self {
            project_id: project_id.into(),
            title: title.into(),
            description,
            priority: priority.into(),
            labels,
            created_by_id: ACTOR_ID.into(),
            created_by_name: ACTOR_NAME.into(),
            created_by_type: ACTOR_TYPE.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct MoveBody<'a> {
    status: &'a str,
    actor_id: &'a str,
    actor_name: &'a str,
    actor_type: &'a str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Assignee {
    pub assignee_id: String,
    pub assignee_name: String,
    pub assignee_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewComment {
    pub author_id: String,
    pub author_name: String,
    pub author_type: String,
    pub body: String,
}

impl NewComment {
    /// A comment by [`ACTOR_ID`], as the detail panel posts it.
    pub fn by_user(body: impl Into<String>) -> Self {
        Self {
            author_id: ACTOR_ID.into(),
            author_name: ACTOR_NAME.into(),
            author_type: ACTOR_TYPE.into(),
            body: body.into(),
        }
    }

    /// The auto-dispatch prompt comment.
    pub fn dispatch(body: impl Into<String>) -> Self {
        Self {
            author_id: DISPATCH_AUTHOR.into(),
            author_name: DISPATCH_AUTHOR.into(),
            author_type: "agent".into(),
            body: body.into(),
        }
    }
}

/// `PATCH /schedule` body. An absent field keeps the stored date; `Some(None)`
/// sends `null`, which clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SchedulePatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_date: Option<Option<String>>,
}

impl SchedulePatch {
    pub fn both(start: Option<String>, due: Option<String>) -> Self {
        Self {
            start_date: Some(start),
            due_date: Some(due),
        }
    }

    pub fn start(date: String) -> Self {
        Self {
            start_date: Some(Some(date)),
            due_date: None,
        }
    }

    pub fn due(date: String) -> Self {
        Self {
            start_date: None,
            due_date: Some(Some(date)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct RecommendBody<'a> {
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    labels: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct RenderContext<'a> {
    issue_key: &'a str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct RenderBody<'a> {
    persona_ids: &'a [String],
    context: RenderContext<'a>,
}

// ── Paths ───────────────────────────────────────────────────────────────

pub fn projects_path() -> String {
    format!("{BASE}/projects")
}

pub fn issues_path(project_id: &str) -> String {
    format!("{BASE}/issues?project_id={}", encode(project_id))
}

pub fn issue_path(id: &str, tail: &str) -> String {
    format!("{BASE}/issues/{}/{tail}", encode(id))
}

pub fn gantt_path(project_id: &str) -> String {
    format!("{BASE}/projects/{}/gantt", encode(project_id))
}

// ── Routes ──────────────────────────────────────────────────────────────

/// `GET /api/board/projects`.
pub fn projects(k: &dyn KernelClient) -> KernelResult<Vec<Project>> {
    k.get(&projects_path())
}

/// `POST /api/board/projects`.
pub fn create_project(k: &dyn KernelClient, name: &str, key: &str) -> KernelResult<Project> {
    k.call(Request::post(projects_path(), NewProject { name, key }))
}

/// `GET /api/board/issues?project_id=`. The kernel caps the list at 50.
pub fn issues(k: &dyn KernelClient, project_id: &str) -> KernelResult<Vec<Issue>> {
    k.get(&issues_path(project_id))
}

/// `POST /api/board/issues`.
pub fn create_issue(k: &dyn KernelClient, body: &NewIssue) -> KernelResult<Issue> {
    k.call(Request::post(format!("{BASE}/issues"), body))
}

/// `POST /api/board/issues/{id}/move`.
pub fn move_issue(k: &dyn KernelClient, id: &str, status: IssueStatus) -> KernelResult<MoveResult> {
    k.call(Request::post(
        issue_path(id, "move"),
        MoveBody {
            status: status.as_str(),
            actor_id: ACTOR_ID,
            actor_name: ACTOR_NAME,
            actor_type: ACTOR_TYPE,
        },
    ))
}

/// `POST /api/board/issues/{id}/assign`.
pub fn assign(k: &dyn KernelClient, id: &str, assignee: &Assignee) -> KernelResult<Issue> {
    k.call(Request::post(issue_path(id, "assign"), assignee))
}

/// `POST /api/board/issues/{id}/comment`.
pub fn add_comment(k: &dyn KernelClient, id: &str, comment: &NewComment) -> KernelResult<Comment> {
    k.call(Request::post(issue_path(id, "comment"), comment))
}

/// `GET /api/board/issues/{id}/comments`.
pub fn comments(k: &dyn KernelClient, id: &str) -> KernelResult<Vec<Comment>> {
    k.get(&issue_path(id, "comments"))
}

/// `GET /api/board/issues/{id}/events`.
pub fn events(k: &dyn KernelClient, id: &str) -> KernelResult<Vec<IssueEvent>> {
    k.get(&issue_path(id, "events"))
}

/// `GET /api/board/issues/{id}/acceptance`.
pub fn acceptance(k: &dyn KernelClient, id: &str) -> KernelResult<AcceptanceRollup> {
    k.get(&issue_path(id, "acceptance"))
}

/// `PATCH /api/board/issues/{id}/schedule`.
pub fn schedule(k: &dyn KernelClient, id: &str, patch: &SchedulePatch) -> KernelResult<Issue> {
    k.call(Request::patch(issue_path(id, "schedule"), patch))
}

/// `GET /api/board/projects/{id}/gantt`.
pub fn gantt(k: &dyn KernelClient, project_id: &str) -> KernelResult<GanttView> {
    k.get(&gantt_path(project_id))
}

/// `POST /api/team/recommend`. Empty `labels` are left out of the body.
pub fn recommend(k: &dyn KernelClient, labels: &[String]) -> KernelResult<TeamRecommendation> {
    k.call(Request::post(TEAM_RECOMMEND, RecommendBody { labels }))
}

/// `POST /api/team/render` with `context.issue_key`.
pub fn render(
    k: &dyn KernelClient,
    persona_ids: &[String],
    issue_key: &str,
) -> KernelResult<TeamRender> {
    k.call(Request::post(
        TEAM_RENDER,
        RenderBody {
            persona_ids,
            context: RenderContext { issue_key },
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::Method;
    use crate::kernel::fake::FakeKernel;
    use serde_json::json;

    #[test]
    fn move_sends_the_spa_actor() {
        let fake = FakeKernel::new();
        fake.on_post(
            "/api/board/issues/A-1/move",
            json!({ "issue": null, "task_id": null, "dispatched": false }),
        );
        let r = move_issue(&fake, "A-1", IssueStatus::InProgress).unwrap();
        assert_eq!(r.issue, None);
        let sent = fake.sent_to(Method::Post, "/api/board/issues/A-1/move");
        assert_eq!(
            sent[0].body,
            Some(json!({
                "status": "in_progress",
                "actor_id": "web-user",
                "actor_name": "Web UI",
                "actor_type": "human",
            }))
        );
    }

    #[test]
    fn schedule_patch_omits_absent_fields_and_sends_null_to_clear() {
        assert_eq!(
            serde_json::to_value(SchedulePatch::start("2026-05-01".into())).unwrap(),
            json!({ "start_date": "2026-05-01" })
        );
        assert_eq!(
            serde_json::to_value(SchedulePatch::both(Some("2026-05-01".into()), None)).unwrap(),
            json!({ "start_date": "2026-05-01", "due_date": null })
        );
    }

    #[test]
    fn recommend_leaves_out_empty_labels() {
        let fake = FakeKernel::new();
        fake.on_post(TEAM_RECOMMEND, json!({ "personas": [], "rationale": "" }));
        recommend(&fake, &[]).unwrap();
        recommend(&fake, &["ui".to_string()]).unwrap();
        let sent = fake.sent_to(Method::Post, TEAM_RECOMMEND);
        assert_eq!(sent[0].body, Some(json!({})));
        assert_eq!(sent[1].body, Some(json!({ "labels": ["ui"] })));
    }

    #[test]
    fn render_carries_the_issue_key() {
        let fake = FakeKernel::new();
        fake.on_post(TEAM_RENDER, json!({ "agents": [] }));
        render(&fake, &["engineer".to_string()], "A-1").unwrap();
        assert_eq!(
            fake.sent()[0].body,
            Some(json!({ "persona_ids": ["engineer"], "context": { "issue_key": "A-1" } }))
        );
    }

    #[test]
    fn paths_encode_segments() {
        assert_eq!(issues_path("p 1"), "/api/board/issues?project_id=p%201");
        assert_eq!(issue_path("A-1", "events"), "/api/board/issues/A-1/events");
        assert_eq!(gantt_path("p1"), "/api/board/projects/p1/gantt");
    }
}
