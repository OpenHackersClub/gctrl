//! `/api/agents/*` routes. Contract: spec § HTTP API.

use crate::gather::{gather, GatherRequest};
use crate::index::{launch_request, AgentIndex, ListOptions};
use crate::model::{AgentRun, Harness, LiveStatus, MapHandoff, OpenResponse};
use crate::start::{self, PromptError};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use gctrl_mac_comm::{
    launch::{shell_command, LaunchRequest},
    CommError,
};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;

/// List calls reuse an index refreshed within this window.
const LIST_MAX_AGE: Duration = Duration::from_secs(2);

#[derive(Debug, Default, Deserialize)]
struct ListParams {
    #[serde(default)]
    include_headless: bool,
    #[serde(default)]
    include_stale: bool,
}

#[derive(Debug, Default, Deserialize)]
struct OpenParams {
    #[serde(default)]
    dry_run: bool,
}

fn comm_status(e: &CommError) -> StatusCode {
    match e {
        CommError::NotSupported => StatusCode::NOT_IMPLEMENTED,
        CommError::Validation { .. } | CommError::UnknownTarget(_) => StatusCode::BAD_REQUEST,
        CommError::SessionNotFound { .. } => StatusCode::NOT_FOUND,
        CommError::TargetNotRunning { .. } => StatusCode::SERVICE_UNAVAILABLE,
        CommError::AutomationDenied { .. } => StatusCode::FORBIDDEN,
        CommError::OsascriptTimeout { .. } => StatusCode::GATEWAY_TIMEOUT,
        CommError::OsascriptFailed { .. } => StatusCode::BAD_GATEWAY,
        CommError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
        CommError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn comm_error(e: CommError) -> Response {
    (comm_status(&e), e.to_string()).into_response()
}

fn ok(action: &str, detail: Option<String>, command: Option<String>) -> Response {
    Json(OpenResponse {
        action: action.to_string(),
        detail,
        command,
    })
    .into_response()
}

async fn runs(index: &Arc<AgentIndex>, max_age: Duration) -> Result<Vec<AgentRun>, Response> {
    let idx = Arc::clone(index);
    tokio::task::spawn_blocking(move || idx.refresh_if_older(max_age, Utc::now()))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response())
}

async fn list(State(index): State<Arc<AgentIndex>>, Query(p): Query<ListParams>) -> Response {
    match runs(&index, LIST_MAX_AGE).await {
        Ok(r) => {
            let mut resp = AgentIndex::list(
                &r,
                ListOptions {
                    include_headless: p.include_headless,
                    include_stale: p.include_stale,
                },
                Utc::now(),
            );
            resp.gather_queue = index.gather_queue();
            Json(resp).into_response()
        }
        Err(resp) => resp,
    }
}

async fn get_one(State(index): State<Arc<AgentIndex>>, Path(id): Path<String>) -> Response {
    match runs(&index, LIST_MAX_AGE).await {
        Ok(r) => match r.into_iter().find(|x| x.id == id) {
            Some(run) => Json(run).into_response(),
            None => (StatusCode::NOT_FOUND, "unknown run").into_response(),
        },
        Err(resp) => resp,
    }
}

async fn open(
    State(index): State<Arc<AgentIndex>>,
    Path(id): Path<String>,
    Query(p): Query<OpenParams>,
) -> Response {
    // Liveness must be current: a stale "not live" would launch a duplicate.
    let all = match runs(&index, Duration::ZERO).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let Some(run) = all.into_iter().find(|x| x.id == id) else {
        return (StatusCode::NOT_FOUND, "unknown run").into_response();
    };

    if let Some(live) = &run.live {
        let Some(tty) = live.tty.clone() else {
            return ok("none", Some("no_tty".into()), None);
        };
        if p.dry_run {
            return ok("would_focus", Some(tty), None);
        }
        return match gctrl_mac_comm::focus_tty(&tty).await {
            Ok(r) if r.focused => ok("focused", r.reason, None),
            Ok(r) => ok("none", r.reason, None),
            Err(e) => comm_error(e),
        };
    }

    if !run.cwd_exists {
        return (StatusCode::CONFLICT, "cwd_missing").into_response();
    }
    let req = launch_request(run.harness, &run.native_id, &run.cwd);
    let command = match shell_command(&req) {
        Ok(c) => c,
        Err(e) => return comm_error(e),
    };
    if p.dry_run {
        return ok("would_launch", None, Some(command));
    }
    let Some(claim) = index.claim_run(&run.id) else {
        return ok("none", Some("launch_in_progress".into()), Some(command));
    };
    // A disconnected HTTP caller must not release an in-flight terminal launch.
    match tokio::spawn(async move {
        claim.launched();
        let result = gctrl_mac_comm::launch(&req).await;
        if result.is_ok() {
            claim.launched();
        }
        result
    })
    .await
    {
        Ok(Ok(r)) => ok("launched", Some("iTerm2".into()), Some(r.command)),
        Ok(Err(e)) => comm_error(e),
        Err(e) => comm_error(CommError::Io(std::io::Error::other(e))),
    }
}

/// Projects a new run can start in, and the harnesses that can start one.
async fn start_options(State(index): State<Arc<AgentIndex>>) -> Response {
    match runs(&index, LIST_MAX_AGE).await {
        Ok(r) => Json(start::options(&r)).into_response(),
        Err(resp) => resp,
    }
}

#[derive(Deserialize)]
struct StartBody {
    /// A key from `GET /api/agents/projects`.
    project: String,
    harness: Harness,
    /// The first prompt; empty starts the harness with none.
    #[serde(default)]
    prompt: String,
}

/// Start `harness` in a new iTerm2 window on the active Space, in the
/// project's checkout, with the prompt as its first message.
async fn start_run(
    State(index): State<Arc<AgentIndex>>,
    Query(p): Query<OpenParams>,
    Json(body): Json<StartBody>,
) -> Response {
    let Some(argv) = body.harness.start_argv() else {
        return (
            StatusCode::BAD_REQUEST,
            "harness does not start with a prompt",
        )
            .into_response();
    };
    let prompt = match start::check_prompt(&body.prompt) {
        Ok(t) => t.to_string(),
        Err(PromptError::TooLong) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "prompt is over 64 KiB").into_response()
        }
        Err(PromptError::Nul) => {
            return (StatusCode::BAD_REQUEST, "prompt contains NUL").into_response()
        }
    };
    let all = match runs(&index, LIST_MAX_AGE).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let Some(project) = start::options(&all)
        .projects
        .into_iter()
        .find(|x| x.key == body.project)
    else {
        return (StatusCode::NOT_FOUND, "unknown project").into_response();
    };
    let request = |prompt_file: Option<String>| LaunchRequest {
        cwd: project.dir.clone(),
        argv: argv.clone(),
        prompt_file,
    };

    if p.dry_run {
        let file = (!prompt.is_empty()).then(|| {
            index
                .prompts_dir()
                .join("prompt-dry-run.txt")
                .to_string_lossy()
                .into_owned()
        });
        return match shell_command(&request(file)) {
            Ok(c) => ok("would_launch", Some(project.dir), Some(c)),
            Err(e) => comm_error(e),
        };
    }

    let file = if prompt.is_empty() {
        None
    } else {
        let dir = index.prompts_dir().to_path_buf();
        match tokio::task::spawn_blocking(move || start::write_prompt(&dir, &prompt)).await {
            Ok(Ok(path)) => Some(path),
            Ok(Err(e)) => return comm_error(CommError::Io(e)),
            Err(e) => return comm_error(CommError::Io(std::io::Error::other(e))),
        }
    };
    let req = request(file.as_ref().map(|f| f.to_string_lossy().into_owned()));
    // A disconnected HTTP caller must not cancel an in-flight terminal launch.
    let result = tokio::spawn(async move { gctrl_mac_comm::open_window(&[req]).await }).await;
    let error = match result {
        Ok(Ok(w)) => {
            return ok(
                "launched",
                Some("iTerm2".into()),
                w.commands.into_iter().next(),
            )
        }
        Ok(Err(e)) => e,
        Err(e) => CommError::Io(std::io::Error::other(e)),
    };
    if let Some(f) = &file {
        let _ = std::fs::remove_file(f);
    }
    comm_error(error)
}

