//! The Tasks view: a filterable run list on the left and the selected run's
//! task graph on the right, left to right: goal, steps in order, and each
//! task, sub-agent and peer beside the step it started under.

use super::edges::{EdgeDraw, edge_layer};
use super::geometry::horizontal;
use super::model::{capture_counts, task_layout, task_model, task_runs, task_shape, task_tooltip};
use super::{cached, scroll_area};
use crate::kernel::api::agents::{AgentRun, TaskNode};
use crate::platform::external_url;
use crate::ui::{self, hue, time};
use crate::views::agents::AgentsView;
use crate::views::agents::lanes::card_headline;
use chrono::Utc;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};

const LIST_WIDTH: f32 = 340.;

/// Accent of a task node: its status, by kind.
fn node_color(n: &TaskNode) -> Hsla {
    let status = n.status.as_deref().unwrap_or("");
    match n.kind.as_str() {
        "handoff" => match status {
            "signoff" => hue::violet(),
            "ops" => hue::amber(),
            _ => hue::sky(),
        },
        "peer" => hue::sky(),
        "ref" => match status {
            "merged" => hue::violet(),
            "open" => hue::emerald(),
            "closed" => hue::zinc(500),
            _ => hue::zinc(400),
        },
        _ => match status {
            "completed" | "done" => hue::emerald(),
            "in_progress" | "running" | "active" | "handoff" => hue::amber(),
            "blocked" | "failed" | "error" => hue::rose(),
            "" | "pending" | "unknown" => hue::zinc(500),
            _ => hue::zinc(400),
        },
    }
}

/// Colour of a task edge by its kind.
fn edge_color(kind: &str) -> Hsla {
    match kind {
        "spawned" => hue::violet(),
        "blocks" => hue::rose(),
        "message" => hue::sky(),
        "handoff" => hue::amber(),
        "next" => hue::zinc(400),
        _ => hue::zinc(600),
    }
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "goal" => "GOAL",
        "step" => "STEP",
        "task" => "TASK",
        "subagent" => "AGENT",
        "peer" => "PEER",
        "handoff" => "HAND-OFF",
        "ref" => "REF",
        _ => "NODE",
    }
}

impl AgentsView {
    pub(super) fn render_tasks(&mut self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .size_full()
            .min_w_0()
            .child(self.render_task_list(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.render_task_graph(cx)),
            )
            .into_any_element()
    }

