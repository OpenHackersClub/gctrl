//! Origin policy for the kernel HTTP API and the LLM relay.
//!
//! A browser page on another origin that fetches
//! `http://127.0.0.1:4318/api/...` makes a cross-origin request. The board
//! SPA's dev server proxies `/api/*` to the kernel, and native clients (the
//! desktop app, the shell, hooks) send no `Origin`, so CORS does not apply to
//! them.
//!
//! Allowed origins, any port:
//!   - `http://localhost` and `https://localhost`
//!   - `http://127.0.0.1` and `https://127.0.0.1`
//!   - `http://[::1]` and `https://[::1]`
//!
//! Every other origin is refused, including `null` (sandboxed iframes and
//! `file://` documents), `file://` and custom schemes such as `app://`. On the
//! kernel router a preflight from a refused origin gets `403`; a simple
//! request gets no `Access-Control-Allow-Origin`, so the browser withholds
//! the response, and the bearer token check rejects it anyway. The LLM relay
//! has no CORS support and refuses any request that carries a refused
//! `Origin`.

use std::time::Duration;

use axum::{
    extract::Request,
    http::{header, HeaderName, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::Response,
    Router,
};
use tower_http::cors::{AllowOrigin, CorsLayer};

/// Kernel router: CORS for loopback origins, `403` for preflights from any
/// other origin.
pub fn apply(router: Router) -> Router {
    router
        .layer(layer())
        .layer(middleware::from_fn(refuse_foreign_preflight))
}

/// LLM relay: `403` for any request that carries a non-loopback `Origin`.
pub fn refuse_foreign_origins(router: Router) -> Router {
    router.layer(middleware::from_fn(refuse_foreign_origin))
}

fn layer() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin, _| {
            is_allowed_origin(origin)
        }))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::PATCH,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            header::ACCEPT,
            HeaderName::from_static("x-session-id"),
            HeaderName::from_static("x-service-name"),
        ])
        .max_age(Duration::from_secs(600))
}

async fn refuse_foreign_preflight(req: Request, next: Next) -> Result<Response, StatusCode> {
    if req.method() == Method::OPTIONS && has_foreign_origin(&req) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(next.run(req).await)
}

async fn refuse_foreign_origin(req: Request, next: Next) -> Result<Response, StatusCode> {
    if has_foreign_origin(&req) {
        tracing::warn!(origin = ?req.headers().get(header::ORIGIN), "LLM relay: refused request from a non-loopback Origin");
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(next.run(req).await)
}

fn has_foreign_origin(req: &Request) -> bool {
    req.headers()
        .get(header::ORIGIN)
        .is_some_and(|o| !is_allowed_origin(o))
}

fn is_allowed_origin(origin: &HeaderValue) -> bool {
    origin.to_str().is_ok_and(is_loopback_http)
}

/// `http(s)://<loopback host>[:<port>]` and nothing else: no path, no
/// userinfo, a numeric port.
fn is_loopback_http(origin: &str) -> bool {
    let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    let (host, port) = if let Some(after) = rest.strip_prefix("[::1]") {
        ("[::1]", after)
    } else {
        match rest.split_once(':') {
            Some((h, p)) => (h, p),
            None => (rest, ""),
        }
    };
    let port = port.strip_prefix(':').unwrap_or(port);
    let port_ok = port.is_empty() || (port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit()));
    port_ok && matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, routing::get};
    use tower::ServiceExt;

    fn header(s: &str) -> HeaderValue {
        HeaderValue::from_str(s).unwrap()
    }

    #[test]
    fn allows_loopback_http() {
        for o in [
            "http://localhost",
            "http://localhost:4200",
            "http://127.0.0.1:4318",
            "https://localhost:5173",
            "http://[::1]",
            "http://[::1]:4318",
            "https://127.0.0.1",
        ] {
            assert!(is_allowed_origin(&header(o)), "{o}");
        }
    }

    #[test]
    fn refuses_null_file_and_custom_schemes() {
        for o in [
            "null",
            "file://",
            "file:///Users/me/index.html",
            "app://gctrl-board.local",
        ] {
            assert!(!is_allowed_origin(&header(o)), "{o}");
        }
    }

    #[test]
    fn refuses_public_and_lookalike_origins() {
        for o in [
            "http://attacker.example.com",
            "https://example.com:4318",
            "http://127.0.0.1.evil.com",
            "http://localhost.evil.com:80",
            "http://localhost:80@evil.com",
            "http://localhost:abc",
            "http://[::1]evil",
            "http://localhost/path",
            "ws://localhost:4318",
        ] {
            assert!(!is_allowed_origin(&header(o)), "{o}");
        }
    }

    fn kernel() -> Router {
        apply(Router::new().route("/api/x", get(|| async { "x" })))
    }

    async fn preflight(app: Router, origin: &str) -> Response {
        app.oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/api/x")
                .header(header::ORIGIN, origin)
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn null_origin_preflight_is_refused() {
        let resp = preflight(kernel(), "null").await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert!(resp
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none());
    }

    #[tokio::test]
    async fn loopback_preflight_is_answered() {
        let resp = preflight(kernel(), "http://localhost:4200").await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .unwrap(),
            "http://localhost:4200"
        );
    }

    #[tokio::test]
    async fn relay_refuses_foreign_origin_and_allows_none() {
        let relay = refuse_foreign_origins(Router::new().route("/v1/x", get(|| async { "x" })));
        let req = |origin: Option<&str>| {
            let mut b = Request::builder().uri("/v1/x");
            if let Some(o) = origin {
                b = b.header(header::ORIGIN, o);
            }
            b.body(Body::empty()).unwrap()
        };
        let status = |r: Response| r.status();
        assert_eq!(
            status(relay.clone().oneshot(req(Some("null"))).await.unwrap()),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status(
                relay
                    .clone()
                    .oneshot(req(Some("https://evil.example")))
                    .await
                    .unwrap()
            ),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status(
                relay
                    .clone()
                    .oneshot(req(Some("http://127.0.0.1:4200")))
                    .await
                    .unwrap()
            ),
            StatusCode::OK
        );
        assert_eq!(
            status(relay.oneshot(req(None)).await.unwrap()),
            StatusCode::OK
        );
    }
}