#[derive(Deserialize)]
struct ApproveBody {
    /// The `\N` of the hand-off row being approved.
    n: u32,
    /// The complete row the operator saw, compared after refresh.
    expected: MapHandoff,
}

/// The tty and line that approve hand-off `n` of `run`, or why the run
/// cannot take it. Only an idle run takes a typed answer: mid-turn, a
/// permission or approval prompt can be open, and a typed `1` answers it.
fn approve_target(
    run: &AgentRun,
    n: u32,
    expected: &MapHandoff,
) -> Result<(String, String), (StatusCode, String)> {
    let conflict = |m: String| Err((StatusCode::CONFLICT, m));
    let row = run
        .map
        .as_ref()
        .and_then(|m| m.handoffs.iter().find(|h| h.n == Some(n)));
    let Some(row) = row else {
        return conflict(format!("hand-off \\{n} is no longer open"));
    };
    if row != expected {
        return conflict(format!("hand-off \\{n} changed; refresh before approving"));
    }
    let Some(live) = &run.live else {
        return conflict("the session is not running".into());
    };
    let Some(tty) = live.tty.clone() else {
        return conflict("the session has no terminal".into());
    };
    if live.status != LiveStatus::Idle {
        return conflict("the agent is mid-turn; approve once the turn ends".into());
    }
    Ok((tty, format!("\\{n} approve")))
}

