//! View tests with `FakeKernel`: empty, loaded and error states, polling,
//! open, approve, gather, the project filter and the
//! virtualized lane. The three pane cases port `pages/AgentsPage.test.tsx`.

use super::lanes::{Column, ToastKind, handoff_key};
use super::*;
use crate::kernel::Method;
use crate::kernel::api::agents::{
    Harness, Hidden, LiveInfo, LiveStatus, MacosSpace, MapHandoff, Progress, RunState, SessionMap,
    approve_path, list_path, open_path, run_path, switch_space_path,
};
use crate::kernel::fake::FakeKernel;
use crate::testing;
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{TestAppContext, WindowHandle};
use search::SessionSearch;
use std::sync::Arc;

fn list_default() -> String {
    list_path(false, false)
}

fn run(id: &str, project: &str, f: impl FnOnce(&mut AgentRun)) -> AgentRun {
    let mut r = AgentRun {
        id: id.into(),
        harness: Harness::Codex,
        native_id: id.split_once(':').map_or(id, |(_, n)| n).into(),
        title: id.into(),
        name: Some(id.into()),
        project_key: project.into(),
        cwd: "/workspace/api".into(),
        cwd_exists: true,
        worktree: None,
        git_branch: None,
        goal: None,
        progress: None,
        map: None,
        links: None,
        last_prompt: None,
        pr: None,
        cost_usd: None,
        tokens: None,
        model: None,
        started_at: Utc::now().to_rfc3339(),
        updated_at: Utc::now().to_rfc3339(),
        headless: false,
        archived: false,
        stale: false,
        live: None,
        state: RunState::Resumable,
        resume_command: None,
    };
    f(&mut r);
    r
}

fn live_idle(r: &mut AgentRun) {
    r.state = RunState::Idle;
    r.live = Some(LiveInfo {
        pid: 7,
        tty: Some("/dev/ttys004".into()),
        status: LiveStatus::Idle,
    });
}

fn response(runs: Vec<AgentRun>) -> serde_json::Value {
    serde_json::to_value(AgentRunsResponse {
        generated_at: "2026-12-01T00:00:00Z".into(),
        runs,
        hidden: Hidden::default(),
        gather_queue: Vec::new(),
    })
    .unwrap()
}

fn handoff() -> MapHandoff {
    MapHandoff {
        who: "operator".into(),
        kind: "signoff".into(),
        action: "Merge change".into(),
        why: None,
        n: Some(1),
        pinned: false,
    }
}

fn with_map(r: &AgentRun) -> serde_json::Value {
    let mut r = r.clone();
    r.map = Some(SessionMap {
        source: "kernel".into(),
        handoffs: vec![handoff()],
        ..Default::default()
    });
    serde_json::to_value(r).unwrap()
}

type Window_ = WindowHandle<Root>;

fn open(cx: &mut TestAppContext, fake: &Arc<FakeKernel>) -> (Window_, Entity<AgentsView>) {
    testing::init(cx, fake.clone());
    testing::open_view(cx, |window, cx| {
        AgentsView::new(Nav::detached(), window, cx)
    })
}

/// Open the board on `runs` and let the first load finish.
fn loaded(
    cx: &mut TestAppContext,
    runs: Vec<AgentRun>,
) -> (Arc<FakeKernel>, Window_, Entity<AgentsView>) {
    let fake = Arc::new(FakeKernel::new());
    fake.on_get(&list_default(), response(runs));
    fake.on_get(agents::PENDING_REQUESTS_PATH, serde_json::json!([]));
    let (window, view) = open(cx, &fake);
    cx.run_until_parked();
    (fake, window, view)
}

fn with_view<R>(
    cx: &mut TestAppContext,
    window: Window_,
    view: &Entity<AgentsView>,
    f: impl FnOnce(&mut AgentsView, &mut Window, &mut Context<AgentsView>) -> R,
) -> R {
    cx.update_window(window.into(), |_, window, cx| {
        view.update(cx, |v, cx| f(v, window, cx))
    })
    .unwrap()
}

