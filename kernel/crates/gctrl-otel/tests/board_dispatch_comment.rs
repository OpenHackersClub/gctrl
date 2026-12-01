//! `POST /api/board/issues/:id/comment` and the dispatch comment.
//!
//! The dispatch comment (author `gctrl-dispatch`) is the brief orch hands
//! the agent, so the route accepts it only on the dispatch path: once per
//! move to `in_progress`. The server sets its author fields, refuses the
//! reserved orch author, and accepts only `human` or `agent` as an author
//! type.

use std::sync::Arc;

use axum::body::Body;
use chrono::Utc;
use gctrl_core::{BoardComment, BoardIssue, BoardProject, IssueStatus};
use gctrl_otel::create_router_dual;
use gctrl_storage::{DuckDbStore, SqliteStore};
use http::Request;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

fn issue(id: &str) -> BoardIssue {
    let now = Utc::now();
    BoardIssue {
        id: id.into(),
        project_id: "BACK-project".into(),
        title: format!("Test {id}"),
        description: None,
        status: IssueStatus::Todo,
        priority: "none".into(),
        assignee_id: None,
        assignee_name: None,
        assignee_type: None,
        labels: vec![],
        parent_id: None,
        created_at: now,
        updated_at: now,
        created_by_id: "u".into(),
        created_by_name: "u".into(),
        created_by_type: "human".into(),
        blocked_by: vec![],
        blocking: vec![],
        session_ids: vec![],
        total_cost_usd: 0.0,
        total_tokens: 0,
        pr_numbers: vec![],
        content_hash: Some(id.into()),
        source_path: None,
        github_issue_number: None,
        github_url: None,
        start_date: None,
        due_date: None,
        acceptance_criteria: None,
    }
}

fn test_app() -> (axum::Router, Arc<SqliteStore>) {
    let duck = Arc::new(DuckDbStore::open(":memory:").expect("duckdb"));
    let sqlite = Arc::new(SqliteStore::open(":memory:").expect("sqlite"));
    sqlite
        .create_board_project(&BoardProject {
            id: "BACK-project".into(),
            name: "BACK".into(),
            key: "BACK".into(),
            counter: 1,
            github_repo: None,
        })
        .expect("create project");
    sqlite
        .insert_board_issue(&issue("BACK-7"))
        .expect("insert issue");
    (create_router_dual(duck, Arc::clone(&sqlite)), sqlite)
}

async fn post_json(app: &axum::Router, uri: &str, body: Value) -> (u16, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into()));
    (status, body)
}

async fn move_to(app: &axum::Router, status: &str) {
    let (code, body) = post_json(
        app,
        "/api/board/issues/BACK-7/move",
        json!({"status": status, "actor_id": "web-user", "actor_name": "Web UI"}),
    )
    .await;
    assert_eq!(code, 200, "{body}");
}

fn dispatch(author_type: &str) -> Value {
    json!({
        "author_id": BoardComment::DISPATCH_AUTHOR_ID,
        "author_name": "Someone Else",
        "author_type": author_type,
        "body": "## Agent: Engineer\n\nBuild it",
    })
}

const COMMENT: &str = "/api/board/issues/BACK-7/comment";

#[tokio::test]
async fn a_dispatch_comment_follows_each_move_to_in_progress_once() {
    let (app, sqlite) = test_app();

    // Not in progress yet: no dispatch path.
    let (code, _) = post_json(&app, COMMENT, dispatch("agent")).await;
    assert_eq!(code, 409);

    move_to(&app, "in_progress").await;
    // The server, not the client, sets the dispatch author's fields.
    let (code, body) = post_json(&app, COMMENT, dispatch("human")).await;
    assert_eq!(code, 201, "{body}");
    assert_eq!(body["author_type"], "agent");
    assert_eq!(body["author_name"], BoardComment::DISPATCH_AUTHOR_ID);

    // A second brief for the same move is refused.
    let (code, _) = post_json(&app, COMMENT, dispatch("agent")).await;
    assert_eq!(code, 409);

    // Moving back and dispatching again opens one more slot.
    move_to(&app, "todo").await;
    move_to(&app, "in_progress").await;
    let (code, _) = post_json(&app, COMMENT, dispatch("agent")).await;
    assert_eq!(code, 201);

    let dispatches = sqlite
        .list_board_comments("BACK-7")
        .unwrap()
        .into_iter()
        .filter(BoardComment::is_dispatch)
        .count();
    assert_eq!(dispatches, 2);
}

#[tokio::test]
async fn other_comments_keep_their_author_and_never_count_as_dispatch() {
    let (app, sqlite) = test_app();
    move_to(&app, "in_progress").await;

    let (code, body) = post_json(
        &app,
        COMMENT,
        json!({"author_id": "opencode", "author_name": "opencode", "author_type": "agent",
               "body": "## Agent: opencode\n\nReview findings"}),
    )
    .await;
    assert_eq!(code, 201, "{body}");
    assert_eq!(body["author_type"], "agent");
    assert!(!sqlite.list_board_comments("BACK-7").unwrap()[0].is_dispatch());

    // The orch author is written in-process only.
    let (code, _) = post_json(
        &app,
        COMMENT,
        json!({"author_id": BoardComment::ORCH_AUTHOR_ID, "author_name": "orch",
               "author_type": "agent", "body": "## Agent run completed"}),
    )
    .await;
    assert_eq!(code, 403);

    // Only the two known author types are accepted.
    let (code, _) = post_json(
        &app,
        COMMENT,
        json!({"author_id": "x", "author_name": "x", "author_type": "system", "body": "hi"}),
    )
    .await;
    assert_eq!(code, 400);

    // The default author type is human.
    let (code, body) = post_json(
        &app,
        COMMENT,
        json!({"author_id": "web-user", "author_name": "Web UI", "body": "note"}),
    )
    .await;
    assert_eq!(code, 201);
    assert_eq!(body["author_type"], "human");
}
