//! View tests for the Gantt view against a `FakeKernel`.

use super::*;
use crate::kernel::Method;
use crate::kernel::fake::FakeKernel;
use crate::testing;
use crate::views::issues::tests::{ISSUES, PROJECTS, issue, project};
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Bounds, Entity, Pixels, SharedString, TestAppContext, WindowHandle, point};
use serde_json::{Value, json};
use std::sync::Arc;

const GANTT: &str = "/api/board/projects/p1/gantt";

fn row(id: &str, status: &str, start: Option<&str>, due: Option<&str>) -> Value {
    json!({
        "id": id, "project_id": "p1", "title": format!("Issue {id}"), "status": status,
        "priority": "none", "assignee_id": null, "assignee_name": null,
        "assignee_type": null, "parent_id": null, "start_date": start, "due_date": due
    })
}

fn timeline(rows: Vec<Value>) -> Value {
    json!({ "range": { "min": "2026-05-01", "max": "2026-05-10" }, "issues": rows })
}

fn kernel(rows: Vec<Value>) -> Arc<FakeKernel> {
    let fake = Arc::new(FakeKernel::new());
    fake.on_get(PROJECTS, json!([project()]));
    fake.on_get(
        ISSUES,
        json!([issue("ALP-1", "todo"), issue("ALP-3", "backlog")]),
    );
    fake.on_get(GANTT, timeline(rows));
    fake
}

/// The default timeline: ALP-1 scheduled in To Do, ALP-2 due-only in In
/// Progress, ALP-3 unscheduled.
fn default_rows() -> Vec<Value> {
    vec![
        row("ALP-1", "todo", Some("2026-05-03"), Some("2026-05-07")),
        row("ALP-2", "in_progress", None, Some("2026-05-10")),
        row("ALP-3", "backlog", None, None),
    ]
}

/// Open at day zoom with today pinned to 2026-05-05, so the span is
/// 2026-04-29..=2026-05-17 at 32 px a day.
fn open(
    cx: &mut TestAppContext,
    fake: Arc<FakeKernel>,
    key: Option<&str>,
) -> (WindowHandle<Root>, Entity<GanttView>) {
    testing::init(cx, fake);
    let key = key.map(str::to_string);
    let (window, view) = testing::open_view(cx, move |window, cx| {
        let mut v = GanttView::new(key, Nav::detached(), window, cx);
        v.today = "2026-05-05".into();
        v.zoom = ZoomMode::Day;
        v
    });
    cx.run_until_parked();
    (window, view)
}

fn bounds(cx: &mut TestAppContext, window: WindowHandle<Root>, id: &str) -> Option<Bounds<Pixels>> {
    let id = SharedString::from(id.to_string());
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).map(|e| e.bounds())
    })
    .unwrap()
}

fn has(cx: &mut TestAppContext, window: WindowHandle<Root>, id: &str) -> bool {
    bounds(cx, window, id).is_some()
}

fn drag(cx: &mut TestAppContext, window: WindowHandle<Root>, from: (f32, f32), to: (f32, f32)) {
    cx.update_window(window.into(), |_, window, cx| {
        window.drag(point(px(from.0), px(from.1)), point(px(to.0), px(to.1)), cx);
    })
    .unwrap();
}

fn center(b: Bounds<Pixels>) -> (f32, f32) {
    let c = b.center();
    (f32::from(c.x), f32::from(c.y))
}

fn dates(
    cx: &mut TestAppContext,
    view: &Entity<GanttView>,
    id: &str,
) -> (Option<String>, Option<String>) {
    cx.update(|cx| {
        let r = view.read(cx).row(id).unwrap();
        (r.start_date.clone(), r.due_date.clone())
    })
}

#[test]
fn padding_widens_the_range_to_today() {
    let range = GanttRange {
        min: Some("2026-05-01".into()),
        max: Some("2026-05-10".into()),
    };
    assert_eq!(
        padded_range(&range, "2026-05-05", ZoomMode::Day),
        Span {
            min: "2026-04-29".into(),
            max: "2026-05-17".into()
        }
    );
    assert_eq!(
        padded_range(&range, "2026-06-01", ZoomMode::Week),
        Span {
            min: "2026-04-24".into(),
            max: "2026-06-22".into()
        }
    );
    assert_eq!(
        padded_range(&GanttRange::default(), "2026-05-05", ZoomMode::Month),
        Span {
            min: "2026-04-15".into(),
            max: "2026-07-04".into()
        }
    );
}

