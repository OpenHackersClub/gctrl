//! Toasts: 4 s, bottom right, one per message. Kernel errors show the
//! kernel's error text without its `NNN: ` prefix (desktop-gpui.md § Kernel
//! Client, rule 5).

use crate::kernel::KernelError;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, SharedString, Window};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub const SHOW_FOR: Duration = Duration::from_secs(4);

struct Toast;

static NEXT: AtomicU64 = AtomicU64::new(0);

fn push(window: &mut Window, cx: &mut App, note: Notification) {
    let key: SharedString = format!("toast-{}", NEXT.fetch_add(1, Ordering::Relaxed)).into();
    window.push_notification(note.id1::<Toast>(key.clone()).autohide(false), cx);
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(SHOW_FOR).await;
            cx.update(|window, cx| window.remove_notification1::<Toast>(key, cx))
                .ok();
        })
        .detach();
}

pub fn success(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    push(window, cx, Notification::success(text));
}

pub fn error(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    push(window, cx, Notification::error(text));
}

pub fn info(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    push(window, cx, Notification::info(text));
}

pub fn kernel_error(window: &mut Window, cx: &mut App, e: &KernelError) {
    error(window, cx, e.message());
}
