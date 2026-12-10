//! View tests for the Analytics tabs, against a `FakeKernel` serving the
//! contract fixtures.

use super::*;
use crate::kernel::Method;
use crate::kernel::api::analytics::{SessionStatus, StreamEvent};
use crate::kernel::fake::FakeKernel;
use crate::kernel::sse::SseEvent;
use crate::shell::Workspace;
use crate::testing;
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{SharedString, TestAppContext, WindowHandle};
use serde_json::{Value, json};
use std::sync::Arc;

macro_rules! fixture {
    ($name:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!(
            "../../../tests/fixtures/analytics/",
            $name,
            ".json"
        )))
        .unwrap()
    };
}

const SESSIONS: &str = "/api/sessions?limit=100";
const LIVE: &str = "/api/sessions?limit=200&status=active";

fn setup(cx: &mut TestAppContext) -> Arc<FakeKernel> {
    let fake = Arc::new(FakeKernel::new());
    testing::init(cx, fake.clone());
    fake
}

fn stub_overview(k: &FakeKernel) {
    k.on_get("/api/analytics", fixture!("overview"));
    k.on_get("/api/analytics/cost", fixture!("cost"));
    k.on_get(LIVE, fixture!("sessions"));
}

fn stub_sessions(k: &FakeKernel) {
    k.on_get(SESSIONS, fixture!("sessions"));
    k.on_get("/api/sessions/ses_example_a/tree", fixture!("tree"));
    k.on_get("/api/sessions/ses_example_a/prompts", fixture!("prompts"));
}

fn open(
    cx: &mut TestAppContext,
    tab: AnalyticsTab,
    session: Option<&str>,
) -> (WindowHandle<Root>, Entity<AnalyticsView>) {
    let session = session.map(str::to_string);
    let opened = testing::open_view(cx, move |window, cx| {
        AnalyticsView::new(tab, session, Nav::detached(), window, cx)
    });
    cx.run_until_parked();
    opened
}

fn open_workspace(cx: &mut TestAppContext, path: &str) -> (WindowHandle<Root>, Entity<Workspace>) {
    let route = Route::parse(path);
    let opened = testing::open_view(cx, move |window, cx| Workspace::new(route, window, cx));
    cx.run_until_parked();
    opened
}

fn render(cx: &mut TestAppContext, window: WindowHandle<Root>) {
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
        .unwrap();
}

macro_rules! body {
    ($cx:expr, $view:expr, $variant:ident) => {
        $cx.read(|cx| match $view.read(cx).body() {
            Body::$variant(e) => e.clone(),
            _ => panic!("expected the {} tab", stringify!($variant)),
        })
    };
}

fn named(event: &str, data: Value) -> SseEvent {
    SseEvent {
        id: Some("1".into()),
        event: event.into(),
        data: data.to_string(),
    }
}

fn gap() -> SseEvent {
    SseEvent {
        id: None,
        event: "replay_gap".into(),
        data: "{}".into(),
    }
}

fn started(id: &str) -> StreamEvent {
    StreamEvent::SessionStarted {
        session_id: id.into(),
        agent_name: "agent-new".into(),
        started_at: "2026-12-01T12:00:00Z".into(),
    }
}

fn ended(id: &str, status: &str) -> StreamEvent {
    StreamEvent::SessionEnded {
        session_id: id.into(),
        status: status.into(),
        ended_at: "2026-12-01T12:05:00Z".into(),
    }
}

fn gets(k: &FakeKernel, path: &str) -> usize {
    k.sent_to(Method::Get, path).len()
}

// ───────────────────────── Overview ─────────────────────────

#[gpui_kit::test]
fn overview_shows_kpis_and_cost_tables(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_overview(&k);
    let (window, view) = open(cx, AnalyticsTab::Overview, None);
    let tab = body!(cx, view, Overview);
    cx.read(|cx| {
        let t = tab.read(cx);
        let d = t.data.as_ref().expect("loaded");
        assert_eq!(d.live, 3);
        assert_eq!(d.overview.total_sessions, 4);
        assert_eq!(d.cost.by_agent.len(), 2);
        assert_eq!(t.error, None);
        // A local kernel has no sync-status route.
        assert_eq!(t.sync, None);
    });
    assert_eq!(gets(&k, "/api/analytics/sync-status"), 1);
    render(cx, window);
}

