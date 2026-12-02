//! Kernel API token: the daemon half of the contract.
//!
//! - **Token.** `GCTRL_API_TOKEN` when set; otherwise `<gctrl data dir>/api-token`,
//!   64 lowercase hex characters (32 random bytes), mode 0600. The daemon
//!   creates the file atomically at startup when it is missing and never
//!   rewrites it when present.
//! - **Check.** Every request carries `Authorization: Bearer <token>`. The
//!   comparison is constant-time. A missing or wrong token returns `401`,
//!   `{"error":"unauthorized"}` and `WWW-Authenticate: Bearer`.
//! - **Exempt on the kernel router:** `GET /health`, OTLP ingest `POST /v1/*`,
//!   CORS preflight `OPTIONS`, and `GET /api/auth/proof`. The LLM relay
//!   exempts nothing.
//! - **Proof.** `GET /api/auth/proof?nonce=<16–64 hex>` returns
//!   `{"proof": hex(HMAC-SHA256(key = token as ASCII, message = nonce))}`. A
//!   client that did not start the daemon verifies the proof before it sends
//!   the token, so a process squatting on the port never receives it.
//!
//! The client half (path, env override, reading) is `gctrl_core::api_token`.
//! Spec: vault/specs/implementation/shell/components.md § Authentication.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use axum::{
    extract::{Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

pub const PROOF_PATH: &str = "/api/auth/proof";

/// Length of a generated token: 32 random bytes as lowercase hex.
const FILE_TOKEN_LEN: usize = 64;
/// Floor for a `GCTRL_API_TOKEN` override, so a typo like `GCTRL_API_TOKEN=1`
/// cannot turn the check into a formality.
const MIN_ENV_TOKEN_LEN: usize = 32;
const NONCE_MIN: usize = 16;
const NONCE_MAX: usize = 64;

/// The daemon's API token. `Debug` never prints the value.
#[derive(Clone)]
pub struct ApiToken(Arc<str>);

impl std::fmt::Debug for ApiToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApiToken(<redacted>)")
    }
}

impl ApiToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Constant-time comparison. The length is not secret (every token the
    /// daemon issues is 64 characters), so a length mismatch returns early.
    pub fn matches(&self, candidate: &str) -> bool {
        let expected = self.0.as_bytes();
        let got = candidate.as_bytes();
        expected.len() == got.len() && bool::from(expected.ct_eq(got))
    }

    /// `hex(HMAC-SHA256(key = token as ASCII, message = nonce))`.
    pub fn proof(&self, nonce: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.0.as_bytes())
            .expect("HMAC accepts keys of any length");
        mac.update(nonce.as_bytes());
        to_hex(&mac.finalize().into_bytes())
    }
}

/// Where the daemon's token came from, for the startup log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
    Env,
    FileCreated,
    FileLoaded,
}

/// Resolve the daemon token: a non-empty `env_value` wins; otherwise load
/// `path`, creating it when missing.
pub fn resolve_server_token(
    env_value: Option<String>,
    path: &Path,
) -> Result<(ApiToken, TokenSource)> {
    if let Some(v) = env_value
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        if v.len() < MIN_ENV_TOKEN_LEN || !v.bytes().all(|b| b.is_ascii_graphic()) {
            bail!(
                "{} must be at least {MIN_ENV_TOKEN_LEN} printable ASCII characters with no spaces",
                gctrl_core::api_token::API_TOKEN_ENV
            );
        }
        return Ok((ApiToken(Arc::from(v)), TokenSource::Env));
    }
    let (token, created) = load_or_create(path)?;
    let source = if created {
        TokenSource::FileCreated
    } else {
        TokenSource::FileLoaded
    };
    Ok((ApiToken(Arc::from(token)), source))
}

