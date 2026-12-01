//! View tests for Settings → macOS Spaces against a `FakeKernel`.

use super::*;
use crate::kernel::Method;
use crate::kernel::fake::FakeKernel;
use crate::testing;
use gpui_kit::base::Root;
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{TestAppContext, WindowHandle};
use serde_json::{Value, json};
use std::sync::Arc;

fn health(accessibility: &str, capabilities: &[&str]) -> Value {
    json!({
        "os": "macos",
        "version": "26.2",
        "capabilities": capabilities,
        "permissions": {"accessibility": accessibility, "notifications": null, "screen_recording": null},
        "version_skew": false,
    })
}

fn space(id: u64, index: u32, name: Option<&str>, current: bool) -> Value {
    json!({
        "id": id,
        "display_id": 0,
        "display_uuid": "00000000-0000-4000-8000-0000000000d1",
        "index": index,
        "kind": "user",
        "name": name,
        "system_label": format!("Desktop {index}"),
        "is_current": current,
    })
}

/// Three Spaces: 1 (id 5, current), 2 (id 7, named "Focus"), 3 (id 6).
fn kernel(accessibility: &str) -> Arc<FakeKernel> {
    let fake = Arc::new(FakeKernel::new());
    fake.on_get(api::HEALTH_PATH, health(accessibility, &["power"]));
    fake.on_get(
        api::SPACES_PATH,
        json!([
            space(5, 1, None, true),
            space(7, 2, Some("Focus"), false),
            space(6, 3, None, false),
        ]),
    );
    fake
}

