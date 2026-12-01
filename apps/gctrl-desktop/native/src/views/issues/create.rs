//! The create-issue form (`CreateIssueDialog`): title, description,
//! priority and comma-separated labels. The board opens it in a dialog and
//! posts the draft.

use super::style::Priority;
use crate::ui::hue;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div, px,
};
use std::rc::Rc;

/// What the form submits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueDraft {
    pub title: String,
    pub description: Option<String>,
    pub priority: Priority,
    pub labels: Vec<String>,
}

impl IssueDraft {
    /// Trim the fields and split labels on commas, as the SPA does. `None`
    /// when the title is blank.
    pub fn parse(title: &str, description: &str, priority: Priority, labels: &str) -> Option<Self> {
        let title = title.trim();
        if title.is_empty() {
            return None;
        }
        let description = description.trim();
        Some(Self {
            title: title.to_string(),
            description: (!description.is_empty()).then(|| description.to_string()),
            priority,
            labels: labels
                .split(',')
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect(),
        })
    }
}

pub type SubmitFn = Rc<dyn Fn(IssueDraft, &mut Window, &mut App)>;
/// Closes the dialog that holds the form.
pub type CloseFn = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct CreateIssueForm {
    pub title: Entity<InputState>,
    pub description: Entity<TextareaState>,
    pub labels: Entity<InputState>,
    pub priority: Priority,
    pub submitting: bool,
    on_submit: SubmitFn,
    on_close: CloseFn,
    _subscriptions: Vec<Subscription>,
}

impl CreateIssueForm {
    pub fn new(
        on_submit: SubmitFn,
        on_close: CloseFn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("What needs to be done?"));
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Details, context, acceptance criteria...")
                .auto_grow(4, 10)
        });
        let labels = cx.new(|cx| {
            InputState::new(window, cx).placeholder("bug, frontend, auth (comma-separated)")
        });
        let watch = |cx: &mut Context<Self>, window: &mut Window, input: &Entity<InputState>| {
            cx.subscribe_in(
                input,
                window,
                |this, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => cx.notify(),
                },
            )
        };
        let subs = vec![watch(cx, window, &title), watch(cx, window, &labels)];
        Self {
            title,
            description,
            labels,
            priority: Priority::None,
            submitting: false,
            on_submit,
            on_close,
            _subscriptions: subs,
        }
    }

    pub fn draft(&self, cx: &App) -> Option<IssueDraft> {
        IssueDraft::parse(
            &self.title.read(cx).value(),
            &self.description.read(cx).value(),
            self.priority,
            &self.labels.read(cx).value(),
        )
    }

    /// Send the draft unless the title is blank or a submit is in flight.
    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        let Some(draft) = self.draft(cx) else {
            return;
        };
        self.submitting = true;
        cx.notify();
        (self.on_submit)(draft, window, cx);
    }

    pub fn set_submitting(&mut self, submitting: bool, cx: &mut Context<Self>) {
        self.submitting = submitting;
        cx.notify();
    }

    fn field(label: &'static str, input: impl IntoElement) -> Div {
        v_flex()
            .gap_1p5()
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(hue::zinc(500))
                    .child(SharedString::from(label.to_uppercase())),
            )
            .child(input)
    }
}

impl Focusable for CreateIssueForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.title.read(cx).focus_handle(cx)
    }
}

impl Render for CreateIssueForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.draft(cx).is_some() && !self.submitting;
        let priorities = h_flex().gap_1().children(Priority::ORDER.map(|p| {
            Button::new(SharedString::from(format!("priority-{}", p.as_str())))
                .label(p.toggle_label())
                .xsmall()
                .outline()
                .selected(self.priority == p)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.priority = p;
                    cx.notify();
                }))
        }));
        v_flex()
            .gap_4()
            .child(Self::field("Title *", Input::new(&self.title)))
            .child(Self::field("Description", Textarea::new(&self.description)))
            .child(Self::field("Priority", priorities))
            .child(Self::field("Labels", Input::new(&self.labels)))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(
                        Button::new("create-cancel")
                            .label("Cancel")
                            .ghost()
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| (this.on_close)(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("create-submit")
                            .label(if self.submitting {
                                "Creating…"
                            } else {
                                "Create issue"
                            })
                            .primary()
                            .small()
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_trims_and_splits_labels() {
        let d = IssueDraft::parse("  Fix login ", "  ", Priority::High, " bug, ,auth ,").unwrap();
        assert_eq!(d.title, "Fix login");
        assert_eq!(d.description, None);
        assert_eq!(d.priority, Priority::High);
        assert_eq!(d.labels, ["bug", "auth"]);
    }

    #[test]
    fn blank_title_is_no_draft() {
        assert_eq!(IssueDraft::parse("   ", "body", Priority::None, ""), None);
    }
}
