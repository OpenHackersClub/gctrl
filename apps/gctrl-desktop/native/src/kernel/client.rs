//! Transport to the kernel HTTP API. Rules: desktop-gpui.md § Kernel Client.
//!
//! [`KernelClient`] is the one boundary between the app and kernel state.
//! Views call the typed functions in [`super::api`], which build a
//! [`Request`] and send it through the trait; tests inject
//! [`super::fake::FakeKernel`].

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::BufRead;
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
}

impl Request {
    fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            body: None,
            timeout: READ_TIMEOUT,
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
}

#[derive(Debug, Clone, PartialEq)]
pub enum KernelError {
    /// No answer: connection refused, reset, or timed out.
    Unreachable(String),
    /// The kernel answered with a status outside 2xx.
    Status { status: u16, body: String },
    /// The body did not decode into the expected type.
    Decode(String),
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

/// A line-oriented body for SSE.
pub type StreamBody = Box<dyn BufRead + Send>;

pub trait KernelClient: Send + Sync + 'static {
    /// Send one request and return the decoded JSON body (`Null` when empty).
    fn send(&self, req: Request) -> KernelResult<serde_json::Value>;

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

/// The kernel over loopback HTTP.
pub struct HttpKernel {
    base: String,
    agent: ureq::Agent,
}

impl HttpKernel {
    pub fn new(base: impl Into<String>) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            base: base.into().trim_end_matches('/').to_string(),
            agent,
        }
    }

    /// `GCTRL_KERNEL_URL` overrides the base URL in dev builds only.
    pub fn from_env() -> Self {
        let base = if cfg!(debug_assertions) {
            std::env::var("GCTRL_KERNEL_URL").unwrap_or_else(|_| DEFAULT_BASE_URL.to_string())
        } else {
            DEFAULT_BASE_URL.to_string()
        };
        Self::new(base)
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }
}

fn unreachable(e: ureq::Error) -> KernelError {
    KernelError::Unreachable(e.to_string())
}

impl KernelClient for HttpKernel {
    fn send(&self, req: Request) -> KernelResult<serde_json::Value> {
        let url = self.url(&req.path);
        let timeout = Some(req.timeout);
        let body = req.body.unwrap_or(serde_json::Value::Null);
        let result = match req.method {
            Method::Get => self
                .agent
                .get(&url)
                .config()
                .timeout_global(timeout)
                .build()
                .call(),
            Method::Delete => self
                .agent
                .delete(&url)
                .config()
                .timeout_global(timeout)
                .build()
                .call(),
            Method::Post => self
                .agent
                .post(&url)
                .config()
                .timeout_global(timeout)
                .build()
                .send_json(&body),
            Method::Put => self
                .agent
                .put(&url)
                .config()
                .timeout_global(timeout)
                .build()
                .send_json(&body),
            Method::Patch => self
                .agent
                .patch(&url)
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

    fn stream(&self, path: &str, last_event_id: Option<&str>) -> KernelResult<StreamBody> {
        let mut req = self
            .agent
            .get(&self.url(path))
            .header("accept", "text/event-stream");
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

    #[test]
    fn encodes_path_segments() {
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
        assert_eq!(encode("audit.codebase"), "audit.codebase");
    }
}