fn draw(cx: &mut TestAppContext, window: Window_) {
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn read<R>(
    cx: &mut TestAppContext,
    view: &Entity<AgentsView>,
    f: impl FnOnce(&AgentsView) -> R,
) -> R {
    cx.read(|cx| f(view.read(cx)))
}

fn toast(cx: &mut TestAppContext, view: &Entity<AgentsView>) -> Option<(ToastKind, String)> {
    read(cx, view, |v| {
        v.last_toast.as_ref().map(|t| (t.kind, t.message.clone()))
    })
}

// ── States ──

#[gpui_kit::test]
fn shows_kernel_starting_until_the_first_answer(cx: &mut TestAppContext) {
    let fake = Arc::new(FakeKernel::new());
    fake.on_get(
        &list_default(),
        response(vec![run("codex:a", "api", |_| {})]),
    );
    fake.on_get(agents::PENDING_REQUESTS_PATH, serde_json::json!([]));
    let (window, view) = open(cx, &fake);
    assert_eq!(read(cx, &view, |v| v.status()), BoardStatus::Starting);
    draw(cx, window);
    cx.run_until_parked();
    assert_eq!(read(cx, &view, |v| v.status()), BoardStatus::Lanes(1));
    draw(cx, window);
}

#[gpui_kit::test]
fn a_first_load_error_shows_the_error_and_retry_recovers(cx: &mut TestAppContext) {
    let fake = Arc::new(FakeKernel::new());
    fake.fail(Method::Get, &list_default(), 500, "500: boom");
    let (window, view) = open(cx, &fake);
    cx.run_until_parked();
    assert_eq!(
        read(cx, &view, |v| v.status()),
        BoardStatus::Error("Cannot reach /api/agents: boom".into())
    );
    assert_eq!(toast(cx, &view), Some((ToastKind::Error, "boom".into())));
    draw(cx, window);

    fake.on_get(
        &list_default(),
        response(vec![run("codex:a", "api", |_| {})]),
    );
    with_view(cx, window, &view, |v, _, cx| v.reload(true, cx));
    cx.run_until_parked();
    assert_eq!(read(cx, &view, |v| v.status()), BoardStatus::Lanes(1));
}

#[gpui_kit::test]
fn an_empty_index_says_no_runs_match(cx: &mut TestAppContext) {
    let (_, window, view) = loaded(cx, vec![]);
    assert_eq!(
        read(cx, &view, |v| v.status()),
        BoardStatus::Empty("No runs match the filters.".into())
    );
    draw(cx, window);
}

#[gpui_kit::test]
fn loads_lanes_with_needs_you_from_pending_inbox_requests(cx: &mut TestAppContext) {
    let fake = Arc::new(FakeKernel::new());
    let a = run("claude:aaa", "web", |r| {
        r.harness = Harness::ClaudeCode;
        live_idle(r);
    });
    let b = run("codex:b", "api", |_| {});
    fake.on_get(&list_default(), response(vec![a, b]));
    fake.on_get(
        agents::PENDING_REQUESTS_PATH,
        serde_json::json!([{
            "id": "m1", "status": "pending", "requires_action": true,
            "context": {"session_id": "aaa"}
        }]),
    );
    let (window, view) = open(cx, &fake);
    cx.run_until_parked();
    draw(cx, window);
    let (keys, needs) = read(cx, &view, |v| {
        let keys: Vec<String> = v.lanes.iter().map(|l| l.project_key.clone()).collect();
        let needs: Vec<String> = v.lanes[0]
            .column(Column::NeedsYou)
            .iter()
            .map(|r| r.id.clone())
            .collect();
        (keys, needs)
    });
    assert_eq!(keys, vec!["web", "api"]);
    assert_eq!(needs, vec!["claude:aaa"]);
    assert_eq!(
        fake.sent_to(Method::Get, agents::PENDING_REQUESTS_PATH)
            .len(),
        1
    );
}

#[gpui_kit::test]
fn a_missing_inbox_only_empties_needs_you(cx: &mut TestAppContext) {
    let fake = Arc::new(FakeKernel::new());
    fake.on_get(
        &list_default(),
        response(vec![run("codex:a", "api", live_idle)]),
    );
    let (_, view) = open(cx, &fake);
    cx.run_until_parked();
    assert_eq!(read(cx, &view, |v| v.status()), BoardStatus::Lanes(1));
    assert_eq!(read(cx, &view, |v| v.error.clone()), None);
}

#[gpui_kit::test]
fn polls_every_5_s_and_keeps_the_last_data_when_a_poll_fails(cx: &mut TestAppContext) {
    let (fake, window, view) = loaded(cx, vec![run("codex:a", "api", |_| {})]);
    assert_eq!(fake.sent_to(Method::Get, &list_default()).len(), 1);
    fake.fail(Method::Get, &list_default(), 502, "bad gateway");
    cx.executor().advance_clock(POLL_EVERY);
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Get, &list_default()).len(), 2);
    assert_eq!(read(cx, &view, |v| v.status()), BoardStatus::Lanes(1));
    assert!(read(cx, &view, |v| v.error.is_some()));
    assert_eq!(
        toast(cx, &view),
        Some((ToastKind::Error, "bad gateway".into()))
    );
    draw(cx, window);
}

#[gpui_kit::test]
fn the_toggles_reload_with_their_query_parameters(cx: &mut TestAppContext) {
    let (fake, window, view) = loaded(cx, vec![]);
    let headless = list_path(true, false);
    fake.on_get(
        &headless,
        response(vec![run("codex:h", "api", |r| r.headless = true)]),
    );
    with_view(cx, window, &view, |v, _, cx| {
        v.set_include_headless(true, cx)
    });
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Get, &headless).len(), 1);
    assert_eq!(read(cx, &view, |v| v.status()), BoardStatus::Lanes(1));
}

// ── Open ──

