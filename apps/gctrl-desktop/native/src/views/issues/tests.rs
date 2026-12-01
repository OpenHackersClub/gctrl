//! View tests for the issue board against a `FakeKernel`.

use super::*;
use crate::kernel::Method;
use crate::kernel::fake::FakeKernel;
use crate::testing;
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Entity, TestAppContext, WindowHandle};
use serde_json::{Value, json};
use std::sync::Arc;

pub const PROJECTS: &str = "/api/board/projects";
pub const ISSUES: &str = "/api/board/issues?project_id=p1";

pub fn project() -> Value {
    json!({ "id": "p1", "name": "Alpha", "key": "ALP", "counter": 3 })
}

pub fn issue(id: &str, status: &str) -> Value {
    json!({
        "id": id,
        "project_id": "p1",
        "title": format!("Issue {id}"),
        "status": status,
        "priority": "medium",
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
    })
}

fn moved(id: &str, status: &str) -> Value {
    json!({ "issue": issue(id, status), "task_id": null, "dispatched": false })
}

/// A kernel with project ALP and `issues`.
pub fn kernel(issues: Vec<Value>) -> Arc<FakeKernel> {
    let fake = Arc::new(FakeKernel::new());
    fake.on_get(PROJECTS, json!([project()]));
    fake.on_get(ISSUES, Value::Array(issues));
    fake
}

fn open(
    cx: &mut TestAppContext,
    fake: Arc<FakeKernel>,
    key: Option<&str>,
) -> (WindowHandle<Root>, Entity<IssueBoard>) {
    testing::init(cx, fake);
    let key = key.map(str::to_string);
    let opened = testing::open_view(cx, move |window, cx| {
        IssueBoard::new(key, Nav::detached(), window, cx)
    });
    cx.run_until_parked();
    opened
}

