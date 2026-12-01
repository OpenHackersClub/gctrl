//! View tests for the Schedule page: states, actions and routing against a
//! `FakeKernel`, with a fixed clock so sparkline requests have stable paths.

use super::*;
use crate::kernel::Method;
use crate::kernel::fake::FakeKernel;
use crate::shell::{Route, Workspace};
use crate::testing;
use crate::ui::time;
use gpui_kit::base::Root;
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle};
use serde_json::{Value, json};
use std::sync::Arc;

const NOW: &str = "2026-12-01T12:00:00Z";

fn fixed_now() -> DateTime<Utc> {
    time::parse(NOW).unwrap()
}

fn routine(name: &str, enabled: bool, health: &str) -> Value {
    json!({
        "id": format!("id-{name}"),
        "name": name,
        "cron": "0 3 * * *",
        "target_kind": "http",
        "target_url": "http://127.0.0.1:4318/api/example",
        "target_method": "POST",
        "body_json": null,
        "headers_json": null,
        "command": null,
        "cwd": null,
        "env_keys": null,
        "timeout_secs": 60,
        "enabled": enabled,
        "next_run_at": "2026-12-02T03:00:00Z",
        "last_run_at": "2026-12-01T03:00:00Z",
        "last_status": 200,
        "last_response": null,
        "last_error": null,
        "run_count": 12,
        "failure_count": 2,
        "app_id": null,
        "created_at": "2026-11-01T00:00:00Z",
        "updated_at": "2026-12-01T03:00:00Z",
        "health": health,
    })
}

fn summary(total: i64, success: i64, failure: i64) -> Value {
    json!({
        "total": total,
        "by_health": {"green": total, "amber": 0, "red": 0, "pending": 0, "paused": 0},
        "runs_last_24h": {"success": success, "failure": failure},
    })
}

fn run(id: &str, started_at: &str, status: &str) -> Value {
    json!({
        "id": id,
        "schedule_id": "s",
        "started_at": started_at,
        "finished_at": started_at,
        "status": status,
        "fire_kind": "cron",
        "exit_code": null,
        "http_status": 200,
        "response_preview": "{\"ok\":true}",
        "error_preview": if status == "success" { Value::Null } else { json!("boom") },
        "duration_ms": 12,
        "created_at": started_at,
    })
}

fn run_list(name: &str, runs: Vec<Value>) -> Value {
    json!({"schedule_id": format!("id-{name}"), "schedule_name": name, "runs": runs})
}

fn spark_path(name: &str) -> String {
    api::runs_path(name, &logic::sparkline_query(fixed_now()))
}

fn drawer_path(name: &str) -> String {
    api::runs_path(name, &logic::drawer_query())
}

/// A kernel with `routines`, a matching summary, and no runs.
fn kernel_with(routines: &[(&str, bool)]) -> Arc<FakeKernel> {
    let fake = Arc::new(FakeKernel::new());
    let rows: Vec<Value> = routines
        .iter()
        .map(|(name, enabled)| routine(name, *enabled, if *enabled { "green" } else { "paused" }))
        .collect();
    fake.on_get(api::PATH, json!({ "schedules": rows }));
    fake.on_get(
        "/api/schedules/summary",
        summary(routines.len() as i64, 3, 1),
    );
    for (name, _) in routines {
        fake.on_get(&spark_path(name), run_list(name, vec![]));
        fake.on_get(&drawer_path(name), run_list(name, vec![]));
    }
    fake
}

fn open(
    cx: &mut TestAppContext,
    fake: Arc<FakeKernel>,
    name: Option<&str>,
    run_id: Option<&str>,
) -> (WindowHandle<Root>, Entity<ScheduleView>) {
    testing::init(cx, fake);
    cx.update(|cx| cx.set_global(Clock(fixed_now)));
    let name = name.map(str::to_string);
    let run_id = run_id.map(str::to_string);
    let opened = testing::open_view(cx, move |window, cx| {
        ScheduleView::new(name, run_id, Nav::detached(), window, cx)
    });
    cx.run_until_parked();
    opened
}

fn frame(
    cx: &mut TestAppContext,
    window: WindowHandle<Root>,
    f: impl FnOnce(&mut Window, &mut App),
) {
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        f(window, cx);
    })
    .unwrap();
}