#[gpui_kit::test]
fn open_toasts_the_result_and_reloads(cx: &mut TestAppContext) {
    let (fake, window, view) = loaded(cx, vec![run("codex:a", "api", live_idle)]);
    fake.on_post(
        &open_path("codex:a"),
        serde_json::json!({"action": "focused", "detail": "iTerm2"}),
    );
    with_view(cx, window, &view, |v, w, cx| v.open_run("codex:a", w, cx));
    assert_eq!(
        read(cx, &view, |v| v.opening.clone()).as_deref(),
        Some("codex:a")
    );
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Post, &open_path("codex:a")).len(), 1);
    assert_eq!(
        toast(cx, &view),
        Some((ToastKind::Success, "Focused iTerm2".into()))
    );
    assert_eq!(read(cx, &view, |v| v.opening.clone()), None);
    assert_eq!(fake.sent_to(Method::Get, &list_default()).len(), 2);
}

#[gpui_kit::test]
fn open_explains_a_removed_worktree(cx: &mut TestAppContext) {
    let (fake, window, view) = loaded(cx, vec![run("codex:a", "api", |_| {})]);
    fake.fail(Method::Post, &open_path("codex:a"), 409, "cwd_missing");
    with_view(cx, window, &view, |v, w, cx| v.open_run("codex:a", w, cx));
    cx.run_until_parked();
    assert_eq!(
        toast(cx, &view),
        Some((
            ToastKind::Error,
            "Worktree removed — cannot resume here".into()
        ))
    );
}

// ── Session-map pane and approve ──

#[gpui_kit::test]
fn approve_sends_the_displayed_row_and_marks_it_sent(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", live_idle);
    let (fake, window, view) = loaded(cx, vec![a.clone()]);
    fake.on_get(&run_path("codex:a"), with_map(&a));
    fake.on_post(
        &approve_path("codex:a"),
        serde_json::json!({"action": "typed", "detail": "iTerm2", "command": "\\1 approve"}),
    );
    with_view(cx, window, &view, |v, w, cx| v.inspect("codex:a", w, cx));
    cx.run_until_parked();
    draw(cx, window);
    let row = read(cx, &view, |v| {
        v.pane.as_ref().unwrap().map.clone().unwrap().handoffs[0].clone()
    });
    with_view(cx, window, &view, |v, w, cx| v.approve(&row, w, cx));
    cx.run_until_parked();

    let sent = fake.sent_to(Method::Post, &approve_path("codex:a"));
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].body,
        Some(serde_json::json!({
            "n": 1,
            "expected": {"who": "operator", "type": "signoff", "action": "Merge change", "n": 1, "pinned": false}
        }))
    );
    assert!(read(cx, &view, |v| v
        .pane
        .as_ref()
        .unwrap()
        .sent
        .contains(&handoff_key(&row))));
    assert_eq!(
        toast(cx, &view),
        Some((ToastKind::Success, "Sent \\1 approve".into()))
    );
    draw(cx, window);
}

#[gpui_kit::test]
fn approve_waits_for_a_mid_turn_run(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", |r| {
        live_idle(r);
        r.state = RunState::Running;
        r.live.as_mut().unwrap().status = LiveStatus::Busy;
    });
    let (fake, window, view) = loaded(cx, vec![a.clone()]);
    fake.on_get(&run_path("codex:a"), with_map(&a));
    with_view(cx, window, &view, |v, w, cx| v.inspect("codex:a", w, cx));
    cx.run_until_parked();
    with_view(cx, window, &view, |v, w, cx| v.approve(&handoff(), w, cx));
    cx.run_until_parked();
    assert!(
        fake.sent_to(Method::Post, &approve_path("codex:a"))
            .is_empty()
    );
}

#[gpui_kit::test]
fn clears_the_previous_runs_map_while_the_next_detail_request_fails(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", live_idle);
    let b = run("codex:b", "api", live_idle);
    let (fake, window, view) = loaded(cx, vec![a.clone(), b.clone()]);
    fake.on_get(&run_path("codex:a"), with_map(&a));
    fake.fail(Method::Get, &run_path("codex:b"), 500, "detail unavailable");
    with_view(cx, window, &view, |v, w, cx| v.inspect("codex:a", w, cx));
    cx.run_until_parked();
    assert!(read(cx, &view, |v| v.pane.as_ref().unwrap().map.is_some()));
    with_view(cx, window, &view, |v, w, cx| v.inspect("codex:b", w, cx));
    // Pending: the new pane holds no map.
    assert!(read(cx, &view, |v| v.pane.as_ref().unwrap().map.is_none()));
    cx.run_until_parked();
    let (map, error) = read(cx, &view, |v| {
        let p = v.pane.as_ref().unwrap();
        (p.map.clone(), p.error.clone())
    });
    assert!(map.is_none());
    assert_eq!(error.as_deref(), Some("detail unavailable"));
    draw(cx, window);
}

#[gpui_kit::test]
fn keeps_sent_approvals_separate_when_two_runs_have_identical_rows(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", live_idle);
    let b = run("codex:b", "api", live_idle);
    let (fake, window, view) = loaded(cx, vec![a.clone(), b.clone()]);
    for r in [&a, &b] {
        fake.on_get(&run_path(&r.id), with_map(r));
        fake.on_post(&approve_path(&r.id), serde_json::json!({"action": "typed"}));
    }
    with_view(cx, window, &view, |v, w, cx| v.inspect("codex:a", w, cx));
    cx.run_until_parked();
    with_view(cx, window, &view, |v, w, cx| v.approve(&handoff(), w, cx));
    cx.run_until_parked();
    assert_eq!(read(cx, &view, |v| v.pane.as_ref().unwrap().sent.len()), 1);
    with_view(cx, window, &view, |v, w, cx| v.inspect("codex:b", w, cx));
    cx.run_until_parked();
    assert!(read(cx, &view, |v| v
        .pane
        .as_ref()
        .unwrap()
        .sent
        .is_empty()));
    with_view(cx, window, &view, |v, w, cx| v.approve(&handoff(), w, cx));
    cx.run_until_parked();
    assert_eq!(
        fake.sent_to(Method::Post, &approve_path("codex:b")).len(),
        1
    );
}