fn frame(cx: &mut TestAppContext, window: WindowHandle<Root>) {
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn has(cx: &mut TestAppContext, window: WindowHandle<Root>, id: &str) -> bool {
    let id = SharedString::from(id.to_string());
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

fn status_of(cx: &mut TestAppContext, board: &Entity<IssueBoard>, id: &str) -> IssueStatus {
    cx.update(|cx| board.read(cx).board.issue(id).unwrap().status)
}

/// Requests other than the acceptance badges' reads, in order.
fn calls(fake: &FakeKernel) -> Vec<(Method, String)> {
    fake.sent()
        .into_iter()
        .filter(|r| !r.path.ends_with("/acceptance"))
        .map(|r| (r.method, r.path))
        .collect()
}

use gpui_kit::SharedString;

#[gpui_kit::test]
fn shows_kernel_starting_until_projects_load(cx: &mut TestAppContext) {
    testing::init(cx, kernel(vec![]));
    let (window, board) = testing::open_view(cx, |window, cx| {
        IssueBoard::new(None, Nav::detached(), window, cx)
    });
    assert!(has(cx, window, "board-starting"));
    cx.run_until_parked();
    assert!(!has(cx, window, "board-starting"));
    cx.update(|cx| {
        assert_eq!(
            board.read(cx).board.projects.as_ref().map(Vec::len),
            Some(1)
        )
    });
}

#[gpui_kit::test]
fn shows_no_project_without_a_route_key(cx: &mut TestAppContext) {
    let fake = kernel(vec![issue("ALP-1", "todo")]);
    let (window, board) = open(cx, fake.clone(), None);
    assert!(has(cx, window, "board-no-project"));
    cx.update(|cx| assert!(board.read(cx).board.project.is_none()));
    assert!(fake.sent_to(Method::Get, ISSUES).is_empty());
}

#[gpui_kit::test]
fn an_unknown_route_key_selects_nothing(cx: &mut TestAppContext) {
    let (window, _) = open(cx, kernel(vec![]), Some("NOPE"));
    assert!(has(cx, window, "board-no-project"));
}

#[gpui_kit::test]
fn a_projects_error_shows_retry_and_retry_reloads(cx: &mut TestAppContext) {
    let fake = Arc::new(FakeKernel::new());
    fake.fail(Method::Get, PROJECTS, 500, "500: database locked");
    let (window, board) = open(cx, fake.clone(), Some("ALP"));
    assert!(has(cx, window, "board-error"));
    cx.update(|cx| {
        let e = board.read(cx).board.projects_error.clone().unwrap();
        assert_eq!(e.message(), "database locked");
    });

    fake.on_get(PROJECTS, json!([project()]));
    fake.on_get(ISSUES, json!([issue("ALP-1", "todo")]));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("retry", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(has(cx, window, "card-ALP-1"));
}

#[gpui_kit::test]
fn an_issues_error_with_no_data_shows_retry(cx: &mut TestAppContext) {
    let fake = Arc::new(FakeKernel::new());
    fake.on_get(PROJECTS, json!([project()]));
    fake.fail(Method::Get, ISSUES, 503, "kernel busy");
    let (window, _) = open(cx, fake, Some("ALP"));
    assert!(has(cx, window, "load-error"));
}

#[gpui_kit::test]
fn loads_cards_into_their_columns(cx: &mut TestAppContext) {
    let fake = kernel(vec![
        issue("ALP-1", "backlog"),
        issue("ALP-2", "in_review"),
        issue("ALP-3", "cancelled"),
    ]);
    fake.on_get(
        "/api/board/issues/ALP-2/acceptance",
        json!({ "total": 2, "passed": 2, "failed": 0, "pending": 0, "running": 0, "checks": [] }),
    );
    let (window, board) = open(cx, fake.clone(), Some("ALP"));
    for column in ["backlog", "todo", "in_progress", "in_review", "done"] {
        assert!(has(cx, window, column), "column {column}");
    }
    assert!(has(cx, window, "card-ALP-1"));
    assert!(has(cx, window, "card-ALP-2"));
    assert!(
        !has(cx, window, "card-ALP-3"),
        "cancelled issues have no column"
    );
    cx.update(|cx| {
        let b = board.read(cx);
        assert_eq!(b.column(IssueStatus::Backlog).len(), 1);
        assert_eq!(b.column(IssueStatus::InReview)[0].id, "ALP-2");
        assert_eq!(b.acceptance["ALP-2"].passed, 2);
    });
    assert_eq!(
        fake.sent_to(Method::Get, "/api/board/issues/ALP-1/acceptance")
            .len(),
        1
    );
}

#[gpui_kit::test]
fn dragging_a_card_moves_it(cx: &mut TestAppContext) {
    let fake = kernel(vec![issue("ALP-1", "backlog")]);
    fake.on_post("/api/board/issues/ALP-1/move", moved("ALP-1", "todo"));
    let (window, board) = open(cx, fake.clone(), Some("ALP"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.drag_to("card-ALP-1", "todo", cx);
    })
    .unwrap();
    assert_eq!(status_of(cx, &board, "ALP-1"), IssueStatus::Todo);
    cx.run_until_parked();
    let sent = fake.sent_to(Method::Post, "/api/board/issues/ALP-1/move");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].body.as_ref().unwrap()["status"], "todo");
    assert_eq!(status_of(cx, &board, "ALP-1"), IssueStatus::Todo);
    assert!(fake.sent_to(Method::Post, board::TEAM_RECOMMEND).is_empty());
}

#[gpui_kit::test]
fn a_failed_move_returns_the_card_to_its_column(cx: &mut TestAppContext) {
    let fake = kernel(vec![issue("ALP-1", "backlog")]);
    fake.fail(
        Method::Post,
        "/api/board/issues/ALP-1/move",
        422,
        "invalid transition: backlog -> done",
    );
    let (window, board) = open(cx, fake.clone(), Some("ALP"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.drag_to("card-ALP-1", "done", cx);
    })
    .unwrap();
    assert_eq!(status_of(cx, &board, "ALP-1"), IssueStatus::Done);
    cx.run_until_parked();
    assert_eq!(status_of(cx, &board, "ALP-1"), IssueStatus::Backlog);
    frame(cx, window);
    cx.update(|cx| {
        assert_eq!(board.read(cx).column(IssueStatus::Backlog).len(), 1);
        assert!(board.read(cx).column(IssueStatus::Done).is_empty());
    });
}

#[gpui_kit::test]
fn dropping_on_the_same_column_sends_nothing(cx: &mut TestAppContext) {
    let fake = kernel(vec![issue("ALP-1", "todo")]);
    let (window, _) = open(cx, fake.clone(), Some("ALP"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.drag_to("card-ALP-1", "todo", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        fake.sent_to(Method::Post, "/api/board/issues/ALP-1/move")
            .is_empty()
    );
}

#[gpui_kit::test]
fn a_move_into_in_progress_runs_the_dispatch_sequence(cx: &mut TestAppContext) {
    let fake = kernel(vec![issue("ALP-1", "todo")]);
    fake.on_post(
        "/api/board/issues/ALP-1/move",
        moved("ALP-1", "in_progress"),
    );
    fake.on_get("/api/board/issues/ALP-1/comments", json!([]));
    fake.on_get("/api/board/issues/ALP-1/events", json!([]));
    fake.on_post(
        board::TEAM_RECOMMEND,
        json!({
            "personas": [
                { "id": "engineer", "name": "Engineer", "focus": "code" },
                { "id": "designer", "name": "Designer", "focus": "ui" }
            ],
            "rationale": "Matched by labels"
        }),
    );
    fake.on_post(
        board::TEAM_RENDER,
        json!({ "agents": [
            { "persona_id": "engineer", "name": "Engineer", "prompt": "Build it" },
            { "persona_id": "designer", "name": "Designer", "prompt": "Shape it" }
        ] }),
    );
    fake.on_post(
        "/api/board/issues/ALP-1/assign",
        issue("ALP-1", "in_progress"),
    );
    fake.on_post(
        "/api/board/issues/ALP-1/comment",
        json!({
            "id": "c1", "issue_id": "ALP-1", "author_id": "gctrl-dispatch",
            "author_name": "gctrl-dispatch", "author_type": "agent", "body": "",
            "created_at": "2026-05-01T12:00:00Z"
        }),
    );
    let (window, board) = open(cx, fake.clone(), Some("ALP"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        board.update(cx, |b, cx| {
            b.move_issue("ALP-1", IssueStatus::InProgress, window, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();

    let mutations: Vec<String> = calls(&fake)
        .into_iter()
        .skip_while(|(m, _)| *m == Method::Get)
        .map(|(m, p)| format!("{m:?} {p}"))
        .collect();
    assert_eq!(
        mutations,
        [
            "Post /api/board/issues/ALP-1/move",
            "Get /api/board/issues/ALP-1/comments",
            "Get /api/board/issues/ALP-1/events",
            "Post /api/team/recommend",
            "Post /api/team/render",
            "Post /api/board/issues/ALP-1/assign",
            "Post /api/board/issues/ALP-1/comment",
            "Get /api/board/issues?project_id=p1",
        ]
    );
    let sent = fake.sent();
    let find = |path: &str| {
        sent.iter()
            .find(|r| r.method == Method::Post && r.path == path)
            .and_then(|r| r.body.clone())
            .unwrap()
    };
    assert_eq!(find(board::TEAM_RECOMMEND), json!({ "labels": ["ui"] }));
    assert_eq!(
        find(board::TEAM_RENDER),
        json!({ "persona_ids": ["engineer", "designer"], "context": { "issue_key": "ALP-1" } })
    );
    assert_eq!(
        find("/api/board/issues/ALP-1/assign"),
        json!({ "assignee_id": "engineer", "assignee_name": "Engineer", "assignee_type": "agent" })
    );
    let comment = find("/api/board/issues/ALP-1/comment");
    assert_eq!(comment["author_id"], "gctrl-dispatch");
    let body = comment["body"].as_str().unwrap();
    assert!(body.starts_with("## IMPORTANT: Check current implementation first"));
    assert!(
        body.ends_with("## Agent: Engineer\n\nBuild it\n\n---\n\n## Agent: Designer\n\nShape it")
    );
}

#[gpui_kit::test]
fn a_move_out_of_in_progress_does_not_dispatch(cx: &mut TestAppContext) {
    let fake = kernel(vec![issue("ALP-1", "in_progress")]);
    fake.on_post("/api/board/issues/ALP-1/move", moved("ALP-1", "in_review"));
    let (window, board) = open(cx, fake.clone(), Some("ALP"));
    cx.update_window(window.into(), |_, window, cx| {
        board.update(cx, |b, cx| {
            b.move_issue("ALP-1", IssueStatus::InReview, window, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert!(fake.sent_to(Method::Post, board::TEAM_RECOMMEND).is_empty());
    assert!(
        fake.sent_to(Method::Post, "/api/board/issues/ALP-1/comment")
            .is_empty()
    );
}

#[gpui_kit::test]
fn creating_an_issue_posts_the_draft_and_adds_the_card(cx: &mut TestAppContext) {
    let fake = kernel(vec![]);
    let mut created = issue("ALP-4", "backlog");
    created["title"] = json!("Fix login");
    fake.on_post("/api/board/issues", created);
    let (window, board) = open(cx, fake.clone(), Some("ALP"));

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("new-issue", cx);
    })
    .unwrap();
    let form = cx.update(|cx| {
        board
            .read(cx)
            .board
            .create_form
            .clone()
            .expect("dialog open")
    });
    cx.update_window(window.into(), |_, window, cx| {
        form.update(cx, |f, cx| {
            f.title
                .update(cx, |s, cx| s.set_value("  Fix login ", window, cx));
            f.labels
                .update(cx, |s, cx| s.set_value("bug, auth", window, cx));
            f.priority = style::Priority::High;
            cx.notify();
        });
        window.render_frame(cx);
        window.click("create-submit", cx);
    })
    .unwrap();
    cx.run_until_parked();

    let posted = fake.sent_to(Method::Post, "/api/board/issues");
    assert_eq!(posted.len(), 1);
    assert_eq!(
        posted[0].body,
        Some(json!({
            "project_id": "p1",
            "title": "Fix login",
            "priority": "high",
            "labels": ["bug", "auth"],
            "created_by_id": "web-user",
            "created_by_name": "Web UI",
            "created_by_type": "human"
        }))
    );
    cx.update(|cx| {
        let b = board.read(cx);
        assert!(b.board.create_form.is_none(), "dialog closes");
        assert_eq!(b.column(IssueStatus::Backlog)[0].title, "Fix login");
    });
    assert!(has(cx, window, "card-ALP-4"));
}

#[gpui_kit::test]
fn a_failed_create_keeps_the_dialog_open(cx: &mut TestAppContext) {
    let fake = kernel(vec![]);
    fake.fail(Method::Post, "/api/board/issues", 400, "project not found");
    let (window, board) = open(cx, fake.clone(), Some("ALP"));
    cx.update_window(window.into(), |_, window, cx| {
        board.update(cx, |b, cx| page::open_create_dialog(b, window, cx));
    })
    .unwrap();
    let form = cx.update(|cx| board.read(cx).board.create_form.clone().unwrap());
    cx.update_window(window.into(), |_, window, cx| {
        form.update(cx, |f, cx| {
            f.title
                .update(cx, |s, cx| s.set_value("Fix login", window, cx));
            f.submit(window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(board.read(cx).board.create_form.is_some());
        assert!(!form.read(cx).submitting);
    });
}

#[gpui_kit::test]
fn cancel_closes_the_create_dialog(cx: &mut TestAppContext) {
    let fake = kernel(vec![]);
    let (window, board) = open(cx, fake.clone(), Some("ALP"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("new-issue", cx);
        window.render_frame(cx);
        window.click("create-cancel", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert!(board.read(cx).board.create_form.is_none()));
    assert!(fake.sent_to(Method::Post, "/api/board/issues").is_empty());
}

#[gpui_kit::test]
fn clicking_a_card_opens_the_detail_and_comments_post(cx: &mut TestAppContext) {
    let fake = kernel(vec![issue("ALP-1", "todo")]);
    let comment = json!({
        "id": "c1", "issue_id": "ALP-1", "author_id": "web-user", "author_name": "Web UI",
        "author_type": "human", "body": "**Looks** good", "created_at": "2026-05-02T12:00:00Z"
    });
    fake.on_get("/api/board/issues/ALP-1/comments", json!([comment]));
    fake.on_get("/api/board/issues/ALP-1/events", json!([]));
    fake.on_post("/api/board/issues/ALP-1/comment", comment.clone());
    let (window, board) = open(cx, fake.clone(), Some("ALP"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("card-ALP-1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let detail = cx.update(|cx| board.read(cx).board.detail.clone().expect("sheet open"));
    cx.update(|cx| assert_eq!(detail.read(cx).comments.len(), 1));

    cx.update_window(window.into(), |_, window, cx| {
        detail.update(cx, |d, cx| {
            d.set_tab(detail::DetailTab::Comments, cx);
            d.draft
                .update(cx, |s, cx| s.set_value("Ship it", window, cx));
        });
        window.render_frame(cx);
        window.click("add-comment", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let posted = fake.sent_to(Method::Post, "/api/board/issues/ALP-1/comment");
    assert_eq!(
        posted[0].body,
        Some(json!({
            "author_id": "web-user", "author_name": "Web UI",
            "author_type": "human", "body": "Ship it"
        }))
    );
    assert_eq!(
        fake.sent_to(Method::Get, "/api/board/issues/ALP-1/comments")
            .len(),
        2
    );
    assert_eq!(
        fake.sent_to(Method::Get, ISSUES).len(),
        2,
        "the board refreshes"
    );
    frame(cx, window);
}

#[gpui_kit::test]
fn selecting_a_project_loads_its_issues(cx: &mut TestAppContext) {
    let fake = kernel(vec![issue("ALP-1", "todo")]);
    let (window, board) = open(cx, fake.clone(), None);
    let alpha: board::Project = serde_json::from_value(project()).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        board.update(cx, |b, cx| page::select_project(b, alpha, window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Get, ISSUES).len(), 1);
    assert!(has(cx, window, "card-ALP-1"));
    cx.update(|cx| assert_eq!(board.read(cx).board.route_key.as_deref(), Some("ALP")));
}

#[gpui_kit::test]
fn creating_a_project_selects_it(cx: &mut TestAppContext) {
    let fake = Arc::new(FakeKernel::new());
    fake.on_get(PROJECTS, json!([]));
    fake.on_post(PROJECTS, project());
    fake.on_get(ISSUES, json!([]));
    let (window, board) = open(cx, fake.clone(), None);
    cx.update_window(window.into(), |_, window, cx| {
        board.update(cx, |b, cx| {
            b.board.selector_open = true;
            cx.notify();
        });
        window.render_frame(cx);
        window.click("new-project", cx);
        let inputs = board.read(cx).board.new_project.as_ref().unwrap();
        let (name, key) = (inputs.name.clone(), inputs.key.clone());
        name.update(cx, |s, cx| s.set_value("Alpha", window, cx));
        key.update(cx, |s, cx| s.set_value("alp", window, cx));
        window.render_frame(cx);
        window.click("create-project", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        fake.sent_to(Method::Post, PROJECTS)[0].body,
        Some(json!({ "name": "Alpha", "key": "ALP" }))
    );
    cx.update(|cx| {
        let b = &board.read(cx).board;
        assert_eq!(b.project.as_ref().map(|p| p.key.as_str()), Some("ALP"));
        assert!(!b.selector_open);
    });
}