#[gpui_kit::test]
fn overview_with_no_synced_data_offers_sync_now(cx: &mut TestAppContext) {
    let k = setup(cx);
    k.on_get(
        "/api/analytics",
        json!({ "total_sessions": 0, "total_spans": 0, "total_cost_usd": 0.0 }),
    );
    k.on_get(
        "/api/analytics/cost",
        json!({ "by_model": [], "by_agent": [] }),
    );
    k.on_get(LIVE, json!([]));
    k.on_get(
        "/api/analytics/sync-status",
        json!({ "kernel_url_configured": true, "resources": [] }),
    );
    let (window, view) = open(cx, AnalyticsTab::Overview, None);
    let tab = body!(cx, view, Overview);
    cx.read(|cx| {
        let t = tab.read(cx);
        assert_eq!(t.data.as_ref().unwrap().live, 0);
        assert!(t.sync.as_ref().unwrap().resources.is_empty());
    });
    render(cx, window);
    cx.update_window(window.into(), |_, window, _| {
        assert!(window.try_find("sync-now").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn overview_error_shows_retry_then_keeps_last_good_data(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_overview(&k);
    k.fail(Method::Get, "/api/analytics", 500, "500: store locked");
    let (window, view) = open(cx, AnalyticsTab::Overview, None);
    let tab = body!(cx, view, Overview);
    cx.read(|cx| {
        let t = tab.read(cx);
        assert!(t.data.is_none());
        assert_eq!(t.error.as_deref(), Some("store locked"));
    });
    render(cx, window);
    cx.update_window(window.into(), |_, window, cx| window.click("retry", cx))
        .unwrap();
    // The retry fails again; then the kernel recovers. A refresh replaces
    // the pending load, so the retry has to finish first.
    cx.run_until_parked();
    k.on_get("/api/analytics", fixture!("overview"));
    cx.update(|cx| tab.update(cx, |t, cx| t.refresh(cx)));
    cx.run_until_parked();
    assert!(gets(&k, "/api/analytics") >= 3);
    cx.read(|cx| assert!(tab.read(cx).data.is_some()));

    k.fail(Method::Get, "/api/analytics/cost", 502, "");
    cx.update(|cx| tab.update(cx, |t, cx| t.refresh(cx)));
    cx.run_until_parked();
    cx.read(|cx| {
        let t = tab.read(cx);
        assert_eq!(t.data.as_ref().unwrap().live, 3);
        assert_eq!(t.error.as_deref(), Some("HTTP 502"));
    });
}

#[gpui_kit::test]
fn overview_live_count_follows_the_stream(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_overview(&k);
    let (_window, view) = open(cx, AnalyticsTab::Overview, None);
    let tab = body!(cx, view, Overview);
    cx.update(|cx| tab.update(cx, |t, cx| t.apply(Some(started("s-new")), cx)));
    cx.read(|cx| assert_eq!(tab.read(cx).data.as_ref().unwrap().live, 4));
    let before = gets(&k, "/api/analytics");
    cx.update(|cx| tab.update(cx, |t, cx| t.apply(Some(ended("s-new", "completed")), cx)));
    cx.run_until_parked();
    assert_eq!(gets(&k, "/api/analytics"), before + 1);
    cx.update(|cx| tab.update(cx, |t, cx| t.on_stream(gap(), cx)));
    cx.run_until_parked();
    assert_eq!(gets(&k, "/api/analytics"), before + 2);
}

#[gpui_kit::test]
fn kind_filter_narrows_every_rollup(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_overview(&k);
    k.on_get("/api/analytics?kind=internal", fixture!("overview"));
    k.on_get("/api/analytics/cost?kind=internal", fixture!("cost"));
    k.on_get(
        "/api/sessions?limit=200&status=active&kind=internal",
        json!([]),
    );
    let (_window, view) = open(cx, AnalyticsTab::Overview, None);
    cx.update(|cx| view.update(cx, |v, cx| v.set_kind(SessionKind::Internal, cx)));
    cx.run_until_parked();
    assert_eq!(gets(&k, "/api/analytics?kind=internal"), 1);
    let tab = body!(cx, view, Overview);
    cx.read(|cx| assert_eq!(tab.read(cx).data.as_ref().unwrap().live, 0));
    // With a filter, a started session refetches instead of counting.
    cx.update(|cx| tab.update(cx, |t, cx| t.apply(Some(started("s-new")), cx)));
    cx.run_until_parked();
    assert_eq!(gets(&k, "/api/analytics?kind=internal"), 2);
}

// ───────────────────────── Routes ─────────────────────────

#[gpui_kit::test]
fn clicking_a_tab_records_its_route(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_overview(&k);
    stub_sessions(&k);
    let (window, ws) = open_workspace(cx, "/analytics");
    render(cx, window);
    cx.update_window(window.into(), |_, window, cx| {
        window.within("analytics-tabs").click(1usize, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(
            ws.read(cx).route(),
            &Route::Analytics {
                tab: AnalyticsTab::Sessions,
                session_id: None
            }
        )
    });
    assert_eq!(gets(&k, SESSIONS), 1);
    cx.update_window(window.into(), |_, window, cx| {
        window.within("analytics-tabs").click(4usize, cx);
    })
    .unwrap();
    cx.read(|cx| {
        assert_eq!(
            ws.read(cx).route(),
            &Route::Analytics {
                tab: AnalyticsTab::Contributions,
                session_id: None
            }
        )
    });
}

#[gpui_kit::test]
fn clicking_a_session_records_its_route(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_sessions(&k);
    k.on_get("/api/sessions/ses_example_b/tree", fixture!("tree"));
    let (window, ws) = open_workspace(cx, "/analytics/sessions");
    render(cx, window);
    cx.update_window(window.into(), |_, window, cx| {
        window.click(SharedString::from("session-ses_example_b"), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(
            ws.read(cx).route(),
            &Route::Analytics {
                tab: AnalyticsTab::Sessions,
                session_id: Some("ses_example_b".into())
            }
        )
    });
    assert_eq!(gets(&k, "/api/sessions/ses_example_b/tree"), 1);
    render(cx, window);
    cx.update_window(window.into(), |_, window, cx| {
        window.click("session-detail-close", cx);
    })
    .unwrap();
    cx.read(|cx| {
        assert_eq!(
            ws.read(cx).route(),
            &Route::Analytics {
                tab: AnalyticsTab::Sessions,
                session_id: None
            }
        )
    });
}

#[gpui_kit::test]
fn a_route_selects_the_tab_and_session(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_sessions(&k);
    let (_window, view) = open(cx, AnalyticsTab::Sessions, Some("ses_example_a"));
    assert_eq!(cx.read(|cx| view.read(cx).tab()), AnalyticsTab::Sessions);
    let tab = body!(cx, view, Sessions);
    cx.read(|cx| {
        let t = tab.read(cx);
        assert_eq!(t.selected.as_deref(), Some("ses_example_a"));
        assert_eq!(t.summary().unwrap().agent_name, "agent-alpha");
    });
}

// ───────────────────────── Sessions ─────────────────────────

#[gpui_kit::test]
fn sessions_list_loads(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_sessions(&k);
    let (window, view) = open(cx, AnalyticsTab::Sessions, None);
    let tab = body!(cx, view, Sessions);
    cx.read(|cx| {
        let t = tab.read(cx);
        assert!(t.loaded);
        assert_eq!(t.sessions.len(), 3);
        assert!(t.sessions.iter().all(|s| s.status == SessionStatus::Active));
        assert!(t.detail.is_none());
    });
    render(cx, window);
    for mode in [
        SessionsMode::Timeline,
        SessionsMode::Heatmap,
        SessionsMode::List,
    ] {
        cx.update(|cx| tab.update(cx, |t, cx| t.set_mode(mode, cx)));
        render(cx, window);
    }
    // Switching renderings does not refetch.
    assert_eq!(gets(&k, SESSIONS), 1);
}

#[gpui_kit::test]
fn sessions_empty_and_error_states(cx: &mut TestAppContext) {
    let k = setup(cx);
    k.fail(Method::Get, SESSIONS, 500, "boom");
    let (window, view) = open(cx, AnalyticsTab::Sessions, None);
    let tab = body!(cx, view, Sessions);
    cx.read(|cx| {
        let t = tab.read(cx);
        assert!(!t.loaded);
        assert_eq!(t.error.as_deref(), Some("boom"));
    });
    render(cx, window);
    k.on_get(SESSIONS, json!([]));
    cx.update_window(window.into(), |_, window, cx| window.click("retry", cx))
        .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let t = tab.read(cx);
        assert!(t.loaded);
        assert!(t.sessions.is_empty());
        assert_eq!(t.error, None);
    });
    render(cx, window);
}

#[gpui_kit::test]
fn stream_events_feed_the_live_list(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_sessions(&k);
    let (_window, view) = open(cx, AnalyticsTab::Sessions, None);
    let tab = body!(cx, view, Sessions);
    let ev = named(
        "session.started",
        json!({ "type": "session_started", "session_id": "s-new", "agent_name": "agent-new", "started_at": "2026-12-01T12:00:00Z" }),
    );
    cx.update(|cx| tab.update(cx, |t, cx| t.on_stream(ev.clone(), cx)));
    cx.update(|cx| tab.update(cx, |t, cx| t.on_stream(ev, cx)));
    cx.read(|cx| {
        let t = tab.read(cx);
        assert_eq!(t.sessions.len(), 4);
        assert_eq!(t.sessions[0].id, "s-new");
        assert!(t.sessions[0].is_live());
    });
    cx.update(|cx| tab.update(cx, |t, cx| t.apply(ended("s-new", "failed"), cx)));
    cx.read(|cx| {
        let s = &tab.read(cx).sessions[0];
        assert_eq!(s.status, SessionStatus::Failed);
        assert!(!s.is_live());
    });
    assert_eq!(gets(&k, SESSIONS), 1);
}

#[gpui_kit::test]
fn replay_gap_refetches_the_list(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_sessions(&k);
    let (_window, view) = open(cx, AnalyticsTab::Sessions, None);
    let tab = body!(cx, view, Sessions);
    cx.update(|cx| tab.update(cx, |t, cx| t.on_stream(gap(), cx)));
    cx.run_until_parked();
    assert_eq!(gets(&k, SESSIONS), 2);
}

#[gpui_kit::test]
fn a_kind_filter_refetches_on_started_sessions(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_sessions(&k);
    k.on_get(
        "/api/sessions?limit=100&kind=external",
        fixture!("sessions"),
    );
    let (_window, view) = open(cx, AnalyticsTab::Sessions, None);
    cx.update(|cx| view.update(cx, |v, cx| v.set_kind(SessionKind::External, cx)));
    cx.run_until_parked();
    let tab = body!(cx, view, Sessions);
    cx.update(|cx| tab.update(cx, |t, cx| t.apply(started("s-new"), cx)));
    cx.run_until_parked();
    assert_eq!(gets(&k, "/api/sessions?limit=100&kind=external"), 2);
    cx.read(|cx| assert_eq!(tab.read(cx).sessions.len(), 3));
}

#[gpui_kit::test]
fn session_detail_loads_the_span_tree_and_prompts(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_sessions(&k);
    let (window, view) = open(cx, AnalyticsTab::Sessions, Some("ses_example_a"));
    let tab = body!(cx, view, Sessions);
    cx.read(|cx| {
        let d = tab.read(cx).detail.as_ref().unwrap();
        assert_eq!(d.rows.len(), 2);
        assert_eq!(d.rows[0].label, "llm.chat.completions");
        // Prompts load when their tab opens.
        assert!(d.prompts.is_none());
        // The session runs, so the pane follows its stream.
        assert!(d.stream.is_some());
    });
    render(cx, window);
    cx.update(|cx| tab.update(cx, |t, cx| t.set_detail_tab(DetailTab::Prompts, cx)));
    cx.run_until_parked();
    cx.read(|cx| {
        let d = tab.read(cx).detail.as_ref().unwrap();
        assert_eq!(d.prompts.as_ref().unwrap().len(), 2);
    });
    render(cx, window);
    cx.update(|cx| {
        tab.update(cx, |t, cx| {
            t.toggle_prompt("00000000-0000-4000-8000-000000000001", cx)
        })
    });
    cx.read(|cx| assert_eq!(tab.read(cx).detail.as_ref().unwrap().expanded.len(), 1));
    render(cx, window);

    // A span on the session's stream refetches the tree and the shown prompts.
    let span = named(
        "session.span",
        json!({ "type": "session_span", "session_id": "ses_example_a", "span_id": "x" }),
    );
    cx.update(|cx| tab.update(cx, |t, cx| t.on_detail_stream(span, cx)));
    cx.run_until_parked();
    assert_eq!(gets(&k, "/api/sessions/ses_example_a/tree"), 2);
    assert_eq!(gets(&k, "/api/sessions/ses_example_a/prompts"), 2);

    // The session ends: the pane stops following it.
    cx.update(|cx| tab.update(cx, |t, cx| t.apply(ended("ses_example_a", "completed"), cx)));
    cx.read(|cx| assert!(tab.read(cx).detail.as_ref().unwrap().stream.is_none()));
}

#[gpui_kit::test]
fn session_detail_error_and_empty_prompts(cx: &mut TestAppContext) {
    let k = setup(cx);
    k.on_get(SESSIONS, fixture!("sessions"));
    k.fail(
        Method::Get,
        "/api/sessions/ses_example_a/tree",
        404,
        "session ses_example_a not found",
    );
    k.on_get(
        "/api/sessions/ses_example_a/prompts",
        fixture!("prompts_empty"),
    );
    let (window, view) = open(cx, AnalyticsTab::Sessions, Some("ses_example_a"));
    let tab = body!(cx, view, Sessions);
    cx.read(|cx| {
        let d = tab.read(cx).detail.as_ref().unwrap();
        assert!(d.tree.is_none());
        assert_eq!(
            d.tree_error.as_deref(),
            Some("session ses_example_a not found")
        );
    });
    render(cx, window);
    cx.update(|cx| tab.update(cx, |t, cx| t.set_detail_tab(DetailTab::Prompts, cx)));
    cx.run_until_parked();
    cx.read(|cx| {
        let d = tab.read(cx).detail.as_ref().unwrap();
        assert!(d.prompts.as_ref().unwrap().is_empty());
    });
    render(cx, window);
}

#[gpui_kit::test]
fn a_session_outside_the_list_is_fetched_by_id(cx: &mut TestAppContext) {
    let k = setup(cx);
    k.on_get(SESSIONS, json!([]));
    k.on_get("/api/sessions/ses_example_a", fixture!("session"));
    k.on_get("/api/sessions/ses_example_a/tree", fixture!("tree"));
    let (window, view) = open(cx, AnalyticsTab::Sessions, Some("ses_example_a"));
    let tab = body!(cx, view, Sessions);
    assert_eq!(gets(&k, "/api/sessions/ses_example_a"), 1);
    cx.read(|cx| {
        let t = tab.read(cx);
        assert_eq!(t.summary().unwrap().id, "ses_example_a");
        assert!(t.detail.as_ref().unwrap().stream.is_some());
    });
    render(cx, window);
}

// ───────────────────────── Usage ─────────────────────────

fn stub_usage(k: &FakeKernel) {
    k.on_get("/api/analytics/cost", fixture!("cost"));
    k.on_get("/api/analytics/latency", fixture!("latency"));
    k.on_get("/api/analytics/spans", fixture!("spans"));
    k.on_get("/api/net/stats?since=24h", fixture!("net_stats"));
    k.on_get("/api/net/domains?since=24h&top=10", fixture!("net_domains"));
    k.on_get("/api/net/logs?since=24h&limit=20", fixture!("net_logs"));
}

#[gpui_kit::test]
fn usage_loads_rollups_and_an_empty_network_panel(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_usage(&k);
    let (window, view) = open(cx, AnalyticsTab::Usage, None);
    let tab = body!(cx, view, Usage);
    cx.read(|cx| {
        let t = tab.read(cx);
        let d = t.data.as_ref().unwrap();
        assert_eq!(d.latency.by_model.len(), 1);
        assert_eq!(d.spans.distribution[0].count, 17);
        assert!(t.net.as_ref().unwrap().is_empty());
    });
    render(cx, window);
}

#[gpui_kit::test]
fn usage_network_window_and_traffic(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_usage(&k);
    k.on_get(
        "/api/net/stats?since=1h",
        json!({ "total_requests": 4, "total_request_bytes": 2048, "total_response_bytes": 4096,
                "by_host": [["api.example.com", 4]], "by_status": [[200, 3], [502, 1]] }),
    );
    k.on_get(
        "/api/net/domains?since=1h&top=10",
        json!({ "domains": [{ "host": "api.example.com", "requests": 4, "request_bytes": 2048, "response_bytes": 4096 }] }),
    );
    k.on_get(
        "/api/net/logs?since=1h&limit=20",
        json!([{ "id": "r1", "timestamp": "2026-12-01T12:00:00Z", "method": "POST", "url": "https://api.example.com/v1/chat",
                 "host": "api.example.com", "status_code": 502, "request_size_bytes": 512, "response_size_bytes": 0,
                 "duration_ms": 31, "session_id": null }]),
    );
    let (window, view) = open(cx, AnalyticsTab::Usage, None);
    let tab = body!(cx, view, Usage);
    cx.update(|cx| tab.update(cx, |t, cx| t.set_net_window(NetWindow::Hour, cx)));
    cx.run_until_parked();
    cx.read(|cx| {
        let net = tab.read(cx).net.clone().unwrap();
        assert!(!net.is_empty());
        assert_eq!(net.recent[0].status_code, 502);
    });
    render(cx, window);
    // Rollups refetch when a session ends; the network panel does not.
    cx.update(|cx| {
        tab.update(cx, |t, cx| {
            t.on_stream(
                named(
                    "session.ended",
                    json!({ "type": "session_ended", "session_id": "s", "status": "completed" }),
                ),
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert_eq!(gets(&k, "/api/analytics/latency"), 2);
    assert_eq!(gets(&k, "/api/net/stats?since=1h"), 1);
}

#[gpui_kit::test]
fn usage_error_states(cx: &mut TestAppContext) {
    let k = setup(cx);
    stub_usage(&k);
    k.fail(Method::Get, "/api/analytics/latency", 500, "latency down");
    k.fail(Method::Get, "/api/net/stats?since=24h", 500, "proxy down");
    let (window, view) = open(cx, AnalyticsTab::Usage, None);
    let tab = body!(cx, view, Usage);
    cx.read(|cx| {
        let t = tab.read(cx);
        assert!(t.data.is_none());
        assert_eq!(t.error.as_deref(), Some("latency down"));
        assert_eq!(t.net_error.as_deref(), Some("proxy down"));
    });
    render(cx, window);
}

// ───────────────────────── Evals ─────────────────────────

#[gpui_kit::test]
fn evals_rules_and_score_lookup(cx: &mut TestAppContext) {
    let k = setup(cx);
    k.on_get(
        "/api/analytics/alerts",
        json!([{ "id": "r1", "name": "cost cap", "condition_type": "session_cost", "threshold": 5.0, "action": "warn", "enabled": true }]),
    );
    k.on_get("/api/analytics/scores?name=tests_pass", fixture!("score"));
    let (window, view) = open(cx, AnalyticsTab::Evals, None);
    let tab = body!(cx, view, Evals);
    cx.read(|cx| {
        let t = tab.read(cx);
        assert_eq!(t.rules.as_ref().unwrap().len(), 1);
        assert_eq!(t.lookup, Lookup::Idle);
    });
    render(cx, window);
    // An empty input submits nothing.
    cx.update(|cx| tab.update(cx, |t, cx| t.submit(cx)));
    assert_eq!(gets(&k, "/api/analytics/scores?name=tests_pass"), 0);
    cx.update(|cx| tab.update(cx, |t, cx| t.lookup("tests_pass".into(), cx)));
    cx.run_until_parked();
    cx.read(|cx| match &tab.read(cx).lookup {
        Lookup::Found(s) => assert_eq!(s.name, "tests_pass"),
        other => panic!("{other:?}"),
    });
    render(cx, window);
    cx.update(|cx| tab.update(cx, |t, cx| t.lookup("nope".into(), cx)));
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(matches!(&tab.read(cx).lookup, Lookup::Failed { name, .. } if name == "nope"))
    });
    render(cx, window);
}

#[gpui_kit::test]
fn evals_empty_and_error_rules(cx: &mut TestAppContext) {
    let k = setup(cx);
    k.fail(Method::Get, "/api/analytics/alerts", 500, "no store");
    let (window, view) = open(cx, AnalyticsTab::Evals, None);
    let tab = body!(cx, view, Evals);
    cx.read(|cx| assert_eq!(tab.read(cx).rules_error.as_deref(), Some("no store")));
    render(cx, window);
    k.on_get("/api/analytics/alerts", fixture!("alerts"));
    cx.update(|cx| tab.update(cx, |t, cx| t.on_stream(gap(), cx)));
    cx.run_until_parked();
    cx.read(|cx| {
        let t = tab.read(cx);
        assert!(t.rules.as_ref().unwrap().is_empty());
        assert_eq!(t.rules_error, None);
    });
    render(cx, window);
}

// ───────────────────────── Contributions ─────────────────────────

const CONTRIB: &str = "/api/contributions?repo=OpenHackersClub%2Fgctrl&limit=30&since=30d";

#[gpui_kit::test]
fn contributions_load_and_change_window(cx: &mut TestAppContext) {
    let k = setup(cx);
    k.on_get(CONTRIB, fixture!("contributions"));
    k.on_get(
        "/api/contributions?repo=OpenHackersClub%2Fgctrl&limit=30",
        json!({ "contributions": [] }),
    );
    let (window, view) = open(cx, AnalyticsTab::Contributions, None);
    let tab = body!(cx, view, Contributions);
    cx.read(|cx| {
        let t = tab.read(cx);
        assert_eq!(t.rows.as_ref().unwrap().len(), 2);
        assert!(!t.loading);
    });
    render(cx, window);
    cx.update(|cx| tab.update(cx, |t, cx| t.set_since(Since::All, cx)));
    cx.run_until_parked();
    cx.read(|cx| assert!(tab.read(cx).rows.as_ref().unwrap().is_empty()));
    render(cx, window);
}

#[gpui_kit::test]
fn contributions_error_keeps_rows(cx: &mut TestAppContext) {
    let k = setup(cx);
    k.fail(Method::Get, CONTRIB, 502, "gh: not logged in");
    let (window, view) = open(cx, AnalyticsTab::Contributions, None);
    let tab = body!(cx, view, Contributions);
    cx.read(|cx| {
        let t = tab.read(cx);
        assert!(t.rows.is_none());
        assert_eq!(t.error.as_deref(), Some("gh: not logged in"));
    });
    render(cx, window);
    k.on_get(CONTRIB, fixture!("contributions"));
    cx.update(|cx| tab.update(cx, |t, cx| t.refresh(cx)));
    cx.run_until_parked();
    k.fail(Method::Get, CONTRIB, 502, "rate limited");
    cx.update(|cx| tab.update(cx, |t, cx| t.refresh(cx)));
    cx.run_until_parked();
    cx.read(|cx| {
        let t = tab.read(cx);
        assert_eq!(t.rows.as_ref().unwrap().len(), 2);
        assert_eq!(t.error.as_deref(), Some("rate limited"));
    });
}

#[gpui_kit::test]
fn a_contribution_session_opens_the_sessions_tab(cx: &mut TestAppContext) {
    let k = setup(cx);
    k.on_get(CONTRIB, fixture!("contributions"));
    stub_sessions(&k);
    let (_window, view) = open(cx, AnalyticsTab::Contributions, None);
    let tab = body!(cx, view, Contributions);
    cx.update(|cx| tab.update(cx, |_, cx| cx.emit(OpenSession("ses_example_a".into()))));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| view.read(cx).tab()), AnalyticsTab::Sessions);
    let sessions = body!(cx, view, Sessions);
    cx.read(|cx| {
        let t = sessions.read(cx);
        assert_eq!(t.selected.as_deref(), Some("ses_example_a"));
        assert!(t.detail.as_ref().unwrap().tree.is_some());
    });
}