#[gpui_kit::test]
fn does_not_carry_an_in_flight_approval_into_another_run(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", live_idle);
    let b = run("codex:b", "api", live_idle);
    let (fake, window, view) = loaded(cx, vec![a.clone(), b.clone()]);
    for r in [&a, &b] {
        fake.on_get(&run_path(&r.id), with_map(r));
        fake.on_post(&approve_path(&r.id), serde_json::json!({"action": "typed"}));
    }
    with_view(cx, window, &view, |v, w, cx| v.inspect("codex:a", w, cx));
    cx.run_until_parked();
    with_view(cx, window, &view, |v, w, cx| {
        v.approve(&handoff(), w, cx);
        v.inspect("codex:b", w, cx);
    });
    assert_eq!(
        read(cx, &view, |v| v.pane.as_ref().unwrap().approving),
        None
    );
    cx.run_until_parked();
    let (id, sent) = read(cx, &view, |v| {
        let p = v.pane.as_ref().unwrap();
        (p.run_id.clone(), p.sent.len())
    });
    assert_eq!((id.as_str(), sent), ("codex:b", 0));
}

#[gpui_kit::test]
fn clicking_the_shown_run_again_closes_the_pane(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", live_idle);
    let (fake, window, view) = loaded(cx, vec![a.clone()]);
    fake.on_get(&run_path("codex:a"), with_map(&a));
    with_view(cx, window, &view, |v, w, cx| v.inspect("codex:a", w, cx));
    cx.run_until_parked();
    // The pane re-reads the map on the next poll.
    cx.executor().advance_clock(POLL_EVERY);
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Get, &run_path("codex:a")).len(), 2);
    with_view(cx, window, &view, |v, w, cx| v.inspect("codex:a", w, cx));
    assert!(read(cx, &view, |v| v.pane.is_none() && v.inspected.is_none()));
}

// ── Select and gather ──

fn spaces() -> serde_json::Value {
    let s = |id: i64, current: bool, kind: &str| MacosSpace {
        id,
        display_id: 0,
        display_uuid: String::new(),
        index: id,
        kind: kind.into(),
        name: None,
        system_label: format!("Desktop {id}"),
        is_current: current,
    };
    serde_json::to_value(vec![
        s(1, true, "user"),
        s(2, false, "user"),
        s(9, false, "fullscreen"),
    ])
    .unwrap()
}

fn gather_setup(cx: &mut TestAppContext) -> (Arc<FakeKernel>, Window_, Entity<AgentsView>) {
    let a = run("codex:a", "api", |_| {});
    let b = run("codex:b", "api", live_idle);
    let (fake, window, view) = loaded(cx, vec![a, b]);
    fake.on_get(agents::SPACES_PATH, spaces());
    fake.on_post(
        agents::GATHER_PATH,
        serde_json::json!({"window_id": 7, "items": [
            {"id": "codex:b", "action": "moved"},
            {"id": "codex:a", "action": "resumed"}
        ]}),
    );
    with_view(cx, window, &view, |v, w, cx| {
        v.set_selecting(true, cx);
        v.toggle_selected("codex:b", cx);
        v.toggle_selected("codex:a", cx);
        v.open_gather(w, cx);
    });
    cx.run_until_parked();
    draw(cx, window);
    (fake, window, view)
}

fn dialog(cx: &mut TestAppContext, view: &Entity<AgentsView>) -> Entity<GatherDialog> {
    read(cx, view, |v| v.gather_dialog.clone())
        .and_then(|d| d.upgrade())
        .expect("gather dialog open")
}

fn has_dialog(cx: &mut TestAppContext, window: Window_) -> bool {
    cx.update_window(window.into(), |_, window, cx| window.has_active_dialog(cx))
        .unwrap()
}

