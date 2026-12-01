//! Auto-dispatch, from `autoDispatch` in the SPA's `App.tsx`. A move into
//! In Progress gathers the issue's comments and events, asks the kernel to
//! recommend personas, renders their prompts, assigns the lead persona, and
//! posts the prompt comment that orch picks up.
//!
//! Each step is best-effort the way the SPA's is: failed context reads and a
//! failed recommend, render or assign still post the comment. Only a failed
//! comment fails the dispatch.

use super::style::{local_date, thousands};
use crate::kernel::api::board::{self, Assignee, Comment, Issue, IssueEvent, NewComment};
use crate::kernel::{KernelClient, KernelResult};

/// The checklist that heads every dispatch comment.
const CHECK_FIRST: &str = "## IMPORTANT: Check current implementation first\n\n\
Before starting work, you MUST:\n\
1. Run `git log --oneline -20` to see recent commits\n\
2. Run `git diff main..HEAD --stat` to see what's already changed\n\
3. Read any linked PRs or sessions listed below\n\
4. Check the issue comments below for prior work notes\n\
5. Do NOT redo work that is already done — build on it\n";

/// What a finished dispatch reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dispatched {
    pub issue_id: String,
    /// The lead persona assigned to the issue, when one was recommended.
    pub persona: Option<String>,
}

impl Dispatched {
    /// The success toast.
    pub fn message(&self) -> String {
        match &self.persona {
            Some(name) => format!("Dispatched {name} on {}", self.issue_id),
            None => format!("Dispatch context posted on {}", self.issue_id),
        }
    }
}

/// The error toast when the prompt comment could not be posted.
pub fn failure_message(issue_id: &str) -> String {
    format!("Dispatch note failed for {issue_id} — issue still moved")
}

/// Run the sequence on the calling thread. Requests, in order: comments,
/// events, `team.recommend`, then (with personas) `team.render` and
/// `issues.assign`, then the prompt comment.
pub fn run(k: &dyn KernelClient, issue: &Issue) -> KernelResult<Dispatched> {
    let comments = board::comments(k, &issue.id).unwrap_or_default();
    let events = board::events(k, &issue.id).unwrap_or_default();
    let (persona, prompts) = recommend_and_assign(k, issue).unwrap_or((None, None));
    let body = comment_body(issue, &comments, &events, prompts.as_deref());
    board::add_comment(k, &issue.id, &NewComment::dispatch(body))?;
    Ok(Dispatched {
        issue_id: issue.id.clone(),
        persona,
    })
}

/// The lead persona's name and the rendered `## Agent:` prompts. Both stay
/// `None` unless every step through `assign` succeeds.
fn recommend_and_assign(
    k: &dyn KernelClient,
    issue: &Issue,
) -> KernelResult<(Option<String>, Option<String>)> {
    let rec = board::recommend(k, &issue.labels)?;
    let Some(lead) = rec.personas.first() else {
        return Ok((None, None));
    };
    let ids: Vec<String> = rec.personas.iter().map(|p| p.id.clone()).collect();
    let rendered = board::render(k, &ids, &issue.id)?;
    board::assign(
        k,
        &issue.id,
        &Assignee {
            assignee_id: lead.id.clone(),
            assignee_name: lead.name.clone(),
            assignee_type: "agent".into(),
        },
    )?;
    let prompts = (!rendered.agents.is_empty()).then(|| {
        rendered
            .agents
            .iter()
            .map(|a| format!("## Agent: {}\n\n{}", a.name, a.prompt))
            .collect::<Vec<_>>()
            .join("\n\n---\n\n")
    });
    Ok((Some(lead.name.clone()), prompts))
}