fn open(
    cx: &mut TestAppContext,
    fake: Arc<FakeKernel>,
) -> (WindowHandle<Root>, Entity<SettingsView>) {
    testing::init(cx, fake);
    let opened = testing::open_view(cx, |window, cx| {
        SettingsView::new(Nav::detached(), window, cx)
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

#[gpui_kit::test]
fn shows_kernel_starting_then_permission_capabilities_and_spaces(cx: &mut TestAppContext) {
    let fake = kernel("denied");
    testing::init(cx, fake.clone());
    let (window, _) = testing::open_view(cx, |window, cx| {
        SettingsView::new(Nav::detached(), window, cx)
    });
    frame(cx, window, |window, _| {
        assert!(window.try_find("macos-starting").is_some());
    });
    cx.run_until_parked();
    frame(cx, window, |window, _| {
        assert!(window.try_find("macos-starting").is_none());
        assert!(window.try_find("ax-cta").is_some());
        assert!(window.try_find("ax-granted").is_none());
        assert_ne!(window.find("grant-accessibility").disabled(), Some(true));
        assert!(window.try_find("capability-spaces").is_some());
        assert!(window.try_find("capability-power").is_some());
        assert!(window.try_find("version-skew").is_none());
        assert!(window.try_find("space-row-1").is_some());
        assert!(window.try_find("space-row-3").is_some());
        // The current Space has no switch action; the others do.
        assert!(window.within("space-row-1").try_find("current").is_some());
        assert!(window.within("space-row-1").try_find("switch").is_none());
        assert!(window.within("space-row-2").try_find("switch").is_some());
        // Only a named Space can be cleared.
        assert!(window.within("space-row-2").try_find("clear").is_some());
        assert!(window.within("space-row-3").try_find("clear").is_none());
    });
    assert_eq!(fake.sent_to(Method::Get, api::HEALTH_PATH).len(), 1);
    assert_eq!(fake.sent_to(Method::Get, api::SPACES_PATH).len(), 1);
    assert_eq!(toasts(cx, window), 0);
}

#[gpui_kit::test]
fn error_state_with_retry_before_any_data(cx: &mut TestAppContext) {
    let fake = Arc::new(FakeKernel::new());
    fake.fail(Method::Get, api::HEALTH_PATH, 502, "");
    let (window, view) = open(cx, fake.clone());
    frame(cx, window, |window, _| {
        assert!(window.try_find("macos-error").is_some());
    });
    cx.update(|cx| assert_eq!(view.read(cx).load_error.as_deref(), Some("HTTP 502")));
    assert_eq!(toasts(cx, window), 1);

    fake.on_get(api::HEALTH_PATH, health("granted", &["spaces"]));
    fake.on_get(api::SPACES_PATH, json!([]));
    frame(cx, window, |window, cx| {
        window.within("macos-error").click("retry", cx)
    });
    cx.run_until_parked();
    frame(cx, window, |window, _| {
        assert!(window.try_find("macos-error").is_none());
        assert!(window.try_find("ax-granted").is_some());
        assert!(window.try_find("spaces-empty").is_some());
    });
}

#[gpui_kit::test]
fn polls_every_5s_and_keeps_data_when_a_poll_fails(cx: &mut TestAppContext) {
    let fake = kernel("denied");
    let (window, _) = open(cx, fake.clone());
    let polls = |fake: &FakeKernel| fake.sent_to(Method::Get, api::HEALTH_PATH).len();
    assert_eq!(polls(&fake), 1);
    cx.executor().advance_clock(Duration::from_secs(4));
    cx.run_until_parked();
    assert_eq!(polls(&fake), 1);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(polls(&fake), 2);

    fake.fail(Method::Get, api::SPACES_PATH, 500, "cgs unavailable");
    cx.executor().advance_clock(POLL_EVERY);
    cx.run_until_parked();
    frame(cx, window, |window, _| {
        assert!(
            window.try_find("space-row-1").is_some(),
            "last good data stays"
        );
        assert!(window.try_find("macos-error").is_none());
    });
    assert_eq!(toasts(cx, window), 1);
}

#[gpui_kit::test]
fn granted_not_promptable_and_other_os_states(cx: &mut TestAppContext) {
    let fake = kernel("granted");
    let (window, _) = open(cx, fake.clone());
    frame(cx, window, |window, _| {
        assert!(window.try_find("ax-granted").is_some());
        assert!(window.try_find("grant-accessibility").is_none());
    });

    fake.on_get(api::HEALTH_PATH, health("not_promptable", &["spaces"]));
    cx.executor().advance_clock(POLL_EVERY);
    cx.run_until_parked();
    frame(cx, window, |window, _| {
        assert_eq!(window.find("grant-accessibility").disabled(), Some(true));
    });

    let mut skewed = health("granted", &["spaces"]);
    skewed["version_skew"] = json!(true);
    fake.on_get(api::HEALTH_PATH, skewed);
    cx.executor().advance_clock(POLL_EVERY);
    cx.run_until_parked();
    frame(cx, window, |window, _| {
        assert!(window.try_find("version-skew").is_some());
    });

    let mut linux = health("not_requested", &[]);
    linux["os"] = json!("linux");
    fake.on_get(api::HEALTH_PATH, linux);
    cx.executor().advance_clock(POLL_EVERY);
    cx.run_until_parked();
    frame(cx, window, |window, _| {
        assert!(window.try_find("macos-unsupported").is_some());
        assert!(window.try_find("spaces-list").is_none());
    });
}

#[gpui_kit::test]
fn grant_button_posts_the_accessibility_prompt(cx: &mut TestAppContext) {
    let fake = kernel("not_requested");
    fake.on_post(api::PROMPT_PATH, json!({"accessibility": "granted"}));
    let (window, view) = open(cx, fake.clone());
    frame(cx, window, |window, cx| {
        window.click("grant-accessibility", cx)
    });
    cx.update(|cx| assert!(view.read(cx).prompting));
    cx.run_until_parked();
    let sent = fake.sent_to(Method::Post, api::PROMPT_PATH);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        fake.sent_to(Method::Get, api::HEALTH_PATH).len(),
        2,
        "the prompt refreshes"
    );
    cx.update(|cx| assert!(!view.read(cx).prompting));
}

#[gpui_kit::test]
fn rename_saves_on_enter(cx: &mut TestAppContext) {
    let fake = kernel("granted");
    let path = api::name_path(5);
    fake.on_post(&path, Value::Null);
    let (window, view) = open(cx, fake.clone());
    frame(cx, window, |window, cx| {
        window.within("space-row-1").click("name", cx);
    });
    frame(cx, window, |window, cx| {
        assert!(window.within("space-row-1").try_find("rename").is_some());
        window.input("  Deep work ", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    let sent = fake.sent_to(Method::Post, &path);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].body, Some(json!({"name": "Deep work"})));
    cx.update(|cx| {
        let v = view.read(cx);
        assert!(v.renaming.is_none());
        assert_eq!(
            v.spaces.as_ref().unwrap()[0].name,
            None,
            "refreshed from the kernel"
        );
    });
    frame(cx, window, |window, _| {
        assert!(window.within("space-row-1").try_find("rename").is_none());
    });
}

#[gpui_kit::test]
fn rename_escape_and_blank_send_nothing(cx: &mut TestAppContext) {
    let fake = kernel("granted");
    let (window, view) = open(cx, fake.clone());
    frame(cx, window, |window, cx| {
        window.within("space-row-3").click("name", cx)
    });
    frame(cx, window, |window, cx| {
        window.input("Scratch", cx);
        window.press("escape", cx);
    });
    cx.run_until_parked();
    cx.update(|cx| assert!(view.read(cx).renaming.is_none()));

    frame(cx, window, |window, cx| {
        window.within("space-row-3").click("name", cx)
    });
    frame(cx, window, |window, cx| {
        window.input("   ", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    cx.update(|cx| assert!(view.read(cx).renaming.is_none()));
    assert!(fake.sent_to(Method::Post, &api::name_path(6)).is_empty());
}

#[gpui_kit::test]
fn rename_failure_keeps_the_editor_open(cx: &mut TestAppContext) {
    let fake = kernel("granted");
    let path = api::name_path(6);
    fake.fail(
        Method::Post,
        &path,
        503,
        r#"{"error":"storage unavailable"}"#,
    );
    let (window, view) = open(cx, fake.clone());
    frame(cx, window, |window, cx| {
        window.within("space-row-3").click("name", cx)
    });
    frame(cx, window, |window, cx| {
        window.input("Inbox", cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Post, &path).len(), 1);
    cx.update(|cx| {
        let v = view.read(cx);
        let r = v.renaming.as_ref().expect("editor stays open");
        assert_eq!(r.id, 6);
        assert!(!r.saving);
    });
    assert_eq!(toasts(cx, window), 1);
}

#[gpui_kit::test]
fn clear_deletes_the_label(cx: &mut TestAppContext) {
    let fake = kernel("granted");
    let path = api::name_path(7);
    fake.on(Method::Delete, &path, Value::Null);
    let (window, _) = open(cx, fake.clone());
    frame(cx, window, |window, cx| {
        window.within("space-row-2").click("clear", cx)
    });
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Delete, &path).len(), 1);
    assert_eq!(fake.sent_to(Method::Get, api::SPACES_PATH).len(), 2);
}

#[gpui_kit::test]
fn switch_posts_and_surfaces_kernel_errors(cx: &mut TestAppContext) {
    let fake = kernel("granted");
    let ok = api::switch_path(7);
    let unsupported = api::switch_path(6);
    fake.on_post(&ok, Value::Null);
    fake.fail(
        Method::Post,
        &unsupported,
        501,
        r#"{"error":"unsupported on this platform / version: spaces.switch_to"}"#,
    );
    let (window, view) = open(cx, fake.clone());
    frame(cx, window, |window, cx| {
        window.within("space-row-2").click("switch", cx)
    });
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Post, &ok).len(), 1);
    assert_eq!(fake.sent_to(Method::Get, api::SPACES_PATH).len(), 2);
    assert_eq!(toasts(cx, window), 0);

    frame(cx, window, |window, cx| {
        window.within("space-row-3").click("switch", cx)
    });
    cx.run_until_parked();
    assert_eq!(fake.sent_to(Method::Post, &unsupported).len(), 1);
    assert_eq!(toasts(cx, window), 1);
    cx.update(|cx| assert_eq!(view.read(cx).switching, None));
}