#[gpui_kit::test]
fn gather_switches_to_the_chosen_space_then_gathers_the_selection(cx: &mut TestAppContext) {
    let (fake, window, view) = gather_setup(cx);
    let d = dialog(cx, &view);
    let (space, preview) = cx.read(|cx| (d.read(cx).space_id, d.read(cx).preview));
    assert_eq!(space, Some(1), "the current Space is preselected");
    assert_eq!((preview.resume, preview.moves), (1, 1));
    assert_eq!(
        cx.read(|cx| d.read(cx).spaces.as_ref().map(Vec::len)),
        Some(2)
    );
    assert!(has_dialog(cx, window));

    fake.on_post(&switch_space_path(2), serde_json::Value::Null);
    cx.update_window(window.into(), |_, window, cx| {
        d.update(cx, |d, cx| {
            d.select_space(Some(2), cx);
            d.confirm(window, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Post, &switch_space_path(2)).len(), 1);
    assert!(fake.sent_to(Method::Post, agents::GATHER_PATH).is_empty());

    cx.executor().advance_clock(SPACE_SETTLE);
    cx.run_until_parked();
    let sent = fake.sent_to(Method::Post, agents::GATHER_PATH);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].body,
        Some(serde_json::json!({"ids": ["codex:b", "codex:a"], "close_old": true}))
    );
    assert_eq!(
        toast(cx, &view),
        Some((
            ToastKind::Success,
            "Gathered: 2 in one iTerm2 window".into()
        ))
    );
    assert!(read(cx, &view, |v| !v.selecting
        && v.selected.is_empty()
        && !v.gathering));
    assert!(!has_dialog(cx, window));
}

#[gpui_kit::test]
fn gather_on_the_current_space_does_not_switch(cx: &mut TestAppContext) {
    let (fake, window, view) = gather_setup(cx);
    let d = dialog(cx, &view);
    cx.update_window(window.into(), |_, window, cx| {
        d.update(cx, |d, cx| {
            d.close_old = false;
            d.confirm(window, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert!(fake.sent().iter().all(|r| !r.path.ends_with("/switch")));
    let sent = fake.sent_to(Method::Post, agents::GATHER_PATH);
    assert_eq!(
        sent[0].body,
        Some(serde_json::json!({"ids": ["codex:b", "codex:a"], "close_old": false}))
    );
}

#[gpui_kit::test]
fn a_failed_space_switch_aborts_the_gather(cx: &mut TestAppContext) {
    let (fake, window, view) = gather_setup(cx);
    fake.fail(Method::Post, &switch_space_path(2), 403, "denied");
    let d = dialog(cx, &view);
    cx.update_window(window.into(), |_, window, cx| {
        d.update(cx, |d, cx| {
            d.select_space(Some(2), cx);
            d.confirm(window, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(SPACE_SETTLE);
    cx.run_until_parked();
    assert!(fake.sent_to(Method::Post, agents::GATHER_PATH).is_empty());
    let (kind, text) = toast(cx, &view).unwrap();
    assert_eq!(kind, ToastKind::Error);
    assert!(text.contains("Accessibility"), "{text}");
    assert!(read(cx, &view, |v| v.selecting && !v.gathering));
    assert!(has_dialog(cx, window), "the dialog stays open to retry");
}

#[gpui_kit::test]
fn spaces_unavailable_leaves_this_space(cx: &mut TestAppContext) {
    let (fake, window, view) = loaded(cx, vec![run("codex:a", "api", |_| {})]);
    fake.fail(Method::Get, agents::SPACES_PATH, 501, "not supported");
    with_view(cx, window, &view, |v, w, cx| {
        v.set_selecting(true, cx);
        v.toggle_selected("codex:a", cx);
        v.open_gather(w, cx);
    });
    cx.run_until_parked();
    draw(cx, window);
    let d = dialog(cx, &view);
    assert_eq!(cx.read(|cx| d.read(cx).spaces.clone()), Some(vec![]));
    assert_eq!(cx.read(|cx| d.read(cx).target()), None);
}

// ── Project filter ──

#[gpui_kit::test]
fn hidden_projects_drop_their_lanes_and_counts(cx: &mut TestAppContext) {
    let (_, window, view) = loaded(
        cx,
        vec![
            run("codex:a", "api", |_| {}),
            run("codex:b", "web", live_idle),
            run("codex:c", "web", |_| {}),
        ],
    );
    with_view(cx, window, &view, |v, _, cx| {
        v.set_hidden(["api".to_string()].into_iter().collect(), cx)
    });
    assert_eq!(read(cx, &view, |v| v.status()), BoardStatus::Lanes(1));
    assert_eq!(read(cx, &view, |v| v.totals()), [0, 0, 1, 1, 0]);
    with_view(cx, window, &view, |v, _, cx| {
        v.set_hidden(
            ["api".to_string(), "web".to_string()].into_iter().collect(),
            cx,
        )
    });
    assert_eq!(
        read(cx, &view, |v| v.status()),
        BoardStatus::Empty(
            "Every project with runs is hidden — open Projects to show some.".into()
        )
    );
    draw(cx, window);
}

// ── Large lanes ──

#[gpui_kit::test]
fn a_lane_over_200_runs_renders_virtualized(cx: &mut TestAppContext) {
    let runs: Vec<AgentRun> = (0..=VIRTUAL_LANE_RUNS)
        .map(|i| {
            run(&format!("codex:{i:04}"), "big", |r| {
                if i % 2 == 0 {
                    live_idle(r);
                }
                r.progress = (i % 3 == 0).then(|| Progress {
                    status: Some("blocked".into()),
                    ..Default::default()
                });
            })
        })
        .chain([run("codex:small", "small", live_idle)])
        .collect();
    let (_, window, view) = loaded(cx, runs);
    assert!(read(cx, &view, |v| v.lane_is_virtual("big")));
    assert!(!read(cx, &view, |v| v.lane_is_virtual("small")));
    draw(cx, window);
}

// ── Pointer and keyboard ──

/// Click the element registered as `id` in the last frame.
fn click(cx: &mut TestAppContext, window: Window_, id: &str) {
    let id = gpui_kit::ElementId::Name(SharedString::from(id.to_string()));
    cx.update_window(window.into(), |_, window, cx| window.click(id, cx))
        .unwrap();
}

#[gpui_kit::test]
fn clicking_a_card_opens_the_pane_and_escape_closes_it(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", live_idle);
    let (fake, window, view) = loaded(cx, vec![a.clone()]);
    fake.on_get(&run_path("codex:a"), with_map(&a));
    click(cx, window, "agent-card-codex:a");
    cx.run_until_parked();
    assert_eq!(
        read(cx, &view, |v| v.inspected.clone()).as_deref(),
        Some("codex:a")
    );
    assert_eq!(fake.sent_to(Method::Get, &run_path("codex:a")).len(), 1);
    assert!(fake.sent_to(Method::Post, &open_path("codex:a")).is_empty());
    cx.update_window(window.into(), |_, window, cx| window.press("escape", cx))
        .unwrap();
    assert_eq!(read(cx, &view, |v| v.inspected.clone()), None);
}

#[gpui_kit::test]
fn the_card_iterm_button_opens_the_terminal_without_the_pane(cx: &mut TestAppContext) {
    let (fake, window, view) = loaded(cx, vec![run("codex:a", "api", |_| {})]);
    fake.on_post(
        &open_path("codex:a"),
        serde_json::json!({"action": "launched", "detail": "iTerm2", "command": "cd x && codex resume a"}),
    );
    // A lane with no live run starts collapsed.
    click(cx, window, "lane-header-api");
    click(cx, window, "agent-iterm-codex:a");
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Post, &open_path("codex:a")).len(), 1);
    assert_eq!(read(cx, &view, |v| v.inspected.clone()), None);
    assert_eq!(
        toast(cx, &view),
        Some((ToastKind::Success, "Resumed in a new iTerm2 tab".into()))
    );
}

#[gpui_kit::test]
fn the_pane_approve_button_types_the_answer(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", live_idle);
    let (fake, window, view) = loaded(cx, vec![a.clone()]);
    fake.on_get(&run_path("codex:a"), with_map(&a));
    fake.on_post(
        &approve_path("codex:a"),
        serde_json::json!({"action": "typed"}),
    );
    click(cx, window, "agent-card-codex:a");
    cx.run_until_parked();
    click(cx, window, "approve-1");
    cx.run_until_parked();
    assert_eq!(
        fake.sent_to(Method::Post, &approve_path("codex:a")).len(),
        1
    );
    assert_eq!(read(cx, &view, |v| v.pane.as_ref().unwrap().sent.len()), 1);
    draw(cx, window);
}

#[gpui_kit::test]
fn copy_map_puts_the_brief_on_the_clipboard(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", live_idle);
    let (fake, window, _view) = loaded(cx, vec![a.clone()]);
    fake.on_get(&run_path("codex:a"), with_map(&a));
    click(cx, window, "agent-card-codex:a");
    cx.run_until_parked();
    click(cx, window, "pane-copy-map");
    let text = cx
        .read_from_clipboard()
        .and_then(|c| c.text())
        .unwrap_or_default();
    assert!(
        text.starts_with("Session codex:a\nGoal: (not set)\nStatus: active"),
        "{text}"
    );
    assert!(
        text.contains("\\1 operator [SignOff] Merge change"),
        "{text}"
    );
}

#[gpui_kit::test]
fn the_pr_chip_opens_the_pr_in_the_browser(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", |r| {
        r.pr = Some(agents::PrLink {
            number: 7,
            url: "https://github.com/acme/api/pull/7".into(),
            repository: Some("acme/api".into()),
        })
    });
    let (_, window, view) = loaded(cx, vec![a]);
    click(cx, window, "lane-header-api");
    click(cx, window, "agent-pr-codex:a");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/acme/api/pull/7")
    );
    assert_eq!(
        read(cx, &view, |v| v.inspected.clone()),
        None,
        "the chip does not open the pane"
    );
}

#[gpui_kit::test]
fn a_pr_chip_with_a_non_web_url_opens_nothing(cx: &mut TestAppContext) {
    let a = run("codex:a", "api", |r| {
        r.pr = Some(agents::PrLink {
            number: 7,
            url: "file:///etc/passwd".into(),
            repository: Some("acme/api".into()),
        })
    });
    let (_, window, _) = loaded(cx, vec![a]);
    click(cx, window, "lane-header-api");
    click(cx, window, "agent-pr-codex:a");
    assert_eq!(cx.opened_url(), None);
}

#[gpui_kit::test]
fn select_mode_clicks_toggle_cards_and_feed_the_gather_dialog(cx: &mut TestAppContext) {
    let (fake, window, view) = loaded(
        cx,
        vec![
            run("codex:a", "api", |_| {}),
            run("codex:b", "api", live_idle),
        ],
    );
    fake.on_get(agents::SPACES_PATH, spaces());
    fake.on_post(
        agents::GATHER_PATH,
        serde_json::json!({"window_id": 7, "items": [{"id": "codex:a", "action": "resumed"}]}),
    );
    click(cx, window, "agents-select");
    click(cx, window, "agent-card-codex:a");
    click(cx, window, "agent-card-codex:b");
    click(cx, window, "agent-card-codex:b");
    assert_eq!(
        read(cx, &view, |v| v.selected.clone()),
        vec!["codex:a".to_string()]
    );
    assert_eq!(read(cx, &view, |v| v.inspected.clone()), None);
    click(cx, window, "gather-open");
    cx.run_until_parked();
    draw(cx, window);
    click(cx, window, "gather-confirm");
    cx.run_until_parked();
    let sent = fake.sent_to(Method::Post, agents::GATHER_PATH);
    assert_eq!(
        sent[0].body,
        Some(serde_json::json!({"ids": ["codex:a"], "close_old": true}))
    );
    assert!(read(cx, &view, |v| !v.selecting));
}

#[gpui_kit::test]
fn the_headless_toggle_reloads_from_a_click(cx: &mut TestAppContext) {
    let (fake, window, view) = loaded(cx, vec![]);
    fake.on_get(&list_path(true, false), response(vec![]));
    click(cx, window, "toggle-headless");
    cx.run_until_parked();
    assert!(read(cx, &view, |v| v.include_headless));
    assert_eq!(fake.sent_to(Method::Get, &list_path(true, false)).len(), 1);
}

#[gpui_kit::test]
fn a_lane_header_click_collapses_a_live_lane(cx: &mut TestAppContext) {
    let (_, window, view) = loaded(cx, vec![run("codex:a", "api", live_idle)]);
    let expanded = |cx: &mut TestAppContext| read(cx, &view, |v| v.lane_expanded(&v.lanes[0]));
    assert!(expanded(cx), "a live lane opens by default");
    click(cx, window, "lane-header-api");
    assert!(!expanded(cx));
}

#[gpui_kit::test]
fn the_projects_popover_hides_and_shows_lanes(cx: &mut TestAppContext) {
    let (_, window, view) = loaded(
        cx,
        vec![
            run("codex:a", "api", |_| {}),
            run("codex:b", "web", live_idle),
            run("codex:c", "cli", |_| {}),
        ],
    );
    let hidden = |cx: &mut TestAppContext| {
        let mut h: Vec<String> = read(cx, &view, |v| v.hidden.iter().cloned().collect());
        h.sort();
        h
    };
    click(cx, window, "project-filter-button");
    draw(cx, window);
    click(cx, window, "project-option-api");
    assert_eq!(hidden(cx), vec!["api"]);
    click(cx, window, "project-only-web");
    assert_eq!(hidden(cx), vec!["api", "cli"]);
    click(cx, window, "filter-all");
    assert!(hidden(cx).is_empty());
    click(cx, window, "filter-live");
    assert_eq!(hidden(cx), vec!["api", "cli"]);
    click(cx, window, "filter-none");
    assert_eq!(hidden(cx), vec!["api", "cli", "web"]);
    assert_eq!(
        read(cx, &view, |v| v.status()),
        BoardStatus::Empty(
            "Every project with runs is hidden — open Projects to show some.".into()
        )
    );
}

// ── Session search ──

fn search(cx: &mut TestAppContext, view: &Entity<AgentsView>) -> Entity<SessionSearch> {
    read(cx, view, |v| v.search.clone())
        .and_then(|s| s.upgrade())
        .expect("search open")
}

fn press(cx: &mut TestAppContext, window: Window_, key: &str) {
    cx.update_window(window.into(), |_, window, cx| window.press(key, cx))
        .unwrap();
}

fn type_text(cx: &mut TestAppContext, window: Window_, text: &str) {
    cx.update_window(window.into(), |_, window, cx| window.input(text, cx))
        .unwrap();
}

fn hit_ids(cx: &mut TestAppContext, s: &Entity<SessionSearch>) -> Vec<String> {
    cx.read(|cx| s.read(cx).hit_runs().map(|r| r.id.clone()).collect())
}

/// A board on `codex:a` (live, billing) and `codex:b`; the search's full
/// list adds the stale `codex:old`.
fn search_setup(cx: &mut TestAppContext) -> (Arc<FakeKernel>, Window_, Entity<AgentsView>) {
    let a = run("codex:a", "api", |r| {
        live_idle(r);
        r.goal = Some("Fix billing rounding".into());
    });
    let b = run("codex:b", "web", |r| {
        r.last_prompt = Some("tidy the css".into())
    });
    let old = run("codex:old", "api", |r| {
        r.stale = true;
        r.goal = Some("Rotate the signing key".into());
    });
    let (fake, window, view) = loaded(cx, vec![a.clone(), b.clone()]);
    fake.on_get(&list_path(true, true), response(vec![a, b, old]));
    (fake, window, view)
}

#[gpui_kit::test]
fn typing_on_the_board_opens_the_search_and_enter_goes_to_the_session(cx: &mut TestAppContext) {
    let (fake, window, view) = search_setup(cx);
    fake.on_post(
        &open_path("codex:a"),
        serde_json::json!({"action": "focused", "detail": "iTerm2"}),
    );
    press(cx, window, "b");
    assert!(has_dialog(cx, window));
    let s = search(cx, &view);
    assert_eq!(cx.read(|cx| s.read(cx).query(cx)), "b");
    type_text(cx, window, "illing");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| s.read(cx).query(cx)), "billing");
    assert_eq!(hit_ids(cx, &s), ["codex:a"]);
    press(cx, window, "enter");
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Post, &open_path("codex:a")).len(), 1);
    assert!(!has_dialog(cx, window));
}

#[gpui_kit::test]
fn cmd_k_searches_stale_runs_and_shift_enter_shows_the_map(cx: &mut TestAppContext) {
    let (fake, window, view) = search_setup(cx);
    let old = run("codex:old", "api", |r| {
        r.stale = true;
        r.goal = Some("Rotate the signing key".into());
    });
    fake.on_get(&run_path("codex:old"), with_map(&old));
    press(cx, window, "cmd-k");
    let s = search(cx, &view);
    assert!(!cx.read(|cx| s.read(cx).complete));
    cx.run_until_parked();
    assert!(cx.read(|cx| s.read(cx).complete));
    assert_eq!(fake.sent_to(Method::Get, &list_path(true, true)).len(), 1);
    type_text(cx, window, "signing");
    assert_eq!(hit_ids(cx, &s), ["codex:old"]);
    press(cx, window, "shift-enter");
    cx.run_until_parked();
    assert!(!has_dialog(cx, window));
    assert!(
        fake.sent_to(Method::Post, &open_path("codex:old"))
            .is_empty()
    );
    assert_eq!(
        read(cx, &view, |v| v.inspected.clone()).as_deref(),
        Some("codex:old")
    );
    // The board does not list the stale run; the pane shows its own copy.
    assert_eq!(
        read(cx, &view, |v| v.run("codex:old").map(|r| r.id.clone())).as_deref(),
        Some("codex:old")
    );
    draw(cx, window);
}

#[gpui_kit::test]
fn arrow_keys_move_the_selection_and_a_click_opens_a_result(cx: &mut TestAppContext) {
    let (fake, window, view) = search_setup(cx);
    fake.on_post(
        &open_path("codex:b"),
        serde_json::json!({"action": "launched", "detail": "iTerm2", "command": "x"}),
    );
    click(cx, window, "agents-search");
    cx.run_until_parked();
    let s = search(cx, &view);
    // Empty query: the live run first, then the newest.
    assert_eq!(hit_ids(cx, &s)[0], "codex:a");
    press(cx, window, "down");
    press(cx, window, "down");
    press(cx, window, "down");
    press(cx, window, "up");
    assert_eq!(cx.read(|cx| s.read(cx).selected), 1);
    draw(cx, window);
    click(cx, window, "search-hit-codex:b");
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Post, &open_path("codex:b")).len(), 1);
    assert!(!has_dialog(cx, window));
}

