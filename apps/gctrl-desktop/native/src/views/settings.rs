//! Settings → macOS Spaces (`/settings/macos-spaces`): the port of the SPA's
//! `MacosSpacesPage`. It shows the Accessibility permission with a button
//! that asks the kernel to show the system prompt, the driver's capabilities,
//! and the Mission Control Spaces with their labels. A label is edited in
//! place: Enter or leaving the field saves it, Escape cancels, an empty
//! value saves nothing. Each Space other than the current one has a switch
//! action. The view polls every 5 s, so a permission granted in System
//! Settings appears without a manual refresh.

use crate::kernel::api::macos::{self as api, Os, Permission, PlatformHealth, Space};
use crate::kernel::{self, KernelError};
use crate::shell::{Nav, toast};
use crate::ui::{self, hue};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TestSupportExt as _, Window, div, px,
};
use std::time::Duration;

pub const POLL_EVERY: Duration = Duration::from_secs(5);

/// The capabilities driver-macos can report, in display order.
pub const CAPABILITIES: [&str; 5] = [
    "spaces",
    "notifications",
    "login_items",
    "power",
    "screen_capture",
];

/// A Space label being edited.
struct Rename {
    id: u64,
    input: Entity<InputState>,
    /// A save is in flight.
    saving: bool,
    _events: Subscription,
}

/// Shows a toast for the first failure of a poll, not for each repeat. A
/// success clears it.
#[derive(Default)]
struct ErrorLatch(Option<String>);

impl ErrorLatch {
    fn report(&mut self, e: &KernelError, window: &mut Window, cx: &mut App) {
        let message = e.message();
        if self.0.as_deref() != Some(message.as_str()) {
            toast::kernel_error(window, cx, e);
        }
        self.0 = Some(message);
    }
}

pub struct SettingsView {
    _nav: Nav,
    health: Option<PlatformHealth>,
    spaces: Option<Vec<Space>>,
    /// The last load's error while nothing has loaded.
    load_error: Option<String>,
    poll_errors: ErrorLatch,
    prompting: bool,
    renaming: Option<Rename>,
    /// The Space a switch request is in flight for.
    switching: Option<u64>,
    refresh_task: Option<Task<()>>,
    _poll: Task<()>,
}