#[gpui_kit::test]
fn shows_no_project_without_a_route_key(cx: &mut TestAppContext) {
    let fake = kernel(default_rows());
    let (window, _) = open(cx, fake.clone(), None);
    assert!(has(cx, window, "board-no-project"));
    assert!(fake.sent_to(Method::Get, GANTT).is_empty());
}

#[gpui_kit::test]
fn shows_kernel_starting_until_projects_load(cx: &mut TestAppContext) {
    testing::init(cx, kernel(vec![]));
    let (window, _) = testing::open_view(cx, |window, cx| {
        GanttView::new(Some("ALP".into()), Nav::detached(), window, cx)
    });
    assert!(has(cx, window, "board-starting"));
}

#[gpui_kit::test]
fn loads_lanes_bars_and_the_unscheduled_tray(cx: &mut TestAppContext) {
    let (window, view) = open(cx, kernel(default_rows()), Some("ALP"));
    assert!(has(cx, window, "lane-todo"));
    assert!(has(cx, window, "lane-in_progress"));
    assert!(
        !has(cx, window, "lane-backlog"),
        "unscheduled issues have no lane"
    );
    assert!(has(cx, window, "unscheduled-ALP-3"));

    // ALP-1: 2026-05-03..=05-07 is 4 days after 04-29, 5 days wide.
    let time = bounds(cx, window, "gantt-time").unwrap();
    let bar = bounds(cx, window, "bar-ALP-1").unwrap();
    assert_eq!(f32::from(bar.origin.x - time.origin.x), 4. * 32.);
    assert_eq!(f32::from(bar.size.width), 5. * 32.);
    // ALP-2 is due-only: three days ending 05-10.
    let due_only = bounds(cx, window, "bar-ALP-2").unwrap();
    assert_eq!(f32::from(due_only.origin.x - time.origin.x), 9. * 32.);
    assert!(!has(cx, window, "edge-start-ALP-2"));
    assert!(has(cx, window, "edge-end-ALP-2"));

    cx.update(|cx| assert_eq!(view.read(cx).board.issues.as_ref().map(Vec::len), Some(2)));
}

