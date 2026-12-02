//! Integration tests for `/api/vault/*` routes.
//!
//! Covers: register a mount → list it → write a page → read it back →
//! reject path-traversal → delete the mount.

use axum::body::Body;
use gctrl_core::NetConfig;
use gctrl_otel::create_router_full;
use gctrl_storage::{DuckDbStore, SqliteStore};
use http::Request;
use http_body_util::BodyExt;
use std::sync::Arc;
use tempfile::TempDir;
use tower::ServiceExt;

fn router() -> axum::Router {
    let store = Arc::new(DuckDbStore::open(":memory:").unwrap());
    let sqlite = Arc::new(SqliteStore::open(":memory:").unwrap());
    create_router_full(store, sqlite, None, Arc::new(NetConfig::default()))
}

async fn post_json(app: &axum::Router, uri: &str, body: serde_json::Value) -> (u16, String) {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_string(&body).unwrap()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn get_url(app: &axum::Router, uri: &str) -> (u16, String) {
    let req = Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn delete_url(app: &axum::Router, uri: &str) -> u16 {
    let req = Request::builder()
        .method("DELETE")
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(req).await.unwrap().status().as_u16()
}

#[tokio::test]
async fn mount_lifecycle_create_list_delete() {
    let app = router();
    let dir = TempDir::new().unwrap();

    let (status, body) = post_json(
        &app,
        "/api/vault/mounts",
        serde_json::json!({
            "name": "personal",
            "root_path": dir.path().to_string_lossy(),
            "kind": "workspace",
        }),
    )
    .await;
    assert_eq!(status, 201, "create returned: {body}");

    let (status, body) = get_url(&app, "/api/vault/mounts").await;
    assert_eq!(status, 200);
    let mounts: serde_json::Value = serde_json::from_str(&body).unwrap();
    let arr = mounts.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["name"], "personal");
    assert_eq!(arr[0]["kind"], "workspace");

    assert_eq!(delete_url(&app, "/api/vault/mounts/personal").await, 204);

    let (_, body) = get_url(&app, "/api/vault/mounts").await;
    let mounts: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(mounts.as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn create_mount_with_duplicate_name_conflicts() {
    let app = router();
    let dir = TempDir::new().unwrap();
    let body = serde_json::json!({
        "name": "kb",
        "root_path": dir.path().to_string_lossy(),
    });
    let (s1, _) = post_json(&app, "/api/vault/mounts", body.clone()).await;
    let (s2, _) = post_json(&app, "/api/vault/mounts", body).await;
    assert_eq!(s1, 201);
    assert_eq!(s2, 409);
}

#[tokio::test]
async fn vault_page_put_then_get_round_trips_content() {
    let app = router();
    let dir = TempDir::new().unwrap();

    let (status, _) = post_json(
        &app,
        "/api/vault/mounts",
        serde_json::json!({"name": "kb", "root_path": dir.path().to_string_lossy()}),
    )
    .await;
    assert_eq!(status, 201);

    let (status, body) = post_json(
        &app,
        "/api/vault/page",
        serde_json::json!({
            "mount": "kb",
            "path": "notes/hello.md",
            "content": "# hello\nworld\n",
        }),
    )
    .await;
    assert_eq!(status, 200, "put returned: {body}");
    let written: serde_json::Value = serde_json::from_str(&body).unwrap();
    let put_hash = written["content_hash"].as_str().unwrap().to_string();
    assert_eq!(put_hash.len(), 64);

    let (status, body) = get_url(&app, "/api/vault/page?mount=kb&path=notes/hello.md").await;
    assert_eq!(status, 200);
    let read: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(read["content"], "# hello\nworld\n");
    assert_eq!(read["content_hash"].as_str().unwrap(), put_hash);
}

#[tokio::test]
async fn vault_page_get_returns_404_for_unknown_mount() {
    let app = router();
    let (status, _) = get_url(&app, "/api/vault/page?mount=nope&path=x.md").await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn vault_page_get_returns_404_when_file_missing() {
    let app = router();
    let dir = TempDir::new().unwrap();
    post_json(
        &app,
        "/api/vault/mounts",
        serde_json::json!({"name": "kb", "root_path": dir.path().to_string_lossy()}),
    )
    .await;
    let (status, _) = get_url(&app, "/api/vault/page?mount=kb&path=missing.md").await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn vault_page_rejects_path_traversal() {
    let app = router();
    let dir = TempDir::new().unwrap();
    post_json(
        &app,
        "/api/vault/mounts",
        serde_json::json!({"name": "kb", "root_path": dir.path().to_string_lossy()}),
    )
    .await;

    let (status, body) = post_json(
        &app,
        "/api/vault/page",
        serde_json::json!({
            "mount": "kb",
            "path": "../escape.md",
            "content": "x",
        }),
    )
    .await;
    assert_eq!(status, 400, "got: {body}");
    assert!(body.contains(".."));

    let (status, body) = post_json(
        &app,
        "/api/vault/page",
        serde_json::json!({
            "mount": "kb",
            "path": "/etc/passwd",
            "content": "x",
        }),
    )
    .await;
    assert_eq!(status, 400, "got: {body}");
}

async fn create_mount(app: &axum::Router, name: &str, root: &str) -> (u16, String) {
    post_json(
        app,
        "/api/vault/mounts",
        serde_json::json!({ "name": name, "root_path": root }),
    )
    .await
}

#[tokio::test]
async fn create_mount_refuses_unsafe_roots_and_names() {
    let app = router();
    let dir = TempDir::new().unwrap();
    let ok_root = dir.path().to_string_lossy().into_owned();

    let mut bad_roots = vec![
        "/".to_string(),
        "/etc".to_string(),
        "relative/vault".to_string(),
        dir.path().join("missing").to_string_lossy().into_owned(),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        let home = std::path::PathBuf::from(home);
        bad_roots.push(home.to_string_lossy().into_owned());
        if home.join(".ssh").is_dir() {
            bad_roots.push(home.join(".ssh").to_string_lossy().into_owned());
        }
        if home.join("Library/LaunchAgents").is_dir() {
            bad_roots.push(
                home.join("Library/LaunchAgents")
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    for (i, root) in bad_roots.iter().enumerate() {
        let (status, body) = create_mount(&app, &format!("bad{i}"), root).await;
        assert_eq!(status, 400, "root {root} returned {status}: {body}");
    }
    for name in ["../..", "a/b", ".hidden", ""] {
        let (status, body) = create_mount(&app, name, &ok_root).await;
        assert_eq!(status, 400, "name {name:?} returned {status}: {body}");
    }
    let (_, body) = get_url(&app, "/api/vault/mounts").await;
    assert_eq!(body.trim(), "[]");
}

#[tokio::test]
async fn vault_page_refuses_non_markdown_hidden_and_agent_files() {
    let app = router();
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("notes.txt"), "secret").unwrap();
    std::fs::create_dir_all(dir.path().join(".claude/agents")).unwrap();
    std::fs::write(dir.path().join(".claude/agents/x.md"), "x").unwrap();
    let (status, _) = create_mount(&app, "kb", &dir.path().to_string_lossy()).await;
    assert_eq!(status, 201);

    for path in ["notes.txt", ".claude/agents/x.md", "a/.git/x.md"] {
        let (status, body) = get_url(&app, &format!("/api/vault/page?mount=kb&path={path}")).await;
        assert_eq!(status, 400, "read {path} returned {status}: {body}");
    }
    for path in [
        "evil.plist",
        ".zshrc.md",
        "CLAUDE.md",
        "sub/AGENTS.md",
        ".claude/agents/y.md",
    ] {
        let (status, body) = post_json(
            &app,
            "/api/vault/page",
            serde_json::json!({ "mount": "kb", "path": path, "content": "x" }),
        )
        .await;
        assert_eq!(status, 400, "write {path} returned {status}: {body}");
        assert!(!dir.path().join(path).exists(), "{path} was written");
    }
    assert!(!dir.path().join(".claude/agents/y.md").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn vault_page_refuses_symlink_escape() {
    let app = router();
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("secret.md"), "secret").unwrap();
    let vault = TempDir::new().unwrap();
    std::os::unix::fs::symlink(outside.path(), vault.path().join("out")).unwrap();
    let (status, _) = create_mount(&app, "kb", &vault.path().to_string_lossy()).await;
    assert_eq!(status, 201);

    let (status, body) = get_url(&app, "/api/vault/page?mount=kb&path=out/secret.md").await;
    assert_eq!(status, 400, "got {status}: {body}");
    assert!(!body.contains("secret\""), "{body}");
    let (status, _) = post_json(
        &app,
        "/api/vault/page",
        serde_json::json!({ "mount": "kb", "path": "out/planted.md", "content": "x" }),
    )
    .await;
    assert_eq!(status, 400);
    assert!(!outside.path().join("planted.md").exists());
}

#[tokio::test]
async fn board_export_and_import_stay_inside_vault_mounts() {
    let app = router();
    let vault = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let (status, _) = create_mount(&app, "kb", &vault.path().to_string_lossy()).await;
    assert_eq!(status, 201);

    let inside = vault.path().join("export");
    let (status, body) = post_json(
        &app,
        "/api/board/export",
        serde_json::json!({ "path": inside.to_string_lossy() }),
    )
    .await;
    assert_eq!(status, 200, "export inside the mount: {body}");
    let (status, body) = post_json(
        &app,
        "/api/board/import",
        serde_json::json!({ "path": inside.to_string_lossy() }),
    )
    .await;
    assert_eq!(status, 200, "import inside the mount: {body}");

    for path in [
        outside.path().to_string_lossy().into_owned(),
        vault
            .path()
            .join(".claude/agents")
            .to_string_lossy()
            .into_owned(),
        vault
            .path()
            .join("missing/../../x")
            .to_string_lossy()
            .into_owned(),
        "relative/dir".to_string(),
    ] {
        let (status, body) = post_json(
            &app,
            "/api/board/export",
            serde_json::json!({ "path": path }),
        )
        .await;
        assert_eq!(status, 403, "export to {path} returned {status}: {body}");
        let (status, body) = post_json(
            &app,
            "/api/board/import",
            serde_json::json!({ "path": path }),
        )
        .await;
        assert_eq!(status, 403, "import from {path} returned {status}: {body}");
    }
    assert!(!vault.path().join(".claude").exists());
}

#[tokio::test]
async fn rss_poll_refuses_outside_vault_and_non_public_feeds() {
    let app = router();
    let vault = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let (status, _) = create_mount(&app, "kb", &vault.path().to_string_lossy()).await;
    assert_eq!(status, 201);

    let (status, body) = post_json(
        &app,
        "/api/rss/poll",
        serde_json::json!({
            "feed_url": "https://example.com/feed.xml",
            "vault_dir": outside.path().to_string_lossy(),
        }),
    )
    .await;
    assert_eq!(status, 403, "{body}");

    for feed in [
        "file:///etc/passwd",
        "http://127.0.0.1:4318/api/schedules",
        "http://169.254.169.254/latest/meta-data/",
        "http://localhost:4318/health",
    ] {
        let (status, body) = post_json(
            &app,
            "/api/rss/poll",
            serde_json::json!({ "feed_url": feed, "vault_dir": vault.path().to_string_lossy() }),
        )
        .await;
        assert!(
            status == 403 || status == 502,
            "{feed} returned {status}: {body}"
        );
        assert!(!body.contains("\"ok\":true"), "{body}");
    }
}