/// Type `\N approve` into the run's iTerm2 session.
async fn approve(
    State(index): State<Arc<AgentIndex>>,
    Path(id): Path<String>,
    Query(p): Query<OpenParams>,
    Json(body): Json<ApproveBody>,
) -> Response {
    // Busy or idle must be current: see approve_target.
    let all = match runs(&index, Duration::ZERO).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let Some(run) = all.into_iter().find(|x| x.id == id) else {
        return (StatusCode::NOT_FOUND, "unknown run").into_response();
    };
    let (tty, line) = match approve_target(&run, body.n, &body.expected) {
        Ok(t) => t,
        Err(e) => return e.into_response(),
    };
    if p.dry_run {
        return ok("would_type", Some(tty), Some(line));
    }
    match gctrl_mac_comm::type_into_tty(&tty, &line).await {
        Ok(true) => ok("typed", Some("iTerm2".into()), Some(line)),
        Ok(false) => ok("none", Some("terminal_not_found".into()), Some(line)),
        Err(e) => comm_error(e),
    }
}

/// Mount `/api/agents/*` with its own index state.
async fn gather_runs(
    State(index): State<Arc<AgentIndex>>,
    Json(req): Json<GatherRequest>,
) -> Response {
    if req.ids.is_empty() {
        return (StatusCode::BAD_REQUEST, "ids is empty").into_response();
    }
    match gather(index, req).await {
        Ok(r) => Json(r).into_response(),
        Err(e) => comm_error(e),
    }
}