/// Read the token at `path`, or create it when missing. Returns the token
/// and whether this call created the file.
///
/// Creation is atomic and never overwrites: the token is written and synced
/// to a private temp file in the same directory, then hard-linked into
/// place. A concurrent creator loses the link race with `AlreadyExists` and
/// reads the winner's token instead.
pub fn load_or_create(path: &Path) -> Result<(String, bool)> {
    if let Some(token) = read_existing(path)? {
        return Ok((token, false));
    }
    let dir = path
        .parent()
        .ok_or_else(|| anyhow!("token path {} has no parent directory", path.display()))?;
    create_private_dir(dir)?;

    let token = generate()?;
    let tmp = dir.join(format!(".api-token.{}.tmp", uuid::Uuid::new_v4()));
    let write = (|| -> std::io::Result<()> {
        let mut f = open_private_new(&tmp)?;
        f.write_all(token.as_bytes())?;
        f.sync_all()
    })();
    let linked = write.and_then(|()| std::fs::hard_link(&tmp, path));
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => {
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
            Ok((token, true))
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let token = read_existing(path)?
                .ok_or_else(|| anyhow!("{} vanished after a concurrent create", path.display()))?;
            Ok((token, false))
        }
        Err(e) => Err(e).with_context(|| format!("creating {}", path.display())),
    }
}

fn read_existing(path: &Path) -> Result<Option<String>> {
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let token = raw.trim();
    if token.len() != FILE_TOKEN_LEN
        || !token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        bail!(
            "{} does not hold a {FILE_TOKEN_LEN}-character lowercase hex token; \
             delete it and restart the kernel to create a new one",
            path.display()
        );
    }
    tighten_mode(path);
    Ok(Some(token.to_string()))
}

fn generate() -> Result<String> {
    let mut bytes = [0u8; FILE_TOKEN_LEN / 2];
    getrandom::getrandom(&mut bytes).map_err(|e| anyhow!("OS random source failed: {e}"))?;
    Ok(to_hex(&bytes))
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(unix)]
fn open_private_new(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_private_new(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))
}

