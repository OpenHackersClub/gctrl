//! In-memory kernel for tests: canned responses by method and path, and a
//! log of every request sent.

use super::auth;
use super::client::{
    KernelClient, KernelError, KernelResult, Method, RawBody, Request, StreamBody,
};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
pub struct FakeKernel {
    routes: Mutex<HashMap<(Method, String), KernelResult<serde_json::Value>>>,
    streams: Mutex<HashMap<String, String>>,
    bytes: Mutex<HashMap<String, KernelResult<RawBody>>>,
    sent: Mutex<Vec<Request>>,
    /// The token `GET /api/auth/proof` proves; no proof route when `None`.
    proves: Mutex<Option<String>>,
}

impl FakeKernel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Answer `method path` with `body`. The path includes the query string.
    pub fn on(&self, method: Method, path: &str, body: serde_json::Value) -> &Self {
        self.routes
            .lock()
            .unwrap()
            .insert((method, path.to_string()), Ok(body));
        self
    }

    pub fn on_get(&self, path: &str, body: serde_json::Value) -> &Self {
        self.on(Method::Get, path, body)
    }

    pub fn on_post(&self, path: &str, body: serde_json::Value) -> &Self {
        self.on(Method::Post, path, body)
    }

    /// Answer `method path` with an HTTP error.
    pub fn fail(&self, method: Method, path: &str, status: u16, body: &str) -> &Self {
        self.routes.lock().unwrap().insert(
            (method, path.to_string()),
            Err(KernelError::Status {
                status,
                body: body.to_string(),
            }),
        );
        self
    }

    /// Answer `GET /api/auth/proof?nonce=…` with the proof for `token`.
    /// Without this the route is missing (HTTP 404), like a kernel that
    /// predates the token.
    pub fn prove_with(&self, token: &str) -> &Self {
        *self.proves.lock().unwrap() = Some(token.to_string());
        self
    }

    /// Answer `GET path` with a file of `content_type`.
    pub fn on_bytes(&self, path: &str, content_type: &str, bytes: Vec<u8>) -> &Self {
        self.bytes.lock().unwrap().insert(
            path.to_string(),
            Ok(RawBody {
                content_type: content_type.to_string(),
                bytes,
            }),
        );
        self
    }

    /// Answer `GET path` for a file with an HTTP error.
    pub fn fail_bytes(&self, path: &str, status: u16, body: &str) -> &Self {
        self.bytes.lock().unwrap().insert(
            path.to_string(),
            Err(KernelError::Status {
                status,
                body: body.to_string(),
            }),
        );
        self
    }

    /// Serve `text` (raw SSE) for a stream path.
    pub fn on_stream(&self, path: &str, text: &str) -> &Self {
        self.streams
            .lock()
            .unwrap()
            .insert(path.to_string(), text.to_string());
        self
    }

    /// Every request sent so far, oldest first.
    pub fn sent(&self) -> Vec<Request> {
        self.sent.lock().unwrap().clone()
    }

    /// Requests sent with `method` to `path`.
    pub fn sent_to(&self, method: Method, path: &str) -> Vec<Request> {
        self.sent()
            .into_iter()
            .filter(|r| r.method == method && r.path == path)
            .collect()
    }
}

impl KernelClient for FakeKernel {
    fn send(&self, req: Request) -> KernelResult<serde_json::Value> {
        self.sent.lock().unwrap().push(req.clone());
        let nonce = req
            .path
            .strip_prefix(auth::PROOF_PATH)
            .and_then(|q| q.strip_prefix("?nonce="));
        if let (Method::Get, Some(nonce), Some(token)) =
            (req.method, nonce, self.proves.lock().unwrap().as_deref())
        {
            return Ok(serde_json::json!({ "proof": auth::proof(token, nonce) }));
        }
        self.routes
            .lock()
            .unwrap()
            .get(&(req.method, req.path.clone()))
            .cloned()
            .unwrap_or_else(|| {
                Err(KernelError::Status {
                    status: 404,
                    body: format!("FakeKernel has no route for {:?} {}", req.method, req.path),
                })
            })
    }

    fn send_bytes(&self, req: Request) -> KernelResult<RawBody> {
        self.sent.lock().unwrap().push(req.clone());
        self.bytes
            .lock()
            .unwrap()
            .get(&req.path)
            .cloned()
            .unwrap_or_else(|| {
                Err(KernelError::Status {
                    status: 404,
                    body: format!("FakeKernel has no file for {}", req.path),
                })
            })
    }

    fn stream(&self, path: &str, _last_event_id: Option<&str>) -> KernelResult<StreamBody> {
        match self.streams.lock().unwrap().get(path) {
            Some(text) => Ok(Box::new(std::io::Cursor::new(text.clone().into_bytes()))),
            None => Err(KernelError::Unreachable(format!("no stream for {path}"))),
        }
    }
}