impl SettingsView {
    pub fn new(nav: Nav, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                if this
                    .update_in(cx, |this, window, cx| this.refresh(window, cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(POLL_EVERY).await;
            }
        });
        Self {
            _nav: nav,
            health: None,
            spaces: None,
            load_error: None,
            poll_errors: ErrorLatch::default(),
            prompting: false,
            renaming: None,
            switching: None,
            refresh_task: None,
            _poll: poll,
        }
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_task = Some(kernel::run_in(
            window,
            cx,
            |k| Ok((api::health(k)?, api::spaces(k)?)),
            |this, result, window, cx| {
                match result {
                    Ok((health, spaces)) => {
                        this.health = Some(health);
                        this.spaces = Some(spaces);
                        this.load_error = None;
                        this.poll_errors.0 = None;
                    }
                    Err(e) => {
                        if this.health.is_none() {
                            this.load_error = Some(e.message());
                        }
                        this.poll_errors.report(&e, window, cx);
                    }
                }
                cx.notify();
            },
        ));
    }

    fn grant_accessibility(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompting {
            return;
        }
        self.prompting = true;
        cx.notify();
        kernel::run_in(
            window,
            cx,
            api::prompt_accessibility,
            |this, result, window, cx| {
                this.prompting = false;
                match result {
                    Ok(r) => {
                        if let Some(h) = this.health.as_mut() {
                            h.permissions.accessibility = Some(r.accessibility);
                        }
                        this.refresh(window, cx);
                    }
                    Err(e) => toast::kernel_error(window, cx, &e),
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn start_rename(&mut self, space: &Space, window: &mut Window, cx: &mut Context<Self>) {
        let current = space.name.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(space.system_label.clone())
                .default_value(current)
        });
        let id = space.id;
        let events = cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.commit_rename(id, window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.renaming = Some(Rename {
            id,
            input,
            saving: false,
            _events: events,
        });
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        self.renaming = None;
        cx.notify();
    }

    /// Save the edited label of Space `id`. A blank value closes the editor
    /// without a request; a failed save keeps it open.
    fn commit_rename(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = self.renaming.as_mut().filter(|r| r.id == id) else {
            return;
        };
        if rename.saving {
            return;
        }
        let value = rename.input.read(cx).value().trim().to_string();
        if value.is_empty() {
            self.cancel_rename(cx);
            return;
        }
        rename.saving = true;
        let name = value.clone();
        kernel::run_in(
            window,
            cx,
            move |k| api::name(k, id, &name),
            move |this, result, window, cx| {
                match result {
                    Ok(()) => {
                        if this.renaming.as_ref().is_some_and(|r| r.id == id) {
                            this.renaming = None;
                        }
                        if let Some(s) = this.space_mut(id) {
                            s.name = Some(value);
                        }
                        this.refresh(window, cx);
                    }
                    Err(e) => {
                        if let Some(r) = this.renaming.as_mut().filter(|r| r.id == id) {
                            r.saving = false;
                        }
                        toast::kernel_error(window, cx, &e);
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn clear_name(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        kernel::run_in(
            window,
            cx,
            move |k| api::unname(k, id),
            move |this, result, window, cx| {
                match result {
                    Ok(()) => {
                        if let Some(s) = this.space_mut(id) {
                            s.name = None;
                        }
                        this.refresh(window, cx);
                    }
                    Err(e) => toast::kernel_error(window, cx, &e),
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn switch_to(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.switching.is_some() {
            return;
        }
        self.switching = Some(id);
        cx.notify();
        kernel::run_in(
            window,
            cx,
            move |k| api::switch_to(k, id),
            move |this, result, window, cx| {
                this.switching = None;
                match result {
                    Ok(()) => this.refresh(window, cx),
                    Err(e) => toast::kernel_error(window, cx, &e),
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn space_mut(&mut self, id: u64) -> Option<&mut Space> {
        self.spaces.as_mut()?.iter_mut().find(|s| s.id == id)
    }
}

// ───────────────────────── rendering ─────────────────────────

fn heading() -> impl IntoElement {
    div()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hue::zinc(200))
        .child("macOS Spaces")
}

fn small(text: impl Into<SharedString>, color: gpui_kit::Hsla) -> gpui_kit::Div {
    div().text_xs().text_color(color).child(text.into())
}

impl SettingsView {
    fn permission_card(&self, status: Permission, cx: &mut Context<Self>) -> AnyElement {
        if status == Permission::Granted {
            return div()
                .id("ax-granted")
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py_3()
                .border_1()
                .border_color(hue::emerald().opacity(0.3))
                .bg(hue::emerald().opacity(0.08))
                .child(small("✓ GRANTED", hue::emerald()).font_weight(FontWeight::BOLD))
                .child(small(
                    "Accessibility permission active — overlay renderer can draw labels.",
                    hue::zinc(400),
                ))
                .test_support()
                .into_any_element();
        }
        let not_promptable = status == Permission::NotPromptable;
        div()
            .id("ax-cta")
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .border_1()
            .border_color(hue::zinc(700))
            .bg(hue::zinc(900).opacity(0.6))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_3()
                    .child(small("PERMISSION REQUIRED", hue::amber()).font_weight(FontWeight::BOLD))
                    .child(small(
                        format!("accessibility · {}", status.as_str()),
                        hue::zinc(500),
                    )),
            )
            .child(small(
                "Named Mission Control Spaces requires Accessibility permission. \
                 Without it gctrl cannot draw labels on top of Mission Control.",
                hue::zinc(400),
            ))
            .child(
                div().child(
                    Button::new("grant-accessibility")
                        .label(if self.prompting {
                            "PROMPTING…"
                        } else {
                            "GRANT ACCESSIBILITY"
                        })
                        .outline()
                        .success()
                        .disabled(self.prompting || not_promptable)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.grant_accessibility(window, cx)),
                        ),
                ),
            )
            .when(not_promptable, |d| {
                d.child(small(
                    "The system can't surface the prompt automatically — open System Settings → \
                     Privacy & Security → Accessibility and add gctrl manually.",
                    hue::zinc(500),
                ))
            })
            .test_support()
            .into_any_element()
    }

    fn capability_rows(health: &PlatformHealth) -> impl IntoElement {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .text_xs()
            .children(CAPABILITIES.iter().map(|cap| {
                let on = health.has(cap);
                div()
                    .id(SharedString::from(format!("capability-{cap}")))
                    .text_color(if on { hue::emerald() } else { hue::zinc(600) })
                    .child(format!("{cap}.{}", if on { "on" } else { "off" }))
                    .test_support()
            }))
            .when(health.version_skew, |d| {
                d.child(
                    div()
                        .id("version-skew")
                        .text_color(hue::amber())
                        .child("version_skew · layout fixture mismatch — overlay disabled")
                        .test_support(),
                )
            })
    }

    fn space_row(&self, s: &Space, cx: &mut Context<Self>) -> AnyElement {
        let editing = self.renaming.as_ref().filter(|r| r.id == s.id);
        let id = s.id;
        let label: AnyElement =
            match editing {
                Some(r) => div()
                    .flex_1()
                    .on_action(cx.listener(|this, _: &Escape, _, cx| this.cancel_rename(cx)))
                    .child(Input::new(&r.input).id("rename").small())
                    .into_any_element(),
                None => {
                    let space = s.clone();
                    div()
                        .id("name")
                        .flex_1()
                        .text_sm()
                        .cursor_pointer()
                        .when_some(s.name.clone(), |d, name| {
                            d.text_color(hue::zinc(200)).child(name)
                        })
                        .when(s.name.is_none(), |d| {
                            d.italic().text_color(hue::zinc(600)).child("click to name")
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_rename(&space, window, cx)
                        }))
                        .test_support()
                        .into_any_element()
                }
            };
        div()
            .id(SharedString::from(format!("space-row-{}", s.index)))
            .flex()
            .items_center()
            .gap_4()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(hue::zinc(800))
            .hover(|st| st.bg(hue::zinc(900).opacity(0.4)))
            .child(
                div()
                    .w(px(96.))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(hue::zinc(500))
                    .child(s.system_label.clone()),
            )
            .child(label)
            .when(s.is_current, |d| {
                d.child(
                    div()
                        .id("current")
                        .text_size(px(10.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(hue::emerald())
                        .child("CURRENT")
                        .test_support(),
                )
            })
            .when(s.name.is_some() && editing.is_none(), |d| {
                d.child(
                    Button::new("clear")
                        .label("CLEAR")
                        .ghost()
                        .xsmall()
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.clear_name(id, window, cx)),
                        ),
                )
            })
            .when(!s.is_current, |d| {
                let switching = self.switching == Some(id);
                d.child(
                    Button::new("switch")
                        .label("SWITCH")
                        .ghost()
                        .xsmall()
                        .loading(switching)
                        .disabled(self.switching.is_some())
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.switch_to(id, window, cx)),
                        ),
                )
            })
            .test_support()
            .into_any_element()
    }

    fn spaces_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let spaces = self.spaces.as_ref()?;
        if spaces.is_empty() {
            return Some(
                div()
                    .id("spaces-empty")
                    .child(small(
                        "No labels yet. Spaces appear here once you name them.",
                        hue::zinc(500),
                    ))
                    .test_support()
                    .into_any_element(),
            );
        }
        Some(
            div()
                .id("spaces-list")
                .flex()
                .flex_col()
                .border_1()
                .border_color(hue::zinc(800))
                .children(spaces.iter().map(|s| self.space_row(s, cx)))
                .test_support()
                .into_any_element(),
        )
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .flex()
            .flex_col()
            .size_full()
            .child(ui::page_header("Settings", div()));
        let Some(health) = &self.health else {
            let state = match &self.load_error {
                Some(message) => div()
                    .id("macos-error")
                    .child(ui::error_state(
                        message.clone(),
                        cx.listener(|this, _, window, cx| this.refresh(window, cx)),
                    ))
                    .test_support()
                    .into_any_element(),
                None => div()
                    .id("macos-starting")
                    .child(ui::kernel_starting())
                    .test_support()
                    .into_any_element(),
            };
            return page.child(state);
        };
        let body = div().flex().flex_col().gap_6().p_6().max_w(px(768.));
        let body = if health.os != Os::Macos {
            body.child(heading()).child(
                div()
                    .id("macos-unsupported")
                    .child(small(
                        format!(
                            "Named Mission Control Spaces are macOS-only. The kernel is running \
                             on {}; this panel stays empty.",
                            health.os.as_str()
                        ),
                        hue::zinc(500),
                    ))
                    .test_support(),
            )
        } else {
            let status = health
                .permissions
                .accessibility
                .unwrap_or(Permission::NotRequested);
            body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(heading())
                    .child(small(
                        "Named Mission Control Spaces — labels appear over thumbnails when you \
                     enter Mission Control.",
                        hue::zinc(500),
                    )),
            )
            .child(self.permission_card(status, cx))
            .child(Self::capability_rows(health))
            .children(self.spaces_list(cx))
        };
        page.child(
            div()
                .id("settings-scroll")
                .flex_1()
                .min_h_0()
                .child(body)
                .overflow_y_scrollbar(),
        )
    }
}

#[cfg(test)]
mod tests;
