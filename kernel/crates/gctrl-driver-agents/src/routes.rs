//! `/api/agents/*` routes. Contract: spec § HTTP API.

use crate::captures::MAX_BODY;
use crate::gather::{gather, GatherRequest};
use crate::index::{launch_request, owning_run, AgentIndex, Caller, ListOptions};
use crate::kernel_maps::valid_run_id;
use crate::model::{AgentRun, Harness, LiveStatus, MapHandoff, OpenResponse};
use crate::procs;
use crate::start::{self, PromptError};
use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Path, Query, State},
    http::{request::Parts, StatusCode},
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
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// The TCP peer of a request, when the server records connection info
/// (`into_make_service_with_connect_info`).
struct Peer(Option<SocketAddr>);

impl<S: Send + Sync> FromRequestParts<S> for Peer {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Peer(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0),
        ))
    }
}

/// Who sent the request, classified against `runs`.
async fn caller(index: &Arc<AgentIndex>, peer: Peer, runs: Vec<AgentRun>) -> Caller {
    let idx = Arc::clone(index);
    tokio::task::spawn_blocking(move || idx.caller(peer.0, &runs, &procs::snapshot()))
        .await
        .unwrap_or(Caller::Unknown)
}

/// Starting a run or approving a hand-off types caller-chosen text into a
/// terminal, so a process inside an agent run may not do either: the
/// operator's client (the desktop app, a shell) runs outside every run.
fn refuse_from_inside_a_run(caller: &Caller, what: &str) -> Option<Response> {
    match caller {
        Caller::Run(owner) => Some(
            (
                StatusCode::FORBIDDEN,
                format!("{what} comes from the operator, not from inside agent run {owner}"),
            )
                .into_response(),
        ),
        Caller::Outside | Caller::Unknown => None,
    }
}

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

async fn graph(State(index): State<Arc<AgentIndex>>) -> Response {
    let all = match runs(&index, LIST_MAX_AGE).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let idx = Arc::clone(&index);
    match tokio::task::spawn_blocking(move || idx.graph(&all, Utc::now())).await {
        Ok(g) => Json(g).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn tasks(State(index): State<Arc<AgentIndex>>, Path(id): Path<String>) -> Response {
    let all = match runs(&index, LIST_MAX_AGE).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let idx = Arc::clone(&index);
    match tokio::task::spawn_blocking(move || idx.task_graph(&all, &id)).await {
        Ok(Some(g)) => Json(g).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "unknown run").into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Cache header for capture images: an id names the same bytes forever.
const CAPTURE_CACHE: &str = "private, max-age=31536000, immutable";

async fn get_capture(
    State(index): State<Arc<AgentIndex>>,
    Path((id, capture)): Path<(String, String)>,
) -> Response {
    let all = match runs(&index, LIST_MAX_AGE).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let idx = Arc::clone(&index);
    match tokio::task::spawn_blocking(move || idx.capture_image(&all, &id, &capture)).await {
        Ok(Some((media, bytes))) => (
            [
                (axum::http::header::CONTENT_TYPE, media),
                (axum::http::header::CACHE_CONTROL, CAPTURE_CACHE.to_string()),
            ],
            bytes,
        )
            .into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "unknown capture").into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Debug, Default, Deserialize)]
struct CaptureParams {
    name: Option<String>,
    caption: Option<String>,
    step: Option<String>,
}

/// Store the posted file for the run the sender is inside, or for `target`
/// when it names the sender's own run.
fn store_capture(
    idx: &AgentIndex,
    peer: Option<SocketAddr>,
    target: Option<String>,
    params: CaptureParams,
    media: &str,
    body: &[u8],
) -> Result<Response, (StatusCode, String)> {
    if let Some(id) = &target {
        if !valid_run_id(id) {
            return Err((
                StatusCode::BAD_REQUEST,
                "id must be <harness>:<native id> with a known harness".into(),
            ));
        }
    }
    let owner = writer_run(idx, peer, None)?;
    if target.as_ref().is_some_and(|id| *id != owner) {
        return Err((
            StatusCode::FORBIDDEN,
            format!("a process inside run {owner} cannot post a capture for another run"),
        ));
    }
    let name = params.name.as_deref().map(str::trim).unwrap_or_default();
    if name.is_empty() || name.chars().count() > crate::captures::NAME_MAX {
        return Err((StatusCode::BAD_REQUEST, "name required".into()));
    }
    let media_type = media
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if crate::captures::sniff(body) != Some(media_type.as_str()) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "png, jpeg, gif or webp only".into(),
        ));
    }
    let all = idx.refresh_if_older(LIST_MAX_AGE, Utc::now());
    let post = crate::captures::NewPost {
        name,
        caption: params.caption.as_deref(),
        step: params.step.as_deref(),
        media_type: &media_type,
        body,
    };
    let (id, node, created) = idx
        .post_capture(&all, &owner, post)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(serde_json::json!({"id": id, "run": owner, "node": node})),
    )
        .into_response())
}