async fn update_map(
    State(index): State<Arc<AgentIndex>>,
    Path(id): Path<String>,
    Json(upd): Json<crate::kernel_maps::MapUpdate>,
) -> Response {
    let idx = Arc::clone(&index);
    match tokio::task::spawn_blocking(move || idx.update_map(&id, upd)).await {
        Ok(Ok(map)) => Json(map).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// A map update from a command running inside an agent session, which
/// names its own process instead of a run id.
#[derive(Deserialize)]
struct ProcessMap {
    pid: u32,
    #[serde(flatten)]
    update: crate::kernel_maps::MapUpdate,
}

async fn update_map_by_process(
    State(index): State<Arc<AgentIndex>>,
    Json(body): Json<ProcessMap>,
) -> Response {
    let idx = Arc::clone(&index);
    let res =
        tokio::task::spawn_blocking(move || match idx.run_for_process(body.pid, Utc::now()) {
            None => Err((
                StatusCode::NOT_FOUND,
                format!("no live agent run owns process {}", body.pid),
            )),
            Some(id) => idx
                .update_map(&id, body.update)
                .map(|map| serde_json::json!({ "id": id, "map": map }))
                .map_err(|e| (StatusCode::BAD_REQUEST, e)),
        })
        .await;
    match res {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => e.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn cancel_gather(State(index): State<Arc<AgentIndex>>, Path(id): Path<String>) -> StatusCode {
    index.dequeue_gather(&id);
    StatusCode::NO_CONTENT
}

pub fn router<S: Clone + Send + Sync + 'static>(index: Arc<AgentIndex>) -> Router<S> {
    Router::new()
        .route("/api/agents", get(list).post(start_run))
        .route("/api/agents/projects", get(start_options))
        .route("/api/agents/{id}", get(get_one))
        .route("/api/agents/gather", post(gather_runs))
        .route("/api/agents/map", post(update_map_by_process))
        .route("/api/agents/{id}/open", post(open))
        .route("/api/agents/{id}/approve", post(approve))
        .route("/api/agents/{id}/map", post(update_map))
        .route(
            "/api/agents/{id}/gather",
            axum::routing::delete(cancel_gather),
        )
        .with_state(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Paths;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    const SID: &str = "26e3373e-8358-416b-83f3-355a59325193";

    fn fake_home(tmp: &std::path::Path, cwd: &str) {
        let proj = tmp.join(".claude/projects/-w");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(
            proj.join(format!("{SID}.jsonl")),
            format!(
                "{}\n",
                format_args!(
                    r#"{{"type":"user","cwd":"{cwd}","timestamp":"{}","message":{{"content":"hi"}}}}"#,
                    Utc::now().to_rfc3339()
                )
            ),
        )
        .unwrap();
    }

    async fn call(app: Router, method: &str, uri: &str) -> (StatusCode, serde_json::Value) {
        let resp = app
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| serde_json::Value::String(String::from_utf8_lossy(&bytes).into()));
        (status, json)
    }

    fn app(home: &std::path::Path) -> Router {
        router::<()>(Arc::new(AgentIndex::new(Paths::from_home(home))))
    }

    #[tokio::test]
    async fn reported_map_shows_on_the_run_and_only_in_detail() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        fake_home(tmp.path(), cwd.to_str().unwrap());
        let index = Arc::new(AgentIndex::new(Paths::from_home(tmp.path())));
        let post = |body: serde_json::Value| {
            router::<()>(Arc::clone(&index)).oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/agents/claude:{SID}/map"))
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
        };
        let bad = post(serde_json::json!({"status": "sleeping"}))
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        let ok = post(
            serde_json::json!({"goal": "Ship the API", "status": "blocked",
            "steps": [{"text": "tests", "status": "in_progress"}]}),
        )
        .await
        .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);

        let (_, list) = call(router::<()>(Arc::clone(&index)), "GET", "/api/agents").await;
        let run = &list["runs"][0];
        assert_eq!(run["goal"], "Ship the API");
        assert_eq!(run["progress"]["status"], "blocked");
        assert!(run.get("map").is_none());

        let (_, one) = call(
            router::<()>(Arc::clone(&index)),
            "GET",
            &format!("/api/agents/claude:{SID}"),
        )
        .await;
        assert_eq!(one["map"]["source"], "kernel");
        assert_eq!(one["map"]["steps"][0]["text"], "tests");
    }

    #[tokio::test]
    async fn a_command_reports_through_its_process() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        fake_home(tmp.path(), cwd.to_str().unwrap());
        // The test process stands in for the live Claude session.
        let me = std::process::id();
        let start = crate::procs::snapshot()
            .get(&me)
            .map(|p| p.lstart.clone())
            .unwrap_or_default();
        let sessions = tmp.path().join(".claude/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            sessions.join(format!("{me}.json")),
            serde_json::json!({"pid": me, "sessionId": SID, "cwd": cwd, "status": "idle", "procStart": start})
                .to_string(),
        )
        .unwrap();
        let index = Arc::new(AgentIndex::new(Paths::from_home(tmp.path())));
        let post = |pid: u32| {
            router::<()>(Arc::clone(&index)).oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/agents/map")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({"pid": pid, "summary": "tests pass"}).to_string(),
                    ))
                    .unwrap(),
            )
        };
        let ok = post(me).await.unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&ok.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["id"], format!("claude:{SID}"));
        assert_eq!(body["map"]["summary"], "tests pass");
        assert_eq!(
            post(u32::MAX - 1).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn lists_runs_with_hidden_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        fake_home(tmp.path(), cwd.to_str().unwrap());
        let (status, body) = call(app(tmp.path()), "GET", "/api/agents").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["runs"][0]["id"], format!("claude:{SID}"));
        assert_eq!(body["runs"][0]["state"], "resumable");
        assert_eq!(body["hidden"]["stale"], 0);
    }

    #[tokio::test]
    async fn open_dry_run_renders_resume_command() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd_s = cwd.to_str().unwrap().to_string();
        fake_home(tmp.path(), &cwd_s);
        let (status, body) = call(
            app(tmp.path()),
            "POST",
            &format!("/api/agents/claude%3A{SID}/open?dry_run=true"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["action"], "would_launch");
        let command = body["command"].as_str().unwrap();
        assert!(command.starts_with(&format!("cd '{cwd_s}' && ")));
        assert!(command.ends_with(&format!(" && claude --resume {SID}")));
    }

    /// A fake home whose one run sits in a Git checkout named `api`; returns
    /// the checkout as Git reports it.
    fn home_with_checkout(tmp: &std::path::Path) -> String {
        let cwd = tmp.join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&cwd)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        fake_home(tmp, cwd.to_str().unwrap());
        cwd.canonicalize().unwrap().to_str().unwrap().to_string()
    }

    async fn post_json(
        app: Router,
        uri: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| serde_json::Value::String(String::from_utf8_lossy(&bytes).into()));
        (status, json)
    }

    #[tokio::test]
    async fn lists_projects_a_run_can_start_in() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = home_with_checkout(tmp.path());
        let (status, body) = call(app(tmp.path()), "GET", "/api/agents/projects").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["projects"][0]["key"], "api");
        assert_eq!(body["projects"][0]["dir"], checkout.as_str());
        assert_eq!(body["projects"][0]["runs"], 1);
        assert_eq!(
            body["harnesses"],
            serde_json::json!(["claude-code", "codex"])
        );
    }

    #[tokio::test]
    async fn start_dry_run_reads_the_prompt_from_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = home_with_checkout(tmp.path());
        let prompts = tmp.path().join(".gctrl/agent-prompts");
        let (status, body) = post_json(
            app(tmp.path()),
            "/api/agents?dry_run=true",
            serde_json::json!({"project": "api", "harness": "claude-code", "prompt": "fix it; $(rm -rf ~)"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["action"], "would_launch");
        assert_eq!(body["detail"], checkout.as_str());
        let command = body["command"].as_str().unwrap();
        assert!(command.starts_with(&format!("cd '{checkout}' && ")));
        assert!(command.ends_with(&format!(
            " && claude -- \"$(command cat '{}')\"",
            prompts.join("prompt-dry-run.txt").display()
        )));
        assert!(!command.contains("rm -rf"));
        assert!(!prompts.exists(), "a dry run writes no prompt file");

        let (_, body) = post_json(
            app(tmp.path()),
            "/api/agents?dry_run=true",
            serde_json::json!({"project": "api", "harness": "codex", "prompt": "  "}),
        )
        .await;
        assert!(body["command"].as_str().unwrap().ends_with(" && codex"));
    }

    #[tokio::test]
    async fn start_rejects_unknown_project_harness_and_long_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        home_with_checkout(tmp.path());
        let post = |body: serde_json::Value| post_json(app(tmp.path()), "/api/agents", body);
        let (status, _) =
            post(serde_json::json!({"project": "nope", "harness": "codex", "prompt": "hi"})).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) =
            post(serde_json::json!({"project": "api", "harness": "hermes", "prompt": "hi"})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let long = "a".repeat(start::MAX_PROMPT_BYTES + 1);
        let (status, _) =
            post(serde_json::json!({"project": "api", "harness": "codex", "prompt": long})).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn open_rejects_missing_cwd_and_unknown_id() {
        let tmp = tempfile::tempdir().unwrap();
        fake_home(tmp.path(), "/nonexistent/api");
        let (status, _) = call(
            app(tmp.path()),
            "POST",
            &format!("/api/agents/claude:{SID}/open"),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = call(app(tmp.path()), "POST", "/api/agents/claude:nope/open").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn open_does_not_launch_a_run_owned_by_gather() {
        let tmp = tempfile::tempdir().unwrap();
        fake_home(tmp.path(), tmp.path().to_str().unwrap());
        let index = Arc::new(AgentIndex::new(Paths::from_home(tmp.path())));
        let claim = index.claim_run(&format!("claude:{SID}")).unwrap();
        claim.queue();
        let (status, body) = call(
            router::<()>(Arc::clone(&index)),
            "POST",
            &format!("/api/agents/claude:{SID}/open"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["action"], "none");
        assert_eq!(body["detail"], "launch_in_progress");
    }

    fn run_with(handoff_n: Option<u32>, live: Option<crate::model::LiveInfo>) -> AgentRun {
        use crate::model::{Harness, MapHandoff, RunState, SessionMap};
        AgentRun {
            id: "claude:x".into(),
            harness: Harness::ClaudeCode,
            native_id: "x".into(),
            title: "t".into(),
            name: None,
            project_key: "p".into(),
            cwd: "/w".into(),
            cwd_exists: true,
            worktree: None,
            checkout: None,
            git_branch: None,
            goal: None,
            progress: None,
            map: Some(SessionMap {
                handoffs: vec![MapHandoff {
                    who: "operator".into(),
                    kind: "signoff".into(),
                    action: "Merge #247".into(),
                    why: None,
                    n: handoff_n,
                    pinned: false,
                }],
                ..Default::default()
            }),
            links: None,
            last_prompt: None,
            pr: None,
            cost_usd: None,
            tokens: None,
            model: None,
            started_at: String::new(),
            updated_at: String::new(),
            headless: false,
            archived: false,
            stale: false,
            live,
            state: RunState::Idle,
            resume_command: None,
        }
    }

    fn live(status: LiveStatus, tty: Option<&str>) -> Option<crate::model::LiveInfo> {
        Some(crate::model::LiveInfo {
            pid: 7,
            tty: tty.map(str::to_string),
            status,
        })
    }

    #[test]
    fn approves_an_open_row_of_an_idle_session_only() {
        let tty = Some("/dev/ttys004");
        let idle = run_with(Some(2), live(LiveStatus::Idle, tty));
        let expected = |n| run_with(Some(n), None).map.unwrap().handoffs.remove(0);
        assert_eq!(
            approve_target(&idle, 2, &expected(2)),
            Ok(("/dev/ttys004".into(), "\\2 approve".into()))
        );
        let refused = |run: &AgentRun, n: u32| approve_target(run, n, &expected(n)).unwrap_err().1;
        assert!(refused(&idle, 1).contains("no longer open"));
        assert!(refused(&run_with(None, live(LiveStatus::Idle, tty)), 1).contains("no longer open"));
        assert!(refused(&run_with(Some(1), None), 1).contains("not running"));
        assert!(
            refused(&run_with(Some(1), live(LiveStatus::Idle, None)), 1).contains("no terminal")
        );
        for status in [LiveStatus::Busy, LiveStatus::Unknown] {
            let r = run_with(Some(1), live(status, tty));
            assert_eq!(
                approve_target(&r, 1, &expected(1)).unwrap_err().0,
                StatusCode::CONFLICT
            );
            assert!(refused(&r, 1).contains("mid-turn"));
        }
        let mut replaced = idle.clone();
        replaced.map.as_mut().unwrap().handoffs[0].action = "Approve another change".into();
        let error = approve_target(&replaced, 2, &expected(2)).unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert!(error.1.contains("changed"));
    }

    #[tokio::test]
    async fn approve_checks_the_run_before_typing() {
        let tmp = tempfile::tempdir().unwrap();
        fake_home(tmp.path(), tmp.path().to_str().unwrap());
        let index = Arc::new(AgentIndex::new(Paths::from_home(tmp.path())));
        let post = |uri: String, body: serde_json::Value| {
            router::<()>(Arc::clone(&index)).oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
        };
        let table = "| \\ | Who | Type | Action | Why |\n| --- | --- | --- | --- | --- |\n\
                     | \\1 | 🙋🏻‍♂️ operator | ✍️ [SignOff] | Merge #247 | |\n";
        let r = post(
            format!("/api/agents/claude:{SID}/map"),
            serde_json::json!({ "reply": table }),
        )
        .await
        .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let approve = format!("/api/agents/claude:{SID}/approve?dry_run=true");
        let stale = serde_json::json!({
            "n": 1,
            "expected": {"n": 1, "who": "operator", "type": "signoff", "action": "Approve an older action"}
        });
        let r = post(approve.clone(), stale).await.unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT);
        let body = r.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&body).contains("changed"));
        let request_body = |n| {
            serde_json::json!({"n": n, "expected": {
                "n": n, "who": "operator", "type": "signoff", "action": "Merge #247"
            }})
        };
        let r = post(approve.clone(), request_body(1)).await.unwrap();
        // The fake run has no process, so it is not running.
        assert_eq!(r.status(), StatusCode::CONFLICT);
        let body = r.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&body).contains("not running"));
        let r = post(approve, request_body(2)).await.unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT);
        let r = post("/api/agents/claude:nope/approve".into(), request_body(1))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn the_list_carries_links_without_the_map() {
        use crate::index::{run_links, ListOptions};
        use crate::model::{MapRef, MapReport, PrLink};
        let pr = |n: u64| MapRef {
            kind: "pr".into(),
            repo: "o/r".into(),
            number: n,
            url: format!("https://github.com/o/r/pull/{n}"),
            roles: vec![],
            title: None,
            state: Some("open".into()),
        };
        let mut run = run_with(Some(1), None);
        run.updated_at = "2026-11-29T01:00:00Z".into();
        let map = run.map.as_mut().unwrap();
        map.refs = vec![pr(247)];
        map.reports = vec![MapReport {
            slug: "plan".into(),
            url: Some("https://r.example/plan".into()),
            path: None,
            unanswered: Some(2),
            done: false,
        }];
        map.updated_at = Some("2026-11-29T02:00:00Z".into());
        run.pr = Some(PrLink {
            number: 248,
            url: "https://github.com/o/r/pull/248".into(),
            repository: Some("o/r".into()),
        });
        let links = run_links(&run).unwrap();
        assert_eq!(
            links.refs.iter().map(|r| r.number).collect::<Vec<_>>(),
            vec![247, 248]
        );
        assert_eq!(links.reports.len(), 1);
        assert_eq!(links.at, "2026-11-29T02:00:00Z");

        // The run's PR is not repeated when the map already lists it.
        run.pr.as_mut().unwrap().url = pr(247).url;
        assert_eq!(run_links(&run).unwrap().refs.len(), 1);
        run.map.as_mut().unwrap().updated_at = None;
        assert_eq!(run_links(&run).unwrap().at, "2026-11-29T01:00:00Z");

        let listed = AgentIndex::list(&[run.clone()], ListOptions::default(), Utc::now());
        assert!(listed.runs[0].map.is_none());
        assert_eq!(listed.runs[0].links.as_ref().unwrap().refs[0].number, 247);

        let bare = run_with(Some(1), None);
        assert_eq!(run_links(&bare), None);
    }
}