fn toasts(cx: &mut TestAppContext, window: WindowHandle<Root>) -> usize {
    cx.update_window(window.into(), |_, window, cx| {
        window.notifications(cx).len()
    })
    .unwrap()
}

fn gets(fake: &FakeKernel, path: &str) -> usize {
    fake.sent_to(Method::Get, path).len()
}

#[gpui_kit::test]
fn shows_kernel_starting_until_the_first_load(cx: &mut TestAppContext) {
    let fake = kernel_with(&[("audit.nightly", true)]);
    testing::init(cx, fake);
    cx.update(|cx| cx.set_global(Clock(fixed_now)));
    let (window, _) = testing::open_view(cx, |window, cx| {
        ScheduleView::new(None, None, Nav::detached(), window, cx)
    });
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-starting").is_some());
        assert!(window.try_find("schedule-grid").is_none());
    });
    cx.run_until_parked();
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-starting").is_none());
        assert!(window.try_find("schedule-kpi").is_some());
        assert!(window.try_find("audit.nightly").is_some());
    });
}

#[gpui_kit::test]
fn loaded_state_shows_kpis_cards_and_sparklines(cx: &mut TestAppContext) {
    let fake = kernel_with(&[("audit.nightly", true), ("gap.weekly", false)]);
    fake.on_get(
        &spark_path("audit.nightly"),
        run_list(
            "audit.nightly",
            vec![
                run("r2", "2026-12-01T03:00:00Z", "success"),
                run("r1", "2026-11-30T03:00:00Z", "failure"),
            ],
        ),
    );
    let (window, view) = open(cx, fake.clone(), None, None);
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-kpi-health").is_some());
        assert!(window.try_find("schedule-kpi-runs").is_some());
        assert!(
            window
                .within("audit.nightly")
                .try_find("sparkline")
                .is_some()
        );
        assert!(
            window
                .within("gap.weekly")
                .try_find("sparkline-empty")
                .is_some()
        );
        assert!(window.try_find("schedule-drawer").is_none());
    });
    assert_eq!(gets(&fake, api::PATH), 1);
    assert_eq!(gets(&fake, "/api/schedules/summary"), 1);
    assert_eq!(gets(&fake, &spark_path("audit.nightly")), 1);
    assert_eq!(gets(&fake, &spark_path("gap.weekly")), 1);
    // No drawer is open, so no drawer request.
    assert_eq!(gets(&fake, &drawer_path("audit.nightly")), 0);
    cx.update(|cx| {
        let v = view.read(cx);
        let Some(Spark::Loaded(runs)) = v.sparks.get("audit.nightly") else {
            panic!("sparkline not loaded");
        };
        assert_eq!(runs.len(), 2);
    });
    assert_eq!(toasts(cx, window), 0);
}

#[gpui_kit::test]
fn empty_state_when_no_routines(cx: &mut TestAppContext) {
    let fake = Arc::new(FakeKernel::new());
    fake.on_get(api::PATH, json!({ "schedules": [] }));
    fake.on_get("/api/schedules/summary", summary(0, 0, 0));
    let (window, _) = open(cx, fake, None, None);
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-empty").is_some());
        assert!(window.try_find("schedule-kpi").is_some());
        assert!(window.try_find("schedule-grid").is_none());
    });
}

#[gpui_kit::test]
fn error_state_with_retry_before_any_data(cx: &mut TestAppContext) {
    let fake = Arc::new(FakeKernel::new());
    fake.fail(
        Method::Get,
        api::PATH,
        500,
        r#"{"error":"database is locked"}"#,
    );
    let (window, view) = open(cx, fake.clone(), None, None);
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-error").is_some());
    });
    cx.update(|cx| {
        assert_eq!(
            view.read(cx).load_error.as_deref(),
            Some("database is locked")
        );
    });
    assert_eq!(toasts(cx, window), 1);

    fake.on_get(
        api::PATH,
        json!({ "schedules": [routine("audit.nightly", true, "green")] }),
    );
    fake.on_get("/api/schedules/summary", summary(1, 0, 0));
    fake.on_get(
        &spark_path("audit.nightly"),
        run_list("audit.nightly", vec![]),
    );
    frame(cx, window, |window, cx| {
        window.within("schedule-error").click("retry", cx);
    });
    cx.run_until_parked();
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-error").is_none());
        assert!(window.try_find("audit.nightly").is_some());
    });
}