#[gpui_kit::test]
fn a_gantt_error_with_no_data_shows_retry(cx: &mut TestAppContext) {
    let fake = kernel(vec![]);
    fake.fail(Method::Get, GANTT, 404, "project not found: p1");
    let (window, _) = open(cx, fake.clone(), Some("ALP"));
    assert!(has(cx, window, "load-error"));

    fake.on_get(GANTT, timeline(default_rows()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("retry", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(has(cx, window, "bar-ALP-1"));
}

#[gpui_kit::test]
fn an_empty_project_shows_the_axis_and_no_lanes(cx: &mut TestAppContext) {
    let (window, _) = open(cx, kernel(vec![]), Some("ALP"));
    assert!(has(cx, window, "gantt-time"));
    assert!(!has(cx, window, "lane-todo"));
}

#[gpui_kit::test]
fn dragging_a_bar_reschedules_by_whole_days(cx: &mut TestAppContext) {
    let fake = kernel(default_rows());
    fake.on(
        Method::Patch,
        "/api/board/issues/ALP-1/schedule",
        issue("ALP-1", "todo"),
    );
    let (window, view) = open(cx, fake.clone(), Some("ALP"));
    let (x, y) = center(bounds(cx, window, "bar-ALP-1").unwrap());
    // 70 px at 32 px a day snaps to 2 days.
    drag(cx, window, (x, y), (x + 70., y));
    assert_eq!(
        dates(cx, &view, "ALP-1"),
        (Some("2026-05-05".into()), Some("2026-05-09".into()))
    );
    cx.run_until_parked();
    let sent = fake.sent_to(Method::Patch, "/api/board/issues/ALP-1/schedule");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].body,
        Some(json!({ "start_date": "2026-05-05", "due_date": "2026-05-09" }))
    );
    assert!(
        fake.sent_to(Method::Post, "/api/board/issues/ALP-1/move")
            .is_empty()
    );
    assert_eq!(
        fake.sent_to(Method::Get, GANTT).len(),
        2,
        "reloads after the change"
    );
}

#[gpui_kit::test]
fn a_failed_reschedule_restores_the_dates(cx: &mut TestAppContext) {
    let fake = kernel(default_rows());
    fake.fail(
        Method::Patch,
        "/api/board/issues/ALP-1/schedule",
        400,
        "start_date must be <= due_date",
    );
    let (window, view) = open(cx, fake.clone(), Some("ALP"));
    let (x, y) = center(bounds(cx, window, "bar-ALP-1").unwrap());
    drag(cx, window, (x, y), (x - 40., y));
    assert_eq!(
        dates(cx, &view, "ALP-1"),
        (Some("2026-05-02".into()), Some("2026-05-06".into()))
    );
    cx.run_until_parked();
    assert_eq!(
        dates(cx, &view, "ALP-1"),
        (Some("2026-05-03".into()), Some("2026-05-07".into()))
    );
    assert_eq!(
        fake.sent_to(Method::Get, GANTT).len(),
        1,
        "no reload after a failure"
    );
}

#[gpui_kit::test]
fn dragging_the_end_edge_moves_only_the_due_date(cx: &mut TestAppContext) {
    let fake = kernel(default_rows());
    fake.on(
        Method::Patch,
        "/api/board/issues/ALP-1/schedule",
        issue("ALP-1", "todo"),
    );
    let (window, _) = open(cx, fake.clone(), Some("ALP"));
    let (x, y) = center(bounds(cx, window, "edge-end-ALP-1").unwrap());
    drag(cx, window, (x, y), (x + 64., y));
    cx.run_until_parked();
    assert_eq!(
        fake.sent_to(Method::Patch, "/api/board/issues/ALP-1/schedule")[0].body,
        Some(json!({ "due_date": "2026-05-09" }))
    );
}

#[gpui_kit::test]
fn dropping_a_bar_in_another_lane_moves_the_issue(cx: &mut TestAppContext) {
    let fake = kernel(default_rows());
    fake.on_post(
        "/api/board/issues/ALP-1/move",
        json!({ "issue": issue("ALP-1", "in_progress"), "task_id": null, "dispatched": false }),
    );
    let (window, view) = open(cx, fake.clone(), Some("ALP"));
    let (x, y) = center(bounds(cx, window, "bar-ALP-1").unwrap());
    let lane = bounds(cx, window, "lane-in_progress").unwrap();
    drag(cx, window, (x, y), (x, center(lane).1));
    cx.update(|cx| {
        assert_eq!(
            view.read(cx).row("ALP-1").unwrap().status,
            IssueStatus::InProgress
        )
    });
    cx.run_until_parked();
    let sent = fake.sent_to(Method::Post, "/api/board/issues/ALP-1/move");
    assert_eq!(sent[0].body.as_ref().unwrap()["status"], "in_progress");
    assert!(
        fake.sent_to(Method::Patch, "/api/board/issues/ALP-1/schedule")
            .is_empty()
    );
    assert!(
        fake.sent_to(Method::Post, board::TEAM_RECOMMEND).is_empty(),
        "gantt moves do not dispatch"
    );
}

#[gpui_kit::test]
fn a_failed_lane_move_restores_the_status(cx: &mut TestAppContext) {
    let fake = kernel(default_rows());
    fake.fail(
        Method::Post,
        "/api/board/issues/ALP-1/move",
        422,
        "invalid transition",
    );
    let (window, view) = open(cx, fake.clone(), Some("ALP"));
    let (x, y) = center(bounds(cx, window, "bar-ALP-1").unwrap());
    let lane = bounds(cx, window, "lane-in_progress").unwrap();
    drag(cx, window, (x, y), (x, center(lane).1));
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(
            view.read(cx).row("ALP-1").unwrap().status,
            IssueStatus::Todo
        )
    });
}