/// The prompt comment body: sections joined by `---` rules.
pub fn comment_body(
    issue: &Issue,
    comments: &[Comment],
    events: &[IssueEvent],
    agent_prompts: Option<&str>,
) -> String {
    let mut sections = vec![CHECK_FIRST.to_string()];

    if let Some(desc) = issue.description.as_deref().filter(|d| !d.is_empty()) {
        sections.push(format!("## Description\n\n{desc}"));
    }

    if !comments.is_empty() {
        let lines: Vec<String> = comments
            .iter()
            .map(|c| {
                let body: String = c.body.chars().take(200).collect();
                format!(
                    "- **{}** ({}): {body}",
                    c.author_name,
                    local_date(&c.created_at)
                )
            })
            .collect();
        sections.push(format!("## Prior Comments\n\n{}", lines.join("\n")));
    }

    if !issue.session_ids.is_empty() {
        let lines: Vec<String> = issue
            .session_ids
            .iter()
            .map(|s| format!("- `{s}`"))
            .collect();
        sections.push(format!(
            "## Linked Sessions\n\n{}\n\nTotal cost: ${:.2} / {} tokens",
            lines.join("\n"),
            issue.total_cost_usd,
            thousands(issue.total_tokens)
        ));
    }

    if !issue.pr_numbers.is_empty() {
        let lines: Vec<String> = issue
            .pr_numbers
            .iter()
            .map(|n| format!("- PR #{n}"))
            .collect();
        sections.push(format!("## Linked PRs\n\n{}", lines.join("\n")));
    }

    let changes: Vec<String> = events
        .iter()
        .filter(|e| e.event_type == "status_changed")
        .map(|e| {
            format!(
                "- {} changed status ({})",
                e.actor_name,
                local_date(&e.timestamp)
            )
        })
        .collect();
    if !changes.is_empty() {
        sections.push(format!("## Status History\n\n{}", changes.join("\n")));
    }

    if let Some(prompts) = agent_prompts {
        sections.push(prompts.to_string());
    }

    sections.join("\n\n---\n\n")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::kernel::Method;
    use crate::kernel::api::board::IssueStatus;
    use crate::kernel::fake::FakeKernel;
    use serde_json::json;

    pub fn issue(id: &str, status: IssueStatus) -> Issue {
        serde_json::from_value(json!({
            "id": id,
            "project_id": "p1",
            "title": format!("Issue {id}"),
            "status": status,
            "priority": "high",
            "labels": ["ui"],
            "created_at": "2026-05-01T12:00:00Z",
            "updated_at": "2026-05-01T12:00:00Z",
            "created_by_id": "u1",
            "created_by_name": "Ana",
            "created_by_type": "human",
            "blocked_by": [],
            "blocking": [],
            "session_ids": [],
            "total_cost_usd": 0.0,
            "total_tokens": 0,
            "pr_numbers": []
        }))
        .unwrap()
    }

    #[test]
    fn body_has_only_the_checklist_for_a_bare_issue() {
        let body = comment_body(&issue("A-1", IssueStatus::Todo), &[], &[], None);
        assert_eq!(body, CHECK_FIRST);
    }

    #[test]
    fn body_sections_follow_the_spa_order() {
        let mut i = issue("A-1", IssueStatus::Todo);
        i.description = Some("Fix the thing".into());
        i.session_ids = vec!["s1".into()];
        i.total_cost_usd = 1.5;
        i.total_tokens = 12345;
        i.pr_numbers = vec![7];
        let comment: Comment = serde_json::from_value(json!({
            "id": "c1", "issue_id": "A-1", "author_id": "u", "author_name": "Ana",
            "author_type": "human", "body": "x".repeat(250),
            "created_at": "2026-05-03T12:00:00Z"
        }))
        .unwrap();
        let event: IssueEvent = serde_json::from_value(json!({
            "id": "e1", "issue_id": "A-1", "event_type": "status_changed",
            "actor_id": "u", "actor_name": "Ana", "actor_type": "human",
            "timestamp": "2026-05-04T12:00:00Z", "data": {}
        }))
        .unwrap();
        let body = comment_body(&i, &[comment], &[event], Some("## Agent: Eng\n\nGo"));
        let sections: Vec<&str> = body.split("\n\n---\n\n").collect();
        assert_eq!(sections.len(), 7);
        assert_eq!(sections[1], "## Description\n\nFix the thing");
        assert_eq!(
            sections[2],
            format!(
                "## Prior Comments\n\n- **Ana** (5/3/2026): {}",
                "x".repeat(200)
            )
        );
        assert_eq!(
            sections[3],
            "## Linked Sessions\n\n- `s1`\n\nTotal cost: $1.50 / 12,345 tokens"
        );
        assert_eq!(sections[4], "## Linked PRs\n\n- PR #7");
        assert_eq!(
            sections[5],
            "## Status History\n\n- Ana changed status (5/4/2026)"
        );
        assert_eq!(sections[6], "## Agent: Eng\n\nGo");
    }

    #[test]
    fn a_failed_recommend_still_posts_the_comment() {
        let fake = FakeKernel::new();
        fake.fail(
            Method::Post,
            board::TEAM_RECOMMEND,
            500,
            "no personas table",
        );
        fake.on_post(
            "/api/board/issues/A-1/comment",
            json!({
                "id": "c9", "issue_id": "A-1", "author_id": "gctrl-dispatch",
                "author_name": "gctrl-dispatch", "author_type": "agent",
                "body": "", "created_at": "2026-05-01T12:00:00Z"
            }),
        );
        let done = run(&fake, &issue("A-1", IssueStatus::Todo)).unwrap();
        assert_eq!(done.message(), "Dispatch context posted on A-1");
        let posted = fake.sent_to(Method::Post, "/api/board/issues/A-1/comment");
        assert_eq!(posted[0].body.as_ref().unwrap()["author_type"], "agent");
    }

    #[test]
    fn a_failed_comment_fails_the_dispatch() {
        let fake = FakeKernel::new();
        fake.on_post(
            board::TEAM_RECOMMEND,
            json!({ "personas": [], "rationale": "" }),
        );
        let err = run(&fake, &issue("A-1", IssueStatus::Todo));
        assert!(err.is_err());
        assert_eq!(
            failure_message("A-1"),
            "Dispatch note failed for A-1 — issue still moved"
        );
    }
}