#[gpui_kit::test]
fn polls_every_30s_and_keeps_data_when_a_poll_fails(cx: &mut TestAppContext) {
    let fake = kernel_with(&[("audit.nightly", true)]);
    let (window, _) = open(cx, fake.clone(), None, None);
    assert_eq!(gets(&fake, api::PATH), 1);

    cx.executor().advance_clock(Duration::from_secs(29));
    cx.run_until_parked();
    assert_eq!(gets(&fake, api::PATH), 1);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(gets(&fake, api::PATH), 2);

    fake.fail(Method::Get, api::PATH, 503, "kernel busy");
    cx.executor().advance_clock(POLL_EVERY);
    cx.run_until_parked();
    assert_eq!(gets(&fake, api::PATH), 3);
    frame(cx, window, |window, _| {
        assert!(
            window.try_find("audit.nightly").is_some(),
            "last good data stays"
        );
        assert!(window.try_find("schedule-error").is_none());
    });
    assert_eq!(toasts(cx, window), 1);

    // The same failure again does not toast again; the first toast has expired.
    cx.executor().advance_clock(POLL_EVERY);
    cx.run_until_parked();
    assert_eq!(gets(&fake, api::PATH), 4);
    assert_eq!(toasts(cx, window), 0);
}

#[gpui_kit::test]
fn run_now_posts_and_refreshes(cx: &mut TestAppContext) {
    let fake = kernel_with(&[("audit.nightly", true)]);
    let run_now = api::run_now_path("audit.nightly");
    fake.on_post(
        &run_now,
        json!({"id": "id-audit.nightly", "name": "audit.nightly", "fired": true, "status": 200, "error": null}),
    );
    let (window, _) = open(cx, fake.clone(), None, None);
    frame(cx, window, |window, cx| {
        window.within("audit.nightly").click("run-now", cx);
    });
    cx.run_until_parked();
    let sent = fake.sent_to(Method::Post, &run_now);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].path, "/api/schedules/audit.nightly/run");
    assert_eq!(gets(&fake, api::PATH), 2, "run now refreshes the list");
    assert_eq!(toasts(cx, window), 1);
}

#[gpui_kit::test]
fn run_now_failure_toasts_and_keeps_data(cx: &mut TestAppContext) {
    let fake = kernel_with(&[("audit.nightly", true)]);
    let run_now = api::run_now_path("audit.nightly");
    fake.fail(Method::Post, &run_now, 404, "");
    let (window, view) = open(cx, fake.clone(), None, None);
    frame(cx, window, |window, cx| {
        window.within("audit.nightly").click("run-now", cx);
    });
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Post, &run_now).len(), 1);
    assert_eq!(gets(&fake, api::PATH), 1);
    assert_eq!(toasts(cx, window), 1);
    cx.update(|cx| {
        let v = view.read(cx);
        assert!(v.data.is_some());
        assert!(v.busy.is_empty());
    });
}

#[gpui_kit::test]
fn toggle_disables_enabled_and_enables_disabled(cx: &mut TestAppContext) {
    let fake = kernel_with(&[("audit.nightly", true), ("gap.weekly", false)]);
    let disable = api::disable_path("audit.nightly");
    let enable = api::enable_path("gap.weekly");
    fake.on_post(&disable, Value::Null);
    fake.on_post(&enable, Value::Null);
    let (window, _) = open(cx, fake.clone(), None, None);
    frame(cx, window, |window, cx| {
        window.within("audit.nightly").click("toggle", cx);
    });
    cx.run_until_parked();
    frame(cx, window, |window, cx| {
        window.within("gap.weekly").click("toggle", cx);
    });
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Post, &disable).len(), 1);
    assert_eq!(fake.sent_to(Method::Post, &enable).len(), 1);
    assert!(
        fake.sent_to(Method::Post, &api::enable_path("audit.nightly"))
            .is_empty()
    );
    assert!(
        fake.sent_to(Method::Post, &api::disable_path("gap.weekly"))
            .is_empty()
    );
    assert_eq!(gets(&fake, api::PATH), 3, "each toggle refreshes");
}

