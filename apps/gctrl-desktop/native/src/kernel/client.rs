//! Transport to the kernel HTTP API. Rules: desktop-gpui.md § Kernel Client.
//!
//! [`KernelClient`] is the one boundary between the app and kernel state.
//! Views call the typed functions in [`super::api`], which build a
//! [`Request`] and send it through the trait; tests inject
//! [`super::fake::FakeKernel`]. [`HttpKernel`] sends the API token only to a
//! kernel that has proven it holds it ([`super::auth`]).

use super::auth::{Gate, TokenSource};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::BufRead;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:4318";
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
pub const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// `GET /api/agents` scans transcripts on a cold index.
pub const AGENTS_READ_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub method: Method,
    /// Path and query, starting with `/`.
    pub path: String,
    pub body: Option<serde_json::Value>,
    pub timeout: Duration,
    /// Sent without the API token: only the token-exempt routes
    /// (`/health`, `/api/auth/proof`).
    pub anonymous: bool,
}

impl Request {
    fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            body: None,
            timeout: READ_TIMEOUT,
            anonymous: false,
        }
    }

    pub fn get(path: impl Into<String>) -> Self {
        Self::new(Method::Get, path)
    }

    pub fn delete(path: impl Into<String>) -> Self {
        Self::new(Method::Delete, path)
    }

    pub fn post(path: impl Into<String>, body: impl Serialize) -> Self {
        Self::new(Method::Post, path).json(body)
    }

    pub fn put(path: impl Into<String>, body: impl Serialize) -> Self {
        Self::new(Method::Put, path).json(body)
    }

    pub fn patch(path: impl Into<String>, body: impl Serialize) -> Self {
        Self::new(Method::Patch, path).json(body)
    }

    pub fn json(mut self, body: impl Serialize) -> Self {
        self.body = Some(serde_json::to_value(body).unwrap_or(serde_json::Value::Null));
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn anonymous(mut self) -> Self {
        self.anonymous = true;
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum KernelError {
    /// No answer: connection refused, reset, or timed out.
    Unreachable(String),
    /// The kernel answered with a status outside 2xx.
    Status { status: u16, body: String },
    /// The body did not decode into the expected type.
    Decode(String),
    /// A process answers on the kernel's port but did not prove it holds
    /// the API token, so the token was not sent.
    Untrusted(String),
}

static STATUS_PREFIX: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^\d{3}: ").expect("static regex"));

impl KernelError {
    pub fn status(&self) -> Option<u16> {
        match self {
            KernelError::Status { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// The text a toast shows: the kernel's error text, with any `NNN: `
    /// status prefix removed. A JSON body's `error` (or `message`) field is
    /// preferred over the raw body.
    pub fn message(&self) -> String {
        let text = match self {
            KernelError::Unreachable(e) => format!("kernel unreachable: {e}"),
            KernelError::Decode(e) => format!("unexpected kernel response: {e}"),
            KernelError::Untrusted(e) => format!("not the gctrl kernel: {e}"),
            KernelError::Status { status, body } => {
                let from_json = serde_json::from_str::<serde_json::Value>(body)
                    .ok()
                    .and_then(|v| {
                        ["error", "message", "detail"]
                            .iter()
                            .find_map(|k| v.get(k).and_then(|s| s.as_str()).map(str::to_string))
                    });
                match from_json {
                    Some(t) => t,
                    None if body.trim().is_empty() => format!("HTTP {status}"),
                    None => body.trim().to_string(),
                }
            }
        };
        STATUS_PREFIX.replace(&text, "").into_owned()
    }
}

impl std::fmt::Display for KernelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KernelError::Status { status, .. } => write!(f, "{status}: {}", self.message()),
            _ => f.write_str(&self.message()),
        }
    }
}

impl std::error::Error for KernelError {}

pub type KernelResult<T> = Result<T, KernelError>;

/// Largest binary body [`KernelClient::send_bytes`] reads.
pub const BYTES_LIMIT: u64 = 32 * 1024 * 1024;

/// A binary response: the bytes and the `Content-Type` that came with them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawBody {
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// A line-oriented body for SSE.
pub type StreamBody = Box<dyn BufRead + Send>;

pub trait KernelClient: Send + Sync + 'static {
    /// Send one request and return the decoded JSON body (`Null` when empty).
    fn send(&self, req: Request) -> KernelResult<serde_json::Value>;

    /// Send a `GET` and return the body as bytes, for routes that answer
    /// with a file rather than JSON.
    fn send_bytes(&self, _req: Request) -> KernelResult<RawBody> {
        Err(KernelError::Unreachable(
            "this client does not read binary responses".into(),
        ))
    }

    /// Open a long-lived `GET` whose body is read line by line (SSE).
    fn stream(&self, path: &str, last_event_id: Option<&str>) -> KernelResult<StreamBody>;
}

/// Typed helpers over [`KernelClient::send`].
pub trait KernelExt {
    fn call<T: DeserializeOwned>(&self, req: Request) -> KernelResult<T>;

    fn get<T: DeserializeOwned>(&self, path: &str) -> KernelResult<T> {
        self.call(Request::get(path))
    }
}

impl<K: KernelClient + ?Sized> KernelExt for K {
    fn call<T: DeserializeOwned>(&self, req: Request) -> KernelResult<T> {
        let value = self.send(req)?;
        serde_json::from_value(value).map_err(|e| KernelError::Decode(e.to_string()))
    }
}

/// The kernel over loopback HTTP. Every request except the token-exempt
/// ones carries `Authorization: Bearer <token>`, once the kernel has proven
/// it holds the token.
pub struct HttpKernel {
    base: String,
    agent: ureq::Agent,
    gate: Gate,
}

impl HttpKernel {
    pub fn new(base: impl Into<String>, tokens: TokenSource) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .http_status_as_error(false)
            // The token never follows a redirect off the kernel.
            .max_redirects(0)
            .build()
            .into();
        Self {
            base: base.into().trim_end_matches('/').to_string(),
            agent,
            gate: Gate::new(tokens),
        }
    }

    /// The token from `GCTRL_API_TOKEN` or `<data_dir>/api-token`.
    /// `GCTRL_KERNEL_URL` overrides the base URL in dev builds only.
    pub fn from_env(data_dir: &Path) -> Self {
        let base = if cfg!(debug_assertions) {
            std::env::var("GCTRL_KERNEL_URL").unwrap_or_else(|_| DEFAULT_BASE_URL.to_string())
        } else {
            DEFAULT_BASE_URL.to_string()
        };
        Self::new(base, TokenSource::from_env(data_dir))
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    /// The token for `req`, proving the kernel first when needed.
    fn token_for(&self, req: &Request) -> KernelResult<Option<String>> {
        if req.anonymous {
            return Ok(None);
        }
        self.gate.token(self, false).map(Some)
    }

    /// A dropped connection may mean another process now holds the port,
    /// and a `401` a changed token: prove the kernel again before the next
    /// request.
    fn after<T>(&self, result: KernelResult<T>) -> KernelResult<T> {
        if let Err(KernelError::Unreachable(_) | KernelError::Status { status: 401, .. }) = &result
        {
            self.gate.reset();
        }
        result
    }

    fn send_with(&self, req: Request, token: Option<&str>) -> KernelResult<serde_json::Value> {
        let url = self.url(&req.path);
        let timeout = Some(req.timeout);
        let body = req.body.unwrap_or(serde_json::Value::Null);
        let result = match req.method {
            Method::Get => with_token(self.agent.get(&url), token)
                .config()
                .timeout_global(timeout)
                .build()
                .call(),
            Method::Delete => with_token(self.agent.delete(&url), token)
                .config()
                .timeout_global(timeout)
                .build()
                .call(),
            Method::Post => with_token(self.agent.post(&url), token)
                .config()
                .timeout_global(timeout)
                .build()
                .send_json(&body),
            Method::Put => with_token(self.agent.put(&url), token)
                .config()
                .timeout_global(timeout)
                .build()
                .send_json(&body),
            Method::Patch => with_token(self.agent.patch(&url), token)
                .config()
                .timeout_global(timeout)
                .build()
                .send_json(&body),
        };
        let mut resp = result.map_err(unreachable)?;
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_string()
            .map_err(unreachable)?;
        if !(200..300).contains(&status) {
            return Err(KernelError::Status { status, body: text });
        }
        if text.trim().is_empty() {
            return Ok(serde_json::Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| KernelError::Decode(e.to_string()))
    }

    fn bytes_with(&self, req: Request, token: Option<&str>) -> KernelResult<RawBody> {
        let mut resp = with_token(self.agent.get(self.url(&req.path)), token)
            .config()
            .timeout_global(Some(req.timeout))
            .build()
            .call()
            .map_err(unreachable)?;
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(BYTES_LIMIT)
            .read_to_vec()
            .map_err(unreachable)?;
        if !(200..300).contains(&status) {
            return Err(KernelError::Status {
                status,
                body: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
        Ok(RawBody {
            content_type,
            bytes,
        })
    }

    fn stream_with(
        &self,
        path: &str,
        last_event_id: Option<&str>,
        token: &str,
    ) -> KernelResult<StreamBody> {
        let mut req = with_token(
            self.agent
                .get(&self.url(path))
                .header("accept", "text/event-stream"),
            Some(token),
        );
        if let Some(id) = last_event_id {
            req = req.header("last-event-id", id);
        }
        let resp = req.call().map_err(unreachable)?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(KernelError::Status {
                status,
                body: String::new(),
            });
        }
        let reader = resp.into_body().into_reader();
        Ok(Box::new(std::io::BufReader::new(reader)))
    }
}

/// Add `Authorization: Bearer <token>` when there is a token.
fn with_token<B>(b: ureq::RequestBuilder<B>, token: Option<&str>) -> ureq::RequestBuilder<B> {
    match token {
        Some(t) => b.header("authorization", format!("Bearer {t}")),
        None => b,
    }
}

fn unreachable(e: ureq::Error) -> KernelError {
    KernelError::Unreachable(e.to_string())
}

impl KernelClient for HttpKernel {
    fn send(&self, req: Request) -> KernelResult<serde_json::Value> {
        let token = self.token_for(&req)?;
        let result = self.send_with(req, token.as_deref());
        self.after(result)
    }

    fn send_bytes(&self, req: Request) -> KernelResult<RawBody> {
        let token = self.token_for(&req)?;
        let result = self.bytes_with(req, token.as_deref());
        self.after(result)
    }

    /// Every stream open proves the kernel again: a reconnect after a
    /// dropped stream may reach a different process.
    fn stream(&self, path: &str, last_event_id: Option<&str>) -> KernelResult<StreamBody> {
        let token = self.gate.token(self, true)?;
        let result = self.stream_with(path, last_event_id, &token);
        self.after(result)
    }
}

/// Percent-encode one path segment or query value.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_prefers_json_error_and_strips_status_prefix() {
        let e = KernelError::Status {
            status: 404,
            body: r#"{"error":"404: unknown project"}"#.into(),
        };
        assert_eq!(e.message(), "unknown project");
        let e = KernelError::Status {
            status: 500,
            body: "500: boom".into(),
        };
        assert_eq!(e.message(), "boom");
        let e = KernelError::Status {
            status: 502,
            body: String::new(),
        };
        assert_eq!(e.message(), "HTTP 502");
    }

    // ── The token over HTTP ──

    use crate::kernel::auth;
    use crate::testing::StubServer;
    use std::io::Read as _;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn kernel(server: &StubServer) -> HttpKernel {
        HttpKernel::new(
            server.base(),
            TokenSource::new(Some(TOKEN.into()), "/nonexistent/api-token".into()),
        )
    }

    /// A stub kernel: the proof route proves `proves` (404 when `None`),
    /// `/api/secret` answers `status`, and the stream path serves one event.
    fn stub(proves: Option<&'static str>, status: u16) -> StubServer {
        StubServer::start(move |req| {
            if let Some(nonce) = req.path.strip_prefix("/api/auth/proof?nonce=") {
                return match proves {
                    Some(t) => (200, format!(r#"{{"proof":"{}"}}"#, auth::proof(t, nonce))),
                    None => (404, r#"{"error":"not found"}"#.into()),
                };
            }
            match req.path.as_str() {
                "/api/secret" => (status, r#"{"ok":true}"#.into()),
                "/api/sessions/stream" => (200, "data: one\n\n".into()),
                _ => (404, String::new()),
            }
        })
    }

    fn proof_requests(server: &StubServer) -> usize {
        server
            .seen()
            .iter()
            .filter(|r| r.path.starts_with("/api/auth/proof?nonce="))
            .count()
    }

    #[test]
    fn proof_ok_sends_the_bearer_token_on_requests_and_streams() {
        let server = stub(Some(TOKEN), 200);
        let k = kernel(&server);
        assert_eq!(
            k.send(Request::get("/api/secret")),
            Ok(serde_json::json!({"ok": true}))
        );
        k.send(Request::post("/api/secret", serde_json::json!({})))
            .unwrap();
        let mut text = String::new();
        k.stream("/api/sessions/stream", None)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "data: one\n\n");

        let seen = server.seen();
        let bearer = format!("Bearer {TOKEN}");
        for r in &seen {
            if r.path.starts_with("/api/auth/proof") {
                assert_eq!(r.authorization, None, "the proof request carries no token");
            } else {
                assert_eq!(r.authorization.as_deref(), Some(bearer.as_str()), "{r:?}");
            }
        }
        // One proof for both requests, and a fresh one for the stream.
        assert_eq!(proof_requests(&server), 2);
        assert_eq!(seen.len(), 5);
    }

    #[test]
    fn send_bytes_returns_the_body_unparsed_with_the_token() {
        let server = stub(Some(TOKEN), 200);
        let k = kernel(&server);
        let raw = k.send_bytes(Request::get("/api/secret")).unwrap();
        assert_eq!(raw.bytes, br#"{"ok":true}"#);
        assert!(server.seen().iter().any(|r| {
            r.path == "/api/secret"
                && r.authorization.as_deref() == Some(&format!("Bearer {TOKEN}"))
        }));
        let bad = stub(Some(TOKEN), 404);
        let err = kernel(&bad)
            .send_bytes(Request::get("/api/secret"))
            .unwrap_err();
        assert_eq!(err.status(), Some(404));
    }

    #[test]
    fn proof_wrong_never_sends_the_token() {
        let server = stub(Some("a-different-token"), 200);
        let k = kernel(&server);
        let err = k.send(Request::get("/api/secret")).unwrap_err();
        assert!(matches!(err, KernelError::Untrusted(_)), "{err:?}");
        assert!(matches!(
            k.stream("/api/sessions/stream", None),
            Err(KernelError::Untrusted(_))
        ));
        let seen = server.seen();
        assert!(seen.iter().all(|r| r.authorization.is_none()), "{seen:?}");
        assert!(seen.iter().all(|r| r.path.starts_with("/api/auth/proof")));
    }

    #[test]
    fn proof_missing_never_sends_the_token() {
        let server = stub(None, 200);
        let k = kernel(&server);
        assert_eq!(
            k.send(Request::get("/api/secret")),
            Err(KernelError::Untrusted(
                "/api/auth/proof answered HTTP 404".into()
            ))
        );
        let seen = server.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].authorization, None);
    }

    #[test]
    fn anonymous_requests_skip_the_proof_and_the_token() {
        let server = stub(None, 200);
        let k = kernel(&server);
        k.send(Request::get("/api/secret").anonymous()).unwrap();
        let seen = server.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].authorization, None);
    }

    #[test]
    fn a_401_proves_the_kernel_again_before_the_next_request() {
        let server = stub(Some(TOKEN), 401);
        let k = kernel(&server);
        assert_eq!(
            k.send(Request::get("/api/secret")).unwrap_err().status(),
            Some(401)
        );
        let _ = k.send(Request::get("/api/secret"));
        assert_eq!(proof_requests(&server), 2);
    }

    #[test]
    fn untrusted_message_names_the_reason() {
        let e = KernelError::Untrusted("its proof does not match the API token".into());
        assert_eq!(
            e.message(),
            "not the gctrl kernel: its proof does not match the API token"
        );
    }

    #[test]
    fn encodes_path_segments() {
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
        assert_eq!(encode("audit.codebase"), "audit.codebase");
    }
}