#[gpui_kit::test]
fn a_failed_full_list_keeps_searching_the_board_runs(cx: &mut TestAppContext) {
    let (fake, window, view) = loaded(cx, vec![run("codex:a", "api", |_| {})]);
    fake.fail(Method::Get, &list_path(true, true), 500, "500: boom");
    press(cx, window, "cmd-f");
    cx.run_until_parked();
    let s = search(cx, &view);
    assert!(!cx.read(|cx| s.read(cx).complete));
    assert_eq!(hit_ids(cx, &s), ["codex:a"]);
    draw(cx, window);
}

#[gpui_kit::test]
fn the_board_with_both_toggles_on_searches_its_own_list(cx: &mut TestAppContext) {
    let (fake, window, view) = loaded(cx, vec![run("codex:a", "api", |_| {})]);
    fake.on_get(
        &list_path(true, true),
        response(vec![run("codex:a", "api", |_| {})]),
    );
    with_view(cx, window, &view, |v, _, cx| {
        v.set_include_headless(true, cx);
        v.set_include_stale(true, cx);
    });
    cx.run_until_parked();
    let before = fake.sent_to(Method::Get, &list_path(true, true)).len();
    press(cx, window, "x");
    cx.run_until_parked();
    let s = search(cx, &view);
    assert!(cx.read(|cx| s.read(cx).complete));
    assert_eq!(
        fake.sent_to(Method::Get, &list_path(true, true)).len(),
        before
    );
}

#[gpui_kit::test]
fn typing_after_a_toolbar_click_opens_the_search_but_not_in_the_projects_filter(
    cx: &mut TestAppContext,
) {
    let (_, window, view) = search_setup(cx);
    click(cx, window, "project-filter-button");
    draw(cx, window);
    click(cx, window, "project-filter-input");
    press(cx, window, "a");
    assert!(!has_dialog(cx, window));
    press(cx, window, "escape");
    click(cx, window, "toggle-headless");
    press(cx, window, "a");
    assert!(has_dialog(cx, window));
    press(cx, window, "escape");
    cx.run_until_parked();
    assert!(!has_dialog(cx, window));
    assert_eq!(read(cx, &view, |v| v.status()), BoardStatus::Lanes(2));
}