#[gpui_kit::test]
fn dropping_an_unscheduled_issue_on_the_axis_schedules_it(cx: &mut TestAppContext) {
    let fake = kernel(default_rows());
    fake.on(
        Method::Patch,
        "/api/board/issues/ALP-3/schedule",
        issue("ALP-3", "backlog"),
    );
    let (window, view) = open(cx, fake.clone(), Some("ALP"));
    let from = center(bounds(cx, window, "unscheduled-ALP-3").unwrap());
    let time = bounds(cx, window, "gantt-time").unwrap();
    // Column 3 of the axis: 2026-04-29 + 3 days.
    let to = (
        f32::from(time.origin.x) + 3.5 * 32.,
        f32::from(time.origin.y) + AXIS_HEIGHT / 2.,
    );
    drag(cx, window, from, to);
    assert_eq!(
        dates(cx, &view, "ALP-3"),
        (Some("2026-05-02".into()), Some("2026-05-04".into()))
    );
    cx.run_until_parked();
    assert_eq!(
        fake.sent_to(Method::Patch, "/api/board/issues/ALP-3/schedule")[0].body,
        Some(json!({ "start_date": "2026-05-02", "due_date": "2026-05-04" }))
    );
    assert!(
        fake.sent_to(Method::Post, "/api/board/issues/ALP-3/move")
            .is_empty()
    );
}

#[gpui_kit::test]
fn dropping_an_unscheduled_issue_in_a_lane_also_moves_it(cx: &mut TestAppContext) {
    let fake = kernel(default_rows());
    fake.on(
        Method::Patch,
        "/api/board/issues/ALP-3/schedule",
        issue("ALP-3", "backlog"),
    );
    fake.on_post(
        "/api/board/issues/ALP-3/move",
        json!({ "issue": issue("ALP-3", "todo"), "task_id": null, "dispatched": false }),
    );
    let (window, _) = open(cx, fake.clone(), Some("ALP"));
    let from = center(bounds(cx, window, "unscheduled-ALP-3").unwrap());
    let time = bounds(cx, window, "gantt-time").unwrap();
    let lane = bounds(cx, window, "lane-todo").unwrap();
    drag(
        cx,
        window,
        from,
        (f32::from(time.origin.x) + 0.5 * 32., center(lane).1),
    );
    cx.run_until_parked();
    assert_eq!(
        fake.sent_to(Method::Patch, "/api/board/issues/ALP-3/schedule")[0].body,
        Some(json!({ "start_date": "2026-04-29", "due_date": "2026-05-01" }))
    );
    assert_eq!(
        fake.sent_to(Method::Post, "/api/board/issues/ALP-3/move")[0]
            .body
            .as_ref()
            .unwrap()["status"],
        "todo"
    );
}

#[gpui_kit::test]
fn cancelled_bars_are_read_only(cx: &mut TestAppContext) {
    let fake = kernel(vec![row(
        "ALP-9",
        "cancelled",
        Some("2026-05-03"),
        Some("2026-05-04"),
    )]);
    let (window, _) = open(cx, fake.clone(), Some("ALP"));
    assert!(has(cx, window, "lane-cancelled"));
    assert!(!has(cx, window, "edge-start-ALP-9"));
    let (x, y) = center(bounds(cx, window, "bar-ALP-9").unwrap());
    drag(cx, window, (x, y), (x + 96., y));
    cx.run_until_parked();
    assert!(fake.sent().iter().all(|r| r.method == Method::Get));
}

#[gpui_kit::test]
fn zoom_buttons_change_the_column_width(cx: &mut TestAppContext) {
    let (window, view) = open(cx, kernel(default_rows()), Some("ALP"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("month", cx);
    })
    .unwrap();
    cx.update(|cx| assert_eq!(view.read(cx).zoom, ZoomMode::Month));
    let bar = bounds(cx, window, "bar-ALP-1").unwrap();
    assert_eq!(f32::from(bar.size.width), 5. * 180.);
}

#[gpui_kit::test]
fn clicking_a_bar_opens_the_issue(cx: &mut TestAppContext) {
    let fake = kernel(default_rows());
    fake.on_get("/api/board/issues/ALP-1/comments", json!([]));
    fake.on_get("/api/board/issues/ALP-1/events", json!([]));
    let (window, view) = open(cx, fake, Some("ALP"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("bar-ALP-1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let detail = view.read(cx).board.detail.clone().expect("sheet open");
        assert_eq!(detail.read(cx).issue.id, "ALP-1");
    });
}