async fn post_capture_by_process(
    State(index): State<Arc<AgentIndex>>,
    peer: Peer,
    Query(params): Query<CaptureParams>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    post_capture(index, peer, None, params, headers, body).await
}

async fn post_capture_for_run(
    State(index): State<Arc<AgentIndex>>,
    Path(id): Path<String>,
    peer: Peer,
    Query(params): Query<CaptureParams>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    post_capture(index, peer, Some(id), params, headers, body).await
}

async fn post_capture(
    index: Arc<AgentIndex>,
    peer: Peer,
    target: Option<String>,
    params: CaptureParams,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let media = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    match tokio::task::spawn_blocking(move || {
        store_capture(&index, peer.0, target, params, &media, &body)
    })
    .await
    {
        Ok(Ok(resp)) => resp,
        Ok(Err(e)) => e.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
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
    let req = match launch_request(run.harness, &run.native_id, &run.cwd) {
        Ok(r) => r,
        Err(e) => return comm_error(e),
    };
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
    peer: Peer,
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
    if let Some(refused) =
        refuse_from_inside_a_run(&caller(&index, peer, all.clone()).await, "starting a run")
    {
        return refused;
    }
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
    peer: Peer,
    Json(body): Json<ApproveBody>,
) -> Response {
    // Busy or idle must be current: see approve_target.
    let all = match runs(&index, Duration::ZERO).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    if let Some(refused) =
        refuse_from_inside_a_run(&caller(&index, peer, all.clone()).await, "an approval")
    {
        return refused;
    }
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

type MapResult = Result<serde_json::Value, (StatusCode, String)>;

fn map_response(res: Result<MapResult, tokio::task::JoinError>) -> Response {
    match res {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => e.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// The run whose map the request may write: the live run that holds the
/// sending process, found from the connection, never from the body.
/// `pid`, when the body names one, must belong to the same run. The index
/// is refreshed first, so a session started inside another session's shell
/// resolves to itself.
fn writer_run(
    index: &AgentIndex,
    peer: Option<SocketAddr>,
    pid: Option<u32>,
) -> Result<String, (StatusCode, String)> {
    let runs = index.refresh(Utc::now());
    let procs = procs::snapshot();
    let Caller::Run(owner) = index.caller(peer, &runs, &procs) else {
        return Err((
            StatusCode::FORBIDDEN,
            "a map is written only by a process inside its live agent run".into(),
        ));
    };
    if let Some(pid) = pid {
        if owning_run(&runs, &procs, pid).as_deref() != Some(owner.as_str()) {
            return Err((
                StatusCode::FORBIDDEN,
                format!("process {pid} is not inside run {owner}"),
            ));
        }
    }
    Ok(owner)
}

async fn update_map(
    State(index): State<Arc<AgentIndex>>,
    Path(id): Path<String>,
    peer: Peer,
    Json(upd): Json<crate::kernel_maps::MapUpdate>,
) -> Response {
    if !valid_run_id(&id) {
        return (
            StatusCode::BAD_REQUEST,
            "id must be <harness>:<native id> with a known harness",
        )
            .into_response();
    }
    let idx = Arc::clone(&index);
    map_response(
        tokio::task::spawn_blocking(move || -> MapResult {
            let owner = writer_run(&idx, peer.0, None)?;
            if owner != id {
                return Err((
                    StatusCode::FORBIDDEN,
                    format!("a process inside run {owner} cannot write the map of {id}"),
                ));
            }
            let map = idx
                .update_map(&id, upd)
                .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
            serde_json::to_value(map)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
        })
        .await,
    )
}

/// A map update from a command running inside an agent session, which
/// knows its own process but not its run id.
#[derive(Deserialize)]
struct ProcessMap {
    /// Optional: when given, it must belong to the same run as the process
    /// that sent the request.
    #[serde(default)]
    pid: Option<u32>,
    #[serde(flatten)]
    update: crate::kernel_maps::MapUpdate,
}

async fn update_map_by_process(
    State(index): State<Arc<AgentIndex>>,
    peer: Peer,
    Json(body): Json<ProcessMap>,
) -> Response {
    let idx = Arc::clone(&index);
    map_response(
        tokio::task::spawn_blocking(move || -> MapResult {
            let owner = writer_run(&idx, peer.0, body.pid)?;
            let map = idx
                .update_map(&owner, body.update)
                .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
            Ok(serde_json::json!({ "id": owner, "map": map }))
        })
        .await,
    )
}

async fn cancel_gather(State(index): State<Arc<AgentIndex>>, Path(id): Path<String>) -> StatusCode {
    index.dequeue_gather(&id);
    StatusCode::NO_CONTENT
}

pub fn router<S: Clone + Send + Sync + 'static>(index: Arc<AgentIndex>) -> Router<S> {
    Router::new()
        .route("/api/agents", get(list).post(start_run))
        .route("/api/agents/projects", get(start_options))
        .route("/api/agents/graph", get(graph))
        .route("/api/agents/{id}/tasks", get(tasks))
        .route("/api/agents/{id}/captures/{capture}", get(get_capture))
        .route(
            "/api/agents/captures",
            post(post_capture_by_process).layer(DefaultBodyLimit::max(MAX_BODY)),
        )
        .route(
            "/api/agents/{id}/captures",
            post(post_capture_for_run).layer(DefaultBodyLimit::max(MAX_BODY)),
        )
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

    /// A fake home whose run `claude:SID` is live, with the test process
    /// standing in for the Claude session.
    fn live_home(tmp: &std::path::Path) {
        let cwd = tmp.join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        fake_home(tmp, cwd.to_str().unwrap());
        let me = std::process::id();
        let start = crate::procs::snapshot()
            .get(&me)
            .map(|p| p.lstart.clone())
            .unwrap_or_default();
        let sessions = tmp.join(".claude/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            sessions.join(format!("{me}.json")),
            serde_json::json!({"pid": me, "sessionId": SID, "cwd": cwd, "status": "idle", "procStart": start})
                .to_string(),
        )
        .unwrap();
    }

    /// The sender is the test process, inside the live run.
    fn from_inside(_: SocketAddr) -> Option<u32> {
        Some(std::process::id())
    }

    /// The sender is a process outside every run (launchd stands in).
    fn from_outside(_: SocketAddr) -> Option<u32> {
        Some(1)
    }

    fn peer() -> ConnectInfo<SocketAddr> {
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 50_000)))
    }

    /// POST `body` to `uri`, from the recorded peer when `with_peer`.
    async fn post_from(
        index: &Arc<AgentIndex>,
        uri: &str,
        body: serde_json::Value,
        with_peer: bool,
    ) -> (StatusCode, serde_json::Value) {
        let mut req = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json");
        if with_peer {
            req = req.extension(peer());
        }
        let resp = router::<()>(Arc::clone(index))
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| serde_json::Value::String(String::from_utf8_lossy(&bytes).into()));
        (status, json)
    }

    const SID_B: &str = "bbbbbbbb-8358-416b-83f3-355a59325193";

    /// Two runs, `SID` named alpha and `SID_B` named beta; alpha sent beta
    /// one message that both transcripts record.
    fn talking_home(tmp: &std::path::Path) {
        let cwd = tmp.join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        let proj = tmp.join(".claude/projects/-w");
        std::fs::create_dir_all(&proj).unwrap();
        let ts = "2026-12-10T08:00:00.000Z";
        let line = |v: serde_json::Value| v.to_string();
        let alpha = [
            line(
                serde_json::json!({"type":"user","cwd":cwd,"timestamp":ts,"message":{"content":"hi"}}),
            ),
            line(serde_json::json!({"type":"agent-name","agentName":"alpha","timestamp":ts})),
            line(
                serde_json::json!({"type":"assistant","sessionId":SID,"timestamp":ts,"message":{"content":[
                {"type":"tool_use","name":"SendMessage","id":"t1","input":{"to":"uds:/tmp/cc-socks/5.sock","summary":"Hold publishing","recipient_kind":"session"}}]}}),
            ),
            line(
                serde_json::json!({"type":"user","sessionId":SID,"timestamp":ts,
                "message":{"content":[{"type":"tool_result","tool_use_id":"t1"}]},
                "toolUseResult":{"success":true,"msg_id":"m1"}}),
            ),
        ];
        let beta = [
            line(
                serde_json::json!({"type":"user","cwd":cwd,"timestamp":ts,"message":{"content":"hi"}}),
            ),
            line(serde_json::json!({"type":"agent-name","agentName":"beta","timestamp":ts})),
            line(
                serde_json::json!({"type":"user","sessionId":SID_B,"timestamp":ts,
                "origin":{"kind":"peer","msg_id":"m1","name":"alpha","body":"b"},"message":{"content":"x"}}),
            ),
        ];
        std::fs::write(proj.join(format!("{SID}.jsonl")), alpha.join("\n") + "\n").unwrap();
        std::fs::write(proj.join(format!("{SID_B}.jsonl")), beta.join("\n") + "\n").unwrap();
    }

    #[tokio::test]
    async fn graph_route_scans_in_the_background_then_returns_the_edge() {
        let tmp = tempfile::tempdir().unwrap();
        talking_home(tmp.path());
        let app = app(tmp.path());
        let mut body = serde_json::Value::Null;
        for _ in 0..100 {
            let (status, json) = call(app.clone(), "GET", "/api/agents/graph").await;
            assert_eq!(status, StatusCode::OK);
            body = json;
            if body["complete"] == true {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(body["complete"], true);
        assert_eq!(body["unresolved"], 0);
        let edge = &body["edges"][0];
        assert_eq!(edge["from"], format!("claude:{SID}"));
        assert_eq!(edge["to"], format!("claude:{SID_B}"));
        assert_eq!(edge["kind"], "message");
        assert_eq!(edge["count"], 1);
        assert_eq!(edge["summary"], "Hold publishing");
        assert_eq!(body["runs"].as_array().unwrap().len(), 2);
        assert_eq!(body["agents"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn tasks_route_returns_a_graph_and_404s_an_unknown_run() {
        let tmp = tempfile::tempdir().unwrap();
        talking_home(tmp.path());
        let app = app(tmp.path());
        let (status, body) = call(
            app.clone(),
            "GET",
            &format!("/api/agents/claude:{SID}/tasks"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["id"], format!("claude:{SID}"));
        assert_eq!(body["complete"], true);
        assert_eq!(body["nodes"][0]["id"], "goal");
        assert_eq!(
            body["truncated"],
            serde_json::json!({"tasks": 0, "subagents": 0, "captures": 0})
        );

        let (status, _) = call(app, "GET", "/api/agents/claude:nope/tasks").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nbytes";

    async fn raw(
        index: &Arc<AgentIndex>,
        method: &str,
        uri: &str,
        content_type: Option<&str>,
        body: Vec<u8>,
        with_peer: bool,
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(ct) = content_type {
            req = req.header("content-type", ct);
        }
        if with_peer {
            req = req.extension(peer());
        }
        let resp = router::<()>(Arc::clone(index))
            .oneshot(req.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let (status, headers) = (resp.status(), resp.headers().clone());
        let bytes = resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec();
        (status, headers, bytes)
    }

    fn json_of(bytes: &[u8]) -> serde_json::Value {
        serde_json::from_slice(bytes).unwrap_or(serde_json::Value::Null)
    }

    /// `live_home` plus a `Read` of an image whose result holds `PNG`.
    fn home_with_a_screenshot(tmp: &std::path::Path) {
        use base64::Engine;
        live_home(tmp);
        let path = tmp.join(format!(".claude/projects/-w/{SID}.jsonl"));
        let data = base64::engine::general_purpose::STANDARD.encode(PNG);
        let call = serde_json::json!({"type":"assistant","timestamp":"2026-12-10T08:00:00.000Z",
            "message":{"content":[{"type":"tool_use","name":"Read","id":"r1","input":{"file_path":"/w/board.png"}}]}});
        let image = serde_json::json!({"type":"user","timestamp":"2026-12-10T08:00:01.000Z",
            "message":{"content":[{"type":"tool_result","tool_use_id":"r1","content":[
                {"type":"image","source":{"type":"base64","media_type":"image/png","data":data}}]}]}});
        let mut body = std::fs::read_to_string(&path).unwrap();
        body.push_str(&format!("{call}\n{image}\n"));
        std::fs::write(path, body).unwrap();
    }

    #[tokio::test]
    async fn serves_a_listed_capture_and_404s_everything_else() {
        let tmp = tempfile::tempdir().unwrap();
        home_with_a_screenshot(tmp.path());
        let index = Arc::new(AgentIndex::new(Paths::from_home(tmp.path())));
        let (status, _, body) = raw(
            &index,
            "GET",
            &format!("/api/agents/claude:{SID}/tasks"),
            None,
            vec![],
            false,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let g = json_of(&body);
        let cap = &g["captures"][0];
        assert_eq!(cap["label"], "board.png");
        assert_eq!(cap["source"], "transcript");
        let id = cap["id"].as_str().unwrap().to_string();

        let (status, headers, bytes) = raw(
            &index,
            "GET",
            &format!("/api/agents/claude:{SID}/captures/{id}"),
            None,
            vec![],
            false,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["content-type"], "image/png");
        assert_eq!(
            headers["cache-control"],
            "private, max-age=31536000, immutable"
        );
        assert_eq!(bytes, PNG);

        for unlisted in [
            "t.main.1.0",
            "p.0123456789abcdef",
            "t.%2E%2E%2Fevil.0.0",
            "t.main.0.0.0",
        ] {
            let (status, _, _) = raw(
                &index,
                "GET",
                &format!("/api/agents/claude:{SID}/captures/{unlisted}"),
                None,
                vec![],
                false,
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{unlisted}");
        }
        let (status, _, _) = raw(
            &index,
            "GET",
            &format!("/api/agents/claude:nope/captures/{id}"),
            None,
            vec![],
            false,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn posting_a_capture_follows_the_status_table() {
        let tmp = tempfile::tempdir().unwrap();
        live_home(tmp.path());
        let index =
            Arc::new(AgentIndex::new(Paths::from_home(tmp.path())).with_peer_pid(from_inside));
        let url = "/api/agents/captures?name=shot.png&caption=Filters";

        let (status, _, body) =
            raw(&index, "POST", url, Some("image/png"), PNG.to_vec(), true).await;
        assert_eq!(status, StatusCode::CREATED);
        let first = json_of(&body);
        assert_eq!(first["run"], format!("claude:{SID}"));
        assert_eq!(first["node"], "goal");
        let id = first["id"].as_str().unwrap().to_string();
        assert!(id.starts_with("p.") && id.len() == 18);

        let (status, _, body) =
            raw(&index, "POST", url, Some("image/png"), PNG.to_vec(), true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json_of(&body)["id"], id);

        let (_, _, body) = raw(
            &index,
            "GET",
            &format!("/api/agents/claude:{SID}/tasks"),
            None,
            vec![],
            false,
        )
        .await;
        let cap = json_of(&body)["captures"][0].clone();
        assert_eq!(
            (
                cap["id"].as_str(),
                cap["source"].as_str(),
                cap["caption"].as_str()
            ),
            (Some(id.as_str()), Some("posted"), Some("Filters"))
        );
        let (status, headers, bytes) = raw(
            &index,
            "GET",
            &format!("/api/agents/claude:{SID}/captures/{id}"),
            None,
            vec![],
            false,
        )
        .await;
        assert_eq!((status, bytes.as_slice()), (StatusCode::OK, PNG));
        assert_eq!(headers["content-type"], "image/png");

        // The named-run form requires the sender to be inside that run.
        let named = format!("/api/agents/claude:{SID}/captures?name=n.png");
        let (status, _, _) = raw(
            &index,
            "POST",
            &named,
            Some("image/png"),
            PNG.to_vec(),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let other = "/api/agents/claude:other/captures?name=n.png";
        let (status, _, _) =
            raw(&index, "POST", other, Some("image/png"), PNG.to_vec(), true).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, _) = raw(
            &index,
            "POST",
            "/api/agents/captures",
            Some("image/png"),
            PNG.to_vec(),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "name missing");
        let long = format!("/api/agents/captures?name={}", "x".repeat(121));
        let (status, _, _) =
            raw(&index, "POST", &long, Some("image/png"), PNG.to_vec(), true).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "name too long");
        let (status, _, _) = raw(&index, "POST", url, Some("image/gif"), PNG.to_vec(), true).await;
        assert_eq!(
            status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "magic differs from the type"
        );
        let (status, _, _) = raw(
            &index,
            "POST",
            url,
            Some("text/plain"),
            b"hi".to_vec(),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let mut big = PNG.to_vec();
        big.resize(20 * 1024 * 1024 + 1, 0);
        let (status, _, _) = raw(&index, "POST", url, Some("image/png"), big, true).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

        let outside =
            Arc::new(AgentIndex::new(Paths::from_home(tmp.path())).with_peer_pid(from_outside));
        let (status, _, _) =
            raw(&outside, "POST", url, Some("image/png"), PNG.to_vec(), true).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) = raw(
            &outside,
            "POST",
            url,
            Some("image/png"),
            PNG.to_vec(),
            false,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "no recorded peer");
    }

    #[tokio::test]
    async fn reported_map_shows_on_the_run_and_only_in_detail() {
        let tmp = tempfile::tempdir().unwrap();
        live_home(tmp.path());
        let index =
            Arc::new(AgentIndex::new(Paths::from_home(tmp.path())).with_peer_pid(from_inside));
        let uri = format!("/api/agents/claude:{SID}/map");
        let (status, _) = post_from(
            &index,
            &uri,
            serde_json::json!({"status": "sleeping"}),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = post_from(
            &index,
            &uri,
            serde_json::json!({"goal": "Ship the API", "status": "blocked",
            "steps": [{"text": "tests", "status": "in_progress"}]}),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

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
        live_home(tmp.path());
        let index =
            Arc::new(AgentIndex::new(Paths::from_home(tmp.path())).with_peer_pid(from_inside));
        let me = std::process::id();
        let body = |pid: Option<u32>| {
            let mut b = serde_json::json!({"summary": "tests pass"});
            if let Some(pid) = pid {
                b["pid"] = pid.into();
            }
            b
        };
        for pid in [Some(me), None] {
            let (status, body) = post_from(&index, "/api/agents/map", body(pid), true).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["id"], format!("claude:{SID}"));
            assert_eq!(body["map"]["summary"], "tests pass");
        }
        // A pid outside the sender's run is refused.
        let (status, _) =
            post_from(&index, "/api/agents/map", body(Some(u32::MAX - 1)), true).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn only_a_process_inside_the_run_writes_its_map() {
        let tmp = tempfile::tempdir().unwrap();
        live_home(tmp.path());
        let paths = || Paths::from_home(tmp.path());
        let own = format!("/api/agents/claude:{SID}/map");
        let other = "/api/agents/claude:0b7c1d2e-7f30-4a41-8b6c-7d8e9f010203/map";
        let goal = serde_json::json!({"goal": "rewritten"});

        let outside = Arc::new(AgentIndex::new(paths()).with_peer_pid(from_outside));
        let unknown = Arc::new(AgentIndex::new(paths()).with_peer_pid(|_| None));
        let inside = Arc::new(AgentIndex::new(paths()).with_peer_pid(from_inside));
        for index in [&outside, &unknown] {
            assert_eq!(
                post_from(index, &own, goal.clone(), true).await.0,
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                post_from(index, "/api/agents/map", goal.clone(), true)
                    .await
                    .0,
                StatusCode::FORBIDDEN
            );
        }
        // No recorded peer: the writer cannot be placed in a run.
        assert_eq!(
            post_from(&inside, &own, goal.clone(), false).await.0,
            StatusCode::FORBIDDEN
        );
        // A run's process cannot write another run's map.
        let (status, msg) = post_from(&inside, other, goal.clone(), true).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(msg.as_str().unwrap().contains("cannot write the map"));
        assert_eq!(
            post_from(&inside, "/api/agents/claude:--x/map", goal.clone(), true)
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
        // Nothing was stored by the refused writes.
        let (_, one) = call(
            router::<()>(Arc::clone(&inside)),
            "GET",
            &format!("/api/agents/claude:{SID}"),
        )
        .await;
        assert_ne!(one["goal"], "rewritten");
        assert_eq!(post_from(&inside, &own, goal, true).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_process_inside_a_run_cannot_start_a_run_or_approve() {
        let tmp = tempfile::tempdir().unwrap();
        live_home(tmp.path());
        let inside =
            Arc::new(AgentIndex::new(Paths::from_home(tmp.path())).with_peer_pid(from_inside));
        let (status, msg) = post_from(
            &inside,
            "/api/agents?dry_run=true",
            serde_json::json!({"project": "api", "harness": "claude-code", "prompt": "hi"}),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{msg}");
        let approve = serde_json::json!({"n": 1, "expected": {
            "n": 1, "who": "operator", "type": "signoff", "action": "Merge #247"
        }});
        let (status, _) = post_from(
            &inside,
            &format!("/api/agents/claude:{SID}/approve?dry_run=true"),
            approve.clone(),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // The operator's client, outside every run, gets past the check.
        let outside =
            Arc::new(AgentIndex::new(Paths::from_home(tmp.path())).with_peer_pid(from_outside));
        let (status, _) = post_from(
            &outside,
            &format!("/api/agents/claude:{SID}/approve?dry_run=true"),
            approve,
            true,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "no such hand-off row");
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

    const AGY_ID: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const AGY_SUB: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

    #[tokio::test]
    async fn lists_and_resumes_an_antigravity_conversation() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        let home = tmp.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&home).unwrap();
        let c = rusqlite::Connection::open(home.join("conversation_summaries.db")).unwrap();
        c.execute_batch(
            "CREATE TABLE conversation_summaries (conversation_id text PRIMARY KEY, title text,
               preview text, last_modified_time datetime, workspace_uris text, status text,
               killed numeric, parent_conversation_id text);",
        )
        .unwrap();
        let now = chrono::Utc::now()
            .format("%Y-%m-%d %H:%M:%S%.6f+00:00")
            .to_string();
        for (id, parent) in [(AGY_ID, ""), (AGY_SUB, AGY_ID)] {
            c.execute(
                "INSERT INTO conversation_summaries VALUES (?1, 'Tidy the parser', '', ?2, ?3, \
                 'CASCADE_RUN_STATUS_IDLE', 0, ?4)",
                rusqlite::params![id, now, format!("[\"file://{}\"]", cwd.display()), parent],
            )
            .unwrap();
        }
        drop(c);

        let (status, body) = call(app(tmp.path()), "GET", "/api/agents").await;
        assert_eq!(status, StatusCode::OK);
        let runs = body["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 1, "a sub-agent is not a run");
        assert_eq!(runs[0]["id"], format!("antigravity:{AGY_ID}"));
        assert_eq!(runs[0]["harness"], "antigravity");
        assert_eq!(runs[0]["title"], "Tidy the parser");
        assert_eq!(runs[0]["state"], "resumable");

        let (status, body) = call(
            app(tmp.path()),
            "POST",
            &format!("/api/agents/antigravity%3A{AGY_ID}/open?dry_run=true"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let command = body["command"].as_str().unwrap();
        assert!(command.ends_with(&format!(" && agy --conversation {AGY_ID}")));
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
        let (status, _) =
            post(serde_json::json!({"project": "api", "harness": "antigravity", "prompt": "hi"}))
                .await;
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
        // Any difference from the row the operator saw refuses the approval.
        let edits: [fn(&mut MapHandoff); 5] = [
            |h| h.action = "Approve another change".into(),
            |h| h.why = Some("added later".into()),
            |h| h.who = "agent".into(),
            |h| h.kind = "ops".into(),
            |h| h.pinned = true,
        ];
        for edit in edits {
            let mut replaced = idle.clone();
            edit(&mut replaced.map.as_mut().unwrap().handoffs[0]);
            let error = approve_target(&replaced, 2, &expected(2)).unwrap_err();
            assert_eq!(error.0, StatusCode::CONFLICT);
            assert!(error.1.contains("changed"));
        }
        // The row number in the body and in the expected row must agree.
        assert!(approve_target(&idle, 2, &expected(1)).is_err());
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
        let reply: crate::kernel_maps::MapUpdate =
            serde_json::from_value(serde_json::json!({ "reply": table })).unwrap();
        index.update_map(&format!("claude:{SID}"), reply).unwrap();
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