    fn render_task_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let now = Utc::now();
        let query = self.graphs.filter.read(cx).value();
        let shown: Vec<&AgentRun> = self
            .data
            .as_ref()
            .map(|d| task_runs(&d.runs, &query))
            .unwrap_or_default();
        let rows = if self.data.is_none() {
            ui::kernel_starting().into_any_element()
        } else if shown.is_empty() {
            ui::empty(if self.data.as_ref().is_some_and(|d| d.runs.is_empty()) {
                "No runs yet."
            } else {
                "No run matches the filter."
            })
            .into_any_element()
        } else {
            v_flex()
                .children(shown.iter().map(|run| self.render_task_row(run, now, cx)))
                .into_any_element()
        };
        v_flex()
            .w(px(LIST_WIDTH))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(hue::zinc(800))
            .child(
                div().px_3().pt_3().pb_2().child(
                    div()
                        .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                            if this.on_task_key(ev.keystroke.key.as_str(), cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .child(Input::new(&self.graphs.filter).id("tasks-filter")),
                ),
            )
            .child(
                div()
                    .id("tasks-run-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_4()
                    .child(rows),
            )
            .into_any_element()
    }

    fn render_task_row(
        &self,
        run: &AgentRun,
        now: chrono::DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.graphs.selected.as_deref() == Some(run.id.as_str());
        let id = run.id.clone();
        let goal = run.goal.clone().filter(|g| !g.is_empty());
        div()
            .id(SharedString::from(format!("task-run-{}", run.id)))
            .px_2p5()
            .py_2()
            .flex()
            .flex_col()
            .gap(px(2.))
            .border_l_2()
            .cursor_pointer()
            .border_color(if active {
                hue::emerald()
            } else {
                gpui_kit::transparent_black()
            })
            .when(active, |d| d.bg(hue::emerald().opacity(0.1)))
            .hover(|d| d.bg(hue::zinc(900)))
            .on_click(cx.listener(move |this, _, _, cx| this.select_task_run(&id, cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hue::zinc(100))
                            .child(match &run.worktree {
                                Some(w) => format!("{} [/{w}]", card_headline(run)),
                                None => card_headline(run),
                            }),
                    )
                    .when(run.live.is_some(), |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
                                .text_color(hue::emerald())
                                .child("● live"),
                        )
                    })
                    .child(
                        div()
                            .ml_auto()
                            .flex_none()
                            .text_size(px(10.))
                            .text_color(hue::zinc(600))
                            .child(time::relative(&run.updated_at, now)),
                    ),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(hue::zinc(500))
                    .child(match &run.git_branch {
                        Some(b) => format!("{} · {b}", run.project_key),
                        None => run.project_key.clone(),
                    }),
            )
            .when_some(goal, |d, g| {
                d.child(
                    div()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(hue::zinc(400))
                        .child(g),
                )
            })
            .test_support()
            .into_any_element()
    }

    fn render_task_graph(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(selected) = self.graphs.selected.clone() else {
            return ui::empty("Select a run to see its task graph.").into_any_element();
        };
        let Some(resp) = self.graphs.tasks.clone() else {
            return match &self.graphs.tasks_error {
                Some(e) => ui::error_state(
                    format!("Cannot load the task graph: {e}"),
                    cx.listener(|this, _, _, cx| this.load_tasks(true, cx)),
                )
                .into_any_element(),
                None => ui::loading("Loading task graph…").into_any_element(),
            };
        };
        let model = task_model(&resp);
        let layout = cached(
            &mut self.graphs.tasks_layout,
            // One selection per layout: another run's graph never reuses it.
            std::iter::once(selected)
                .chain(task_shape(&resp, &model))
                .collect(),
            || task_layout(&resp, &model),
        );

        let draws: Vec<EdgeDraw> = model
            .edges
            .iter()
            .map(|(a, b, kind)| EdgeDraw {
                curve: horizontal(&layout.rects[*a], &layout.rects[*b]),
                color: edge_color(kind).opacity(0.8),
                width: 1.5,
            })
            .collect();
        let counts = capture_counts(&resp.captures);
        let nodes = resp.nodes.iter().zip(&layout.rects).map(|(n, r)| {
            let shots = counts.get(n.id.as_str()).copied().unwrap_or(0);
            self.render_task_node(n, r, shots, cx)
        });
        let graph = scroll_area(
            "tasks-scroll",
            &layout,
            std::iter::once(edge_layer(draws).into_any_element()).chain(nodes),
        );

        let mut notes: Vec<String> = Vec::new();
        if !resp.complete {
            notes.push("reading the transcript…".into());
        }
        if resp.truncated.tasks > 0 {
            notes.push(format!("{} older tasks not shown", resp.truncated.tasks));
        }
        if resp.truncated.subagents > 0 {
            notes.push(format!(
                "{} older sub-agents not shown",
                resp.truncated.subagents
            ));
        }
        let stale = self.graphs.tasks_error.is_some();
        let strip = self.render_capture_strip(&resp, cx);
        self.sync_full(&resp, cx);
        let viewer = self.render_capture_viewer(&resp, cx);
        v_flex()
            .relative()
            .size_full()
            .when(!notes.is_empty() || stale, |d| {
                d.child(
                    h_flex()
                        .gap_4()
                        .px_4()
                        .py_1p5()
                        .text_size(px(11.))
                        .text_color(hue::zinc(500))
                        .border_b_1()
                        .border_color(hue::zinc(800))
                        .child(notes.join(" · "))
                        .when(stale, |d| {
                            d.child(
                                div()
                                    .ml_auto()
                                    .text_color(hue::rose())
                                    .child("kernel unreachable — showing last result"),
                            )
                        }),
                )
            })
            .child(div().flex_1().min_h_0().child(graph))
            .children(strip)
            .children(viewer)
            .into_any_element()
    }

    fn render_task_node(
        &self,
        n: &TaskNode,
        r: &super::layout::Rect,
        shots: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = node_color(n);
        let tip: SharedString = task_tooltip(n).into();
        let peer = n.run.clone();
        let url = n.url.clone().filter(|_| n.kind == "ref");
        // A node that selects a run or opens a URL keeps that click.
        let filters = shots > 0 && peer.is_none() && url.is_none();
        let clickable = peer.is_some() || url.is_some() || filters;
        let node_id = n.id.clone();
        let limited = self.graphs.capture_node() == Some(n.id.as_str());
        let second = n.detail.clone().unwrap_or_default();
        // A step of an earlier plan reads as history.
        let earlier = n.kind == "step" && n.detail.as_deref() == Some("earlier plan");
        div()
            .id(SharedString::from(format!("task-node-{}", n.id)))
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h))
            .flex()
            .bg(hue::zinc(900))
            .border_1()
            .border_color(if limited {
                hue::emerald().opacity(0.7)
            } else {
                hue::zinc(800)
            })
            .when(earlier, |d| d.opacity(0.6))
            .when(clickable, |d| {
                d.cursor_pointer().hover(|s| s.border_color(hue::zinc(600)))
            })
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(run) = &peer {
                    this.select_task_run(run, cx);
                } else if let Some(url) = &url {
                    external_url::open(url, cx);
                } else if filters {
                    this.toggle_capture_node(&node_id, cx);
                }
            }))
            .child(div().w(px(3.)).flex_none().bg(accent))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .justify_center()
                    .px_2()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(9.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(accent)
                                    .child(kind_label(&n.kind)),
                            )
                            .when(shots > 0, |d| {
                                d.child(
                                    div()
                                        .ml_auto()
                                        .flex_none()
                                        .text_size(px(9.))
                                        .text_color(hue::zinc(400))
                                        .child(format!("📷 {shots}")),
                                )
                            })
                            .when_some(n.status.clone(), |d, s| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_size(px(9.))
                                        .text_color(hue::zinc(500))
                                        .child(s),
                                )
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(hue::zinc(200))
                            .child(n.label.clone()),
                    )
                    .when(!second.is_empty(), |d| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(hue::zinc(500))
                                .child(second),
                        )
                    }),
            )
            .test_support()
            .into_any_element()
    }
}