/// An existing token file readable by group or others is narrowed to 0600.
/// The contents stay untouched.
#[cfg(unix)]
fn tighten_mode(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        tracing::warn!(path = %path.display(), mode = format!("{mode:o}"), "API token file was readable by other users; setting mode 0600");
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

#[cfg(not(unix))]
fn tighten_mode(_path: &Path) {}

/// Requests the kernel router serves without a token.
pub fn kernel_exempt(method: &Method, path: &str) -> bool {
    match *method {
        Method::OPTIONS => true,
        Method::GET | Method::HEAD => path == "/health" || path == PROOF_PATH,
        Method::POST => path.starts_with("/v1/"),
        _ => false,
    }
}

/// The LLM relay serves nothing without a token.
pub fn relay_exempt(_method: &Method, _path: &str) -> bool {
    false
}

#[derive(Clone)]
struct AuthState {
    token: ApiToken,
    exempt: fn(&Method, &str) -> bool,
}

/// Wrap `router` in the bearer check. `exempt` names the requests that pass
/// without a token.
pub fn require_token(router: Router, token: ApiToken, exempt: fn(&Method, &str) -> bool) -> Router {
    router.layer(middleware::from_fn_with_state(
        AuthState { token, exempt },
        check,
    ))
}

async fn check(State(auth): State<AuthState>, req: Request, next: Next) -> Response {
    if (auth.exempt)(req.method(), req.uri().path()) {
        return next.run(req).await;
    }
    match bearer(req.headers()) {
        Some(candidate) if auth.token.matches(candidate) => next.run(req).await,
        _ => unauthorized(),
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"))],
        Json(serde_json::json!({ "error": "unauthorized" })),
    )
        .into_response()
}

/// `GET /api/auth/proof` — merged into the kernel router before
/// [`require_token`] wraps it; [`kernel_exempt`] lets it through.
pub fn proof_router(token: ApiToken) -> Router {
    Router::new()
        .route(PROOF_PATH, get(proof_handler))
        .with_state(token)
}

fn is_valid_nonce(nonce: &str) -> bool {
    (NONCE_MIN..=NONCE_MAX).contains(&nonce.len()) && nonce.bytes().all(|b| b.is_ascii_hexdigit())
}

async fn proof_handler(
    State(token): State<ApiToken>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let Some(nonce) = params.get("nonce").filter(|n| is_valid_nonce(n)) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "nonce must be 16-64 hex characters" })),
        )
            .into_response();
    };
    (
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(serde_json::json!({ "proof": token.proof(nonce) })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, routing::post};
    use tower::ServiceExt;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn token() -> ApiToken {
        ApiToken(Arc::from(TOKEN))
    }

    fn kernel_app() -> Router {
        let inner = Router::new()
            .route("/health", get(|| async { "ok" }))
            .route("/v1/traces", post(|| async { "ingested" }))
            .route("/api/sessions", get(|| async { "sessions" }))
            .route("/api/schedules/{id}/run", post(|| async { "ran" }))
            .merge(proof_router(token()));
        require_token(inner, token(), kernel_exempt)
    }

    async fn send(app: Router, method: &str, uri: &str, auth: Option<&str>) -> Response {
        let mut b = Request::builder().method(method).uri(uri);
        if let Some(a) = auth {
            b = b.header(header::AUTHORIZATION, a);
        }
        app.oneshot(b.body(Body::empty()).unwrap()).await.unwrap()
    }

    async fn json(resp: Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn missing_token_is_401_with_bearer_challenge() {
        let resp = send(kernel_app(), "GET", "/api/sessions", None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            resp.headers().get(header::WWW_AUTHENTICATE).unwrap(),
            "Bearer"
        );
        assert_eq!(
            json(resp).await,
            serde_json::json!({ "error": "unauthorized" })
        );
    }

    #[tokio::test]
    async fn wrong_token_is_401() {
        let wrong = format!("Bearer {}", TOKEN.replace('0', "1"));
        for auth in [
            wrong.as_str(),
            "Bearer ",
            "Basic Zm9vOmJhcg==",
            TOKEN,
            "Bearer short",
        ] {
            let resp = send(kernel_app(), "GET", "/api/sessions", Some(auth)).await;
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{auth}");
        }
    }

    #[tokio::test]
    async fn right_token_passes() {
        for auth in [format!("Bearer {TOKEN}"), format!("bearer {TOKEN}")] {
            let resp = send(kernel_app(), "GET", "/api/sessions", Some(&auth)).await;
            assert_eq!(resp.status(), StatusCode::OK, "{auth}");
        }
    }

    #[tokio::test]
    async fn body_less_post_needs_the_token() {
        let resp = send(kernel_app(), "POST", "/api/schedules/x/run", None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let auth = format!("Bearer {TOKEN}");
        let resp = send(kernel_app(), "POST", "/api/schedules/x/run", Some(&auth)).await;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn exempt_routes_pass_without_token() {
        assert_eq!(
            send(kernel_app(), "GET", "/health", None).await.status(),
            StatusCode::OK
        );
        assert_eq!(
            send(kernel_app(), "POST", "/v1/traces", None)
                .await
                .status(),
            StatusCode::OK
        );
        let nonce = "00112233445566778899aabbccddeeff";
        let uri = format!("{PROOF_PATH}?nonce={nonce}");
        assert_eq!(
            send(kernel_app(), "GET", &uri, None).await.status(),
            StatusCode::OK
        );
        // OPTIONS reaches the router (405 here: no handler), not the 401.
        let resp = send(kernel_app(), "OPTIONS", "/api/sessions", None).await;
        assert_ne!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn exemptions_are_exact() {
        assert!(!kernel_exempt(&Method::POST, "/health"));
        assert!(!kernel_exempt(&Method::GET, "/v1/traces"));
        assert!(!kernel_exempt(&Method::GET, "/healthz"));
        assert!(!kernel_exempt(&Method::POST, PROOF_PATH));
        assert!(!kernel_exempt(&Method::DELETE, "/v1/traces"));
        assert!(!relay_exempt(&Method::POST, "/v1/chat/completions"));
        assert!(!relay_exempt(&Method::OPTIONS, "/v1/chat/completions"));
    }

    #[tokio::test]
    async fn relay_policy_requires_token_on_v1() {
        let inner = Router::new().route("/v1/chat/completions", post(|| async { "ok" }));
        let app = require_token(inner, token(), relay_exempt);
        let resp = send(app.clone(), "POST", "/v1/chat/completions", None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let auth = format!("Bearer {TOKEN}");
        let resp = send(app, "POST", "/v1/chat/completions", Some(&auth)).await;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn proof_is_hmac_sha256_of_nonce_keyed_by_token() {
        let nonce = "00112233445566778899aabbccddeeff";
        let resp = send(
            kernel_app(),
            "GET",
            &format!("{PROOF_PATH}?nonce={nonce}"),
            None,
        )
        .await;
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        let body = json(resp).await;
        let proof = body["proof"].as_str().unwrap();
        assert_eq!(proof, token().proof(nonce));
        assert_eq!(proof.len(), 64);
        assert_ne!(proof, ApiToken(Arc::from("f".repeat(64))).proof(nonce));
        // RFC 4231 test case 2: key "Jefe", data "what do ya want for nothing?".
        let jefe = ApiToken(Arc::from("Jefe"));
        assert_eq!(
            jefe.proof("what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[tokio::test]
    async fn proof_rejects_malformed_nonce() {
        for q in [
            "",
            "?nonce=",
            "?nonce=abc",
            "?nonce=zz112233445566778899",
            &format!("?nonce={}", "a".repeat(65)),
        ] {
            let resp = send(kernel_app(), "GET", &format!("{PROOF_PATH}{q}"), None).await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{q}");
        }
    }

    #[test]
    fn matches_is_exact() {
        let t = token();
        assert!(t.matches(TOKEN));
        assert!(!t.matches(&TOKEN[..63]));
        assert!(!t.matches(&format!("{TOKEN}0")));
        assert!(!t.matches(""));
        assert!(!format!("{t:?}").contains(TOKEN));
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn creates_token_file_0600_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data/gctrl/api-token");
        let (first, created) = load_or_create(&path).unwrap();
        assert!(created);
        assert_eq!(first.len(), 64);
        assert!(first
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
        #[cfg(unix)]
        {
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
        }
        let (second, created) = load_or_create(&path).unwrap();
        assert!(!created);
        assert_eq!(first, second);
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn existing_token_is_never_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api-token");
        std::fs::write(&path, format!("{TOKEN}\n")).unwrap();
        let (got, created) = load_or_create(&path).unwrap();
        assert!(!created);
        assert_eq!(got, TOKEN);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{TOKEN}\n")
        );
    }

    #[cfg(unix)]
    #[test]
    fn loose_mode_is_narrowed_to_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api-token");
        std::fs::write(&path, TOKEN).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        load_or_create(&path).unwrap();
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn malformed_token_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api-token");
        std::fs::write(&path, "not-a-token").unwrap();
        assert!(load_or_create(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not-a-token");
    }

    #[test]
    fn env_override_wins_and_is_validated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api-token");
        let env = "x".repeat(MIN_ENV_TOKEN_LEN);
        let (t, src) = resolve_server_token(Some(env.clone()), &path).unwrap();
        assert_eq!(src, TokenSource::Env);
        assert_eq!(t.as_str(), env);
        assert!(!path.exists(), "env override leaves the file alone");

        assert!(resolve_server_token(Some("short".into()), &path).is_err());
        assert!(resolve_server_token(Some(format!("{env} with space")), &path).is_err());

        let (_, src) = resolve_server_token(Some("  ".into()), &path).unwrap();
        assert_eq!(src, TokenSource::FileCreated);
    }
}