#[gpui_kit::test]
fn route_opens_the_routine_and_the_run(cx: &mut TestAppContext) {
    let fake = kernel_with(&[("audit.nightly", true)]);
    fake.on_get(
        &drawer_path("audit.nightly"),
        run_list(
            "audit.nightly",
            vec![
                run("run-2", "2026-12-01T03:00:00Z", "failure"),
                run("run-1", "2026-11-30T03:00:00Z", "success"),
            ],
        ),
    );
    let (window, _) = open(cx, fake.clone(), Some("audit.nightly"), Some("run-2"));
    assert_eq!(gets(&fake, &drawer_path("audit.nightly")), 1);
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-drawer").is_some());
        assert!(window.try_find("schedule-runs-list").is_some());
        assert!(
            window
                .within("run-2")
                .try_find("schedule-run-detail")
                .is_some()
        );
        assert!(
            window
                .within("run-1")
                .try_find("schedule-run-detail")
                .is_none()
        );
    });
}

#[gpui_kit::test]
fn drawer_shows_empty_and_error_states(cx: &mut TestAppContext) {
    let fake = kernel_with(&[("audit.nightly", true), ("gap.weekly", true)]);
    fake.fail(
        Method::Get,
        &drawer_path("gap.weekly"),
        500,
        "runs table missing",
    );
    let (window, view) = open(cx, fake.clone(), Some("audit.nightly"), None);
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-drawer-empty-runs").is_some());
    });
    frame(cx, window, |window, cx| {
        window.click("gap.weekly", cx);
    });
    cx.run_until_parked();
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-drawer-error").is_some());
    });
    cx.update(|cx| assert_eq!(view.read(cx).selected.as_deref(), Some("gap.weekly")));
    assert_eq!(toasts(cx, window), 1);
}

#[gpui_kit::test]
fn a_route_naming_an_unknown_routine_shows_no_drawer(cx: &mut TestAppContext) {
    let fake = kernel_with(&[("audit.nightly", true)]);
    fake.on_get(&drawer_path("gone"), run_list("gone", vec![]));
    let (window, _) = open(cx, fake, Some("gone"), None);
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-drawer").is_none());
        assert!(window.try_find("audit.nightly").is_some());
    });
}

#[gpui_kit::test]
fn selecting_a_routine_and_a_run_updates_the_route(cx: &mut TestAppContext) {
    let fake = kernel_with(&[("audit.nightly", true)]);
    fake.on_get(
        &drawer_path("audit.nightly"),
        run_list(
            "audit.nightly",
            vec![run("run-1", "2026-12-01T03:00:00Z", "success")],
        ),
    );
    testing::init(cx, fake);
    cx.update(|cx| cx.set_global(Clock(fixed_now)));
    let (window, ws) = testing::open_view(cx, |window, cx| {
        Workspace::new(
            Route::Schedule {
                name: None,
                run_id: None,
            },
            window,
            cx,
        )
    });
    cx.run_until_parked();
    let route = |cx: &mut TestAppContext| cx.update(|cx| ws.read(cx).route().clone());

    frame(cx, window, |window, cx| window.click("audit.nightly", cx));
    cx.run_until_parked();
    assert_eq!(
        route(cx),
        Route::Schedule {
            name: Some("audit.nightly".into()),
            run_id: None
        }
    );

    frame(cx, window, |window, cx| window.click("run-1", cx));
    assert_eq!(
        route(cx),
        Route::Schedule {
            name: Some("audit.nightly".into()),
            run_id: Some("run-1".into())
        }
    );
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-run-detail").is_some());
    });

    frame(cx, window, |window, cx| window.click("run-1", cx));
    assert_eq!(
        route(cx),
        Route::Schedule {
            name: Some("audit.nightly".into()),
            run_id: None
        }
    );

    frame(cx, window, |window, cx| {
        window.click("schedule-drawer-close", cx)
    });
    assert_eq!(
        route(cx),
        Route::Schedule {
            name: None,
            run_id: None
        }
    );
    frame(cx, window, |window, _| {
        assert!(window.try_find("schedule-drawer").is_none());
    });
}
