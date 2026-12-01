//! Evals tab: score lookup by name and the alert rules table. Rules refetch
//! when a session ends, because auto-scoring runs then.

use super::format;
use super::widgets::{self, MONO, col, col_w, note, panel, text};
use crate::kernel::api::analytics::{self as api, AlertRule, ScoreSummary, StreamEvent};
use crate::kernel::sse::{self, SseEvent};
use crate::kernel::{self, KernelError};
use crate::ui::{self, hue};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Div, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};

/// The state of the score lookup.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    Idle,
    Loading(String),
    Found(ScoreSummary),
    Failed { name: String, error: String },
}

pub struct EvalsTab {
    pub(crate) input: Entity<InputState>,
    pub(crate) lookup: Lookup,
    pub(crate) rules: Option<Vec<AlertRule>>,
    pub(crate) rules_error: Option<String>,
    window: AnyWindowHandle,
    _rules: Task<()>,
    _lookup: Task<()>,
    _stream: Task<()>,
    _input: Subscription,
}

impl EvalsTab {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("score name (e.g. tests_pass, quality)")
        });
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::PressEnter { .. } => this.submit(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        let stream = sse::subscribe(cx, api::STREAM_PATH, Self::on_stream);
        let mut tab = Self {
            input,
            lookup: Lookup::Idle,
            rules: None,
            rules_error: None,
            window: window.window_handle(),
            _rules: Task::ready(()),
            _lookup: Task::ready(()),
            _stream: stream,
            _input: sub,
        };
        tab.refresh(cx);
        tab
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self._rules = kernel::run(cx, api::alerts, |this, result, cx| {
            match result {
                Ok(r) => {
                    this.rules = Some(r);
                    this.rules_error = None;
                }
                Err(e) => this.rules_error = Some(fail(this.window, &e, cx)),
            }
            cx.notify();
        });
    }

    /// Look up the trimmed input; an empty input does nothing.
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        self.lookup(name, cx);
    }

    pub fn lookup(&mut self, name: String, cx: &mut Context<Self>) {
        self.lookup = Lookup::Loading(name.clone());
        let query = name.clone();
        self._lookup = kernel::run(
            cx,
            move |k| api::score(k, &query),
            move |this, result, cx| {
                this.lookup = match result {
                    Ok(s) => Lookup::Found(s),
                    Err(e) => Lookup::Failed {
                        name,
                        error: fail(this.window, &e, cx),
                    },
                };
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(crate) fn on_stream(&mut self, ev: SseEvent, cx: &mut Context<Self>) {
        if ev.is_replay_gap()
            || matches!(
                StreamEvent::from_sse(&ev),
                Some(StreamEvent::SessionEnded { .. })
            )
        {
            self.refresh(cx);
        }
    }

    fn render_lookup(&self, cx: &mut Context<Self>) -> Div {
        let empty_input = self.input.read(cx).value().trim().is_empty();
        let form = div()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_3()
            .border_y_1()
            .border_color(hue::zinc(800))
            .child(div().flex_1().child(Input::new(&self.input).small()))
            .child(
                Button::new("score-lookup")
                    .label("Lookup")
                    .small()
                    .disabled(empty_input)
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            );
        let muted = |s: String| {
            div()
                .text_sm()
                .font_family(MONO)
                .text_color(hue::zinc(500))
                .child(s)
        };
        let body = match &self.lookup {
            Lookup::Idle => {
                muted("Enter a score rule name to see pass/fail totals and rate.".into())
            }
            Lookup::Loading(_) => muted("Loading…".into()),
            Lookup::Failed { name, error } => div()
                .flex()
                .flex_col()
                .gap_1()
                .text_sm()
                .font_family(MONO)
                .child(
                    div()
                        .text_color(hue::rose())
                        .child(format!("No score named \"{name}\" — try another rule.")),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .text_color(hue::zinc(500))
                        .child("Common names:")
                        .child(widgets::code("tests_pass,"))
                        .child(widgets::code("quality,"))
                        .child(widgets::code("loop_detected."))
                        .child("Run")
                        .child(widgets::code("gctrl analytics scores"))
                        .child("for the full list."),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(hue::zinc(600))
                        .child(error.clone()),
                ),
            Lookup::Found(s) => {
                let rate = if s.pass_rate >= 0.9 {
                    hue::emerald()
                } else {
                    hue::amber()
                };
                div()
                    .flex()
                    .gap_3()
                    .child(widgets::tile("Pass", s.pass.to_string(), hue::emerald()))
                    .child(widgets::tile("Fail", s.fail.to_string(), hue::rose()))
                    .child(widgets::tile(
                        "Pass rate",
                        format::percent(s.pass_rate * 100.0),
                        rate,
                    ))
                    .child(widgets::tile(
                        "Avg value",
                        format!("{:.3}", s.avg_value),
                        hue::zinc(100),
                    ))
            }
        };
        panel("Score lookup", None)
            .child(form)
            .child(div().p_4().child(body))
    }

    fn render_rules(&self, cx: &mut Context<Self>) -> Div {
        let subtitle = self.rules.as_ref().map(|r| format::count(r.len(), "rule"));
        let card = panel("Alert rules", subtitle);
        match (&self.rules, &self.rules_error) {
            (None, Some(e)) => card.child(ui::error_state(
                format!("Failed to load alert rules: {e}"),
                cx.listener(|this, _, _, cx| this.refresh(cx)),
            )),
            (None, None) => card.child(ui::kernel_starting()),
            (Some(rules), _) if rules.is_empty() => {
                card.child(widgets::empty_row("No alert rules configured."))
            }
            (Some(rules), _) => card.child(widgets::table(
                &[
                    col_w("State", 96., false),
                    col("Name"),
                    col("Condition"),
                    col_w("Threshold", 96., true),
                    col("Action"),
                ],
                rules
                    .iter()
                    .map(|r| {
                        let state = if r.enabled {
                            ui::pill("● enabled", hue::emerald())
                        } else {
                            ui::pill("disabled", hue::zinc(400))
                        };
                        vec![
                            state.into_any_element(),
                            text(r.name.clone(), hue::zinc(200)),
                            text(r.condition_type.clone(), hue::zinc(400)),
                            text(r.threshold.to_string(), hue::zinc(300)),
                            text(r.action.clone(), hue::zinc(500)),
                        ]
                    })
                    .collect(),
            )),
        }
    }
}

fn fail(window: AnyWindowHandle, e: &KernelError, cx: &mut App) -> String {
    widgets::toast_error(window, e, cx);
    e.message()
}

impl Render for EvalsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("analytics-evals")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(self.render_lookup(cx))
                    .child(self.render_rules(cx))
                    .child(note(
                        "Firing/silenced state per rule and per-rule pass-rate trends land once the kernel grows a list_alert_events + score-name enumeration endpoint.",
                    )),
            )
    }
}
