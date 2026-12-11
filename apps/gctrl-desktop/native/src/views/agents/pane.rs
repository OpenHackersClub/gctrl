//! The session-map pane, ported from the SPA's `AgentDetailPane`: goal,
//! status, hand-offs with Approve, progress, GitHub refs, reports and the
//! run's details. A new pane starts for each run, so the map and approval
//! state of one run never shows on another.

use super::AgentsView;
use super::lanes::{
    Toast, card_headline, format_usage, handoff_groups, handoff_index, handoff_key,
    handoff_type_label, map_brief, ref_kind_label, report_state,
};
use crate::kernel;
use crate::kernel::api::agents::{self, AgentRun, LiveStatus, MapHandoff, SessionMap};
use crate::platform::external_url;
use crate::ui::{self, hue, time};
use chrono::{DateTime, Utc};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window,
    div, px, relative,
};
use std::collections::HashSet;

pub const PANE_WIDTH: f32 = 480.;

/// State of the pane for one run.
pub struct Pane {
    pub run_id: String,
    /// The list carries no map; the pane reads it from `GET /api/agents/{id}`.
    pub map: Option<SessionMap>,
    /// The run from `GET /api/agents/{id}`, or from the search until it
    /// answers; the board reads it only for a run its list lacks.
    pub run: Option<AgentRun>,
    pub error: Option<String>,
    /// Keys of rows whose approval was typed ([`handoff_key`]).
    pub sent: HashSet<String>,
    pub approving: Option<u32>,
    pub load: Option<Task<()>>,
    pub approve: Option<Task<()>>,
}

impl Pane {
    pub fn new(run_id: String) -> Self {
        Self {
            run_id,
            map: None,
            run: None,
            error: None,
            sent: HashSet::new(),
            approving: None,
            load: None,
            approve: None,
        }
    }
}

fn source_label(source: &str) -> &str {
    match source {
        "session-map" => "session-map mod",
        "transcript" => "transcript",
        "kernel" => "reported to gctrl",
        "codex-goal" => "Codex /goal",
        other => other,
    }
}

fn status_color(status: &str) -> Hsla {
    match status {
        "blocked" => hue::rose(),
        "handoff" => hue::amber(),
        "done" => hue::zinc(300),
        _ => hue::emerald(),
    }
}

fn type_color(kind: &str) -> Hsla {
    match kind {
        "signoff" => hue::violet(),
        "ops" => hue::amber(),
        _ => hue::sky(),
    }
}

fn section(title: impl Into<SharedString>) -> gpui_kit::Div {
    v_flex().gap_1p5().child(
        div()
            .text_size(px(10.))
            .text_color(hue::zinc(500))
            .child(title.into().to_uppercase()),
    )
}

fn field(label: &'static str, value: impl Into<SharedString>, color: Hsla) -> gpui_kit::Div {
    h_flex()
        .items_start()
        .gap_2()
        .text_size(px(11.5))
        .child(
            div()
                .w(px(96.))
                .flex_none()
                .text_color(hue::zinc(500))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(color)
                .child(value.into()),
        )
}

impl AgentsView {
    /// Type `\N approve` into the shown run's session. Only an idle live run
    /// takes it, one row at a time, as the pane's enabled buttons allow.
    pub fn approve(&mut self, row: &MapHandoff, window: &mut Window, cx: &mut Context<Self>) {
        let Some(n) = row.n else { return };
        let Some(pane) = self.pane.as_ref().filter(|p| p.approving.is_none()) else {
            return;
        };
        let id = pane.run_id.clone();
        let Some(live) = self.run(&id).and_then(|r| r.live.clone()) else {
            return;
        };
        if live.status != LiveStatus::Idle {
            return;
        }
        let tty = live.tty;
        let Some(pane) = self.pane.as_mut() else {
            return;
        };
        pane.approving = Some(n);
        let (call_id, expected) = (id.clone(), row.clone());
        let key = handoff_key(row);
        pane.approve = Some(kernel::run_in(
            window,
            cx,
            move |k| agents::approve(k, &call_id, &expected),
            move |this, result, window, cx| {
                let Some(pane) = this.pane.as_mut().filter(|p| p.run_id == id) else {
                    return;
                };
                pane.approving = None;
                let toast = match result {
                    Ok(r) if r.action == "typed" => {
                        pane.sent.insert(key);
                        Toast::success(format!("Sent \\{n} approve"))
                    }
                    Ok(_) => Toast::error(format!(
                        "No iTerm2 session on {}",
                        tty.as_deref().unwrap_or("its tty")
                    )),
                    Err(e) => Toast::error(e.message()),
                };
                this.toast(toast, window, cx);
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// Copy the map as text in the session-map mod's brief format.
    pub fn copy_map(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = &self.pane else { return };
        let (Some(map), Some(run)) = (&pane.map, self.run(&pane.run_id)) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(map_brief(run, map)));
        self.toast(Toast::success("Session map copied"), window, cx);
    }

    pub(super) fn render_pane(
        &self,
        run: &AgentRun,
        now: DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(pane) = self.pane.as_ref().filter(|p| p.run_id == run.id) else {
            return div().into_any_element();
        };
        let map = pane.map.as_ref();
        let blocked = run.live.is_none() && !run.cwd_exists;
        let busy = self.opening.as_deref() == Some(run.id.as_str());
        let action = if run.live.is_some() {
            "Go to iTerm2"
        } else {
            "Resume in iTerm2"
        };
        let goal = map
            .and_then(|m| m.goal.clone())
            .or_else(|| run.goal.clone());
        let status = if map.is_some_and(|m| m.goal_paused_for.is_some()) {
            Some("blocked".to_string())
        } else {
            map.and_then(|m| m.status.clone())
        };
        let summary = map.and_then(|m| m.summary.clone());
        let branch = map
            .and_then(|m| m.branch.clone())
            .or_else(|| run.git_branch.clone());
        let idle = run
            .live
            .as_ref()
            .is_some_and(|l| l.status == LiveStatus::Idle);

        let mut meta = format!("{} · {}", run.harness.as_str(), run.project_key);
        if let Some(b) = &branch {
            meta.push_str(&format!(" · {b}"));
        }
        meta.push_str(&format!(
            " · {} · {}",
            run.state.as_str(),
            time::relative(&run.updated_at, now)
        ));

        let open_id = run.id.clone();
        let graph_id = run.id.clone();
        let header = v_flex()
            .gap_2()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(hue::zinc(800))
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_1()
                                    .text_sm()
                                    .text_color(hue::zinc(100))
                                    .child(div().truncate().child(card_headline(run)))
                                    .when_some(run.worktree.clone(), |this, w| {
                                        this.child(
                                            div()
                                                .text_color(hue::zinc(500))
                                                .child(format!("[/{w}]")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(hue::zinc(500))
                                    .child(meta),
                            ),
                    )
                    .child(
                        Button::new("pane-close")
                            .label("×")
                            .ghost()
                            .xsmall()
                            .tooltip("Close (Esc)")
                            .on_click(cx.listener(|this, _, _, cx| this.close_pane(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("pane-open-iterm")
                            .label(if busy {
                                "Opening…".to_string()
                            } else {
                                format!("{action} →")
                            })
                            .primary()
                            .small()
                            .disabled(blocked || busy)
                            .tooltip(run.resume_command.clone().unwrap_or_else(|| {
                                if blocked {
                                    "worktree removed".into()
                                } else {
                                    action.into()
                                }
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_run(&open_id, window, cx)
                            })),
                    )
                    .child(
                        Button::new("pane-task-graph")
                            .label("Task graph")
                            .outline()
                            .small()
                            .tooltip("Show this run's goal, steps, tasks, sub-agents and peers")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.show_task_graph(&graph_id, window, cx)
                            })),
                    )
                    .child(
                        Button::new("pane-copy-map")
                            .label("Copy map")
                            .outline()
                            .small()
                            .disabled(map.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.copy_map(window, cx))),
                    ),
            );

        let mut body = v_flex()
            .id("pane-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_4()
            .py_3()
            .gap_5()
            .text_size(px(12.5));

        // Goal
        let mut goal_section = section("Goal");
        goal_section = match &goal {
            Some(g) => goal_section.child(div().text_color(hue::zinc(100)).child(
                if map.is_some_and(|m| m.goal_pinned) {
                    format!("📌 {g}")
                } else {
                    g.clone()
                },
            )),
            None => goal_section.child(div().text_color(hue::zinc(600)).child("Not reported.")),
        };
        if let Some(reason) = map.and_then(|m| m.goal_paused_for.clone()) {
            goal_section = goal_section.child(
                div()
                    .text_xs()
                    .text_color(hue::rose())
                    .child(format!("⏸ paused · {reason}")),
            );
        }
        body = body.child(goal_section);

        // Status
        if status.is_some() || summary.is_some() {
            body = body.child(
                section("Status").child(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .when_some(status.clone(), |this, s| {
                            this.child(ui::pill(s.to_uppercase(), status_color(&s)).flex_none())
                        })
                        .when_some(summary, |this, s| {
                            this.child(div().flex_1().text_color(hue::zinc(300)).child(s))
                        }),
                ),
            );
        }

        // Hand-offs
        if let Some(m) = map.filter(|m| !m.handoffs.is_empty()) {
            let mut list = v_flex().gap_2();
            for group in handoff_groups(&m.handoffs) {
                let operator = group.who.eq_ignore_ascii_case("operator");
                let mut g = v_flex().gap_1().child(
                    div()
                        .text_size(px(11.))
                        .text_color(hue::zinc(400))
                        .child(format!(
                            "{} {}",
                            if operator {
                                "🙋🏻‍♂️"
                            } else {
                                "🤖"
                            },
                            group.who
                        )),
                );
                for row in group.rows {
                    let approve = row.n.filter(|_| run.live.is_some()).map(|n| {
                        if pane.sent.contains(&handoff_key(&row)) {
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(hue::emerald())
                                .child("sent ✓")
                                .into_any_element()
                        } else {
                            let target = row.clone();
                            Button::new(SharedString::from(format!("approve-{n}")))
                                .label(if pane.approving == Some(n) {
                                    "Sending…"
                                } else {
                                    "Approve"
                                })
                                .outline()
                                .xsmall()
                                .disabled(!idle || pane.approving.is_some())
                                .tooltip(if idle {
                                    format!("Type \\{n} approve into the iTerm2 session")
                                } else {
                                    "The agent is mid-turn; approve once the turn ends".into()
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.approve(&target, window, cx)
                                }))
                                .into_any_element()
                        }
                    });
                    g = g.child(
                        h_flex()
                            .items_start()
                            .gap_2()
                            .pl_4()
                            .child(
                                div()
                                    .w(px(24.))
                                    .flex_none()
                                    .text_color(hue::zinc(500))
                                    .child(handoff_index(&row)),
                            )
                            .child(
                                ui::pill(handoff_type_label(&row.kind), type_color(&row.kind))
                                    .flex_none(),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div().text_color(hue::zinc(200)).child(row.action.clone()),
                                    )
                                    .when_some(row.why.clone(), |this, why| {
                                        this.child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(hue::zinc(500))
                                                .child(why),
                                        )
                                    }),
                            )
                            .children(approve),
                    );
                }
                list = list.child(g);
            }
            body = body.child(section("Hand-offs").child(list));
        }

        // Progress
        if let Some(m) = map.filter(|m| !m.steps.is_empty()) {
            let total = m.steps.len();
            let done = m.steps.iter().filter(|s| s.status == "completed").count();
            let active = m.steps.iter().filter(|s| s.status == "in_progress").count();
            let bar = h_flex()
                .h(px(6.))
                .w_full()
                .bg(hue::zinc(800))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(done as f32 / total as f32))
                        .bg(hue::emerald()),
                )
                .child(
                    div()
                        .h_full()
                        .w(relative(active as f32 / total as f32))
                        .bg(hue::amber()),
                );
            let steps = v_flex().gap_0p5().children(m.steps.iter().map(|s| {
                let (mark, color) = match s.status.as_str() {
                    "completed" => ("✓", hue::emerald()),
                    "in_progress" => ("▸", hue::amber()),
                    _ => ("○", hue::zinc(600)),
                };
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(div().flex_none().text_color(color).child(mark))
                    .child(
                        div()
                            .text_color(if s.status == "completed" {
                                hue::zinc(500)
                            } else {
                                hue::zinc(200)
                            })
                            .child(s.text.clone()),
                    )
            }));
            body = body.child(
                section(format!("Progress · {done}/{total}"))
                    .child(bar)
                    .child(steps),
            );
        }

        // GitHub
        if let Some(m) = map.filter(|m| !m.refs.is_empty()) {
            let rows = v_flex()
                .gap_1()
                .children(m.refs.iter().enumerate().map(|(i, r)| {
                    let url = r.url.clone();
                    h_flex()
                        .gap_2()
                        .items_baseline()
                        .child(
                            div()
                                .id(("pane-ref", i))
                                .flex_none()
                                .cursor_pointer()
                                .text_color(hue::violet())
                                .hover(|s| s.text_color(hue::zinc(100)))
                                .on_click(move |_, _, cx| external_url::open(&url, cx))
                                .child(format!(
                                    "{} {}#{}",
                                    ref_kind_label(&r.kind),
                                    r.repo,
                                    r.number
                                )),
                        )
                        .when_some(r.state.clone(), |this, s| {
                            this.child(div().text_size(px(10.)).text_color(hue::zinc(500)).child(s))
                        })
                        .child(
                            div()
                                .truncate()
                                .text_color(hue::zinc(400))
                                .child(r.title.clone().unwrap_or_else(|| r.roles.join(", "))),
                        )
                }));
            body = body.child(section("GitHub").child(rows));
        }

        // Reports
        if let Some(m) = map.filter(|m| !m.reports.is_empty()) {
            let rows = v_flex()
                .gap_1()
                .children(m.reports.iter().enumerate().map(|(i, r)| {
                    let state = report_state(r.done, r.unanswered);
                    let label = match r.url.clone().filter(|u| external_url::allowed(u)) {
                        Some(url) => div()
                            .id(("pane-report", i))
                            .cursor_pointer()
                            .text_color(hue::sky())
                            .on_click(move |_, _, cx| external_url::open(&url, cx))
                            .child(r.slug.clone())
                            .into_any_element(),
                        None => div()
                            .text_color(hue::zinc(300))
                            .child(r.slug.clone())
                            .into_any_element(),
                    };
                    h_flex().gap_2().child(label).child(
                        div()
                            .text_size(px(11.))
                            .text_color(hue::zinc(500))
                            .child(state),
                    )
                }));
            body = body.child(section("Reports").child(rows));
        }

        // Run
        let map_line = match (map, &pane.error) {
            (Some(m), _) => format!(
                "{}{}",
                source_label(&m.source),
                m.updated_at
                    .as_deref()
                    .map(|u| format!(" · {}", time::relative(u, now)))
                    .unwrap_or_default()
            ),
            (None, Some(e)) => format!("unavailable ({e})"),
            (None, None) => "none reported".into(),
        };
        let usage = format_usage(run);
        let details = v_flex()
            .gap_1()
            .child(field("cwd", run.cwd.clone(), hue::zinc(300)))
            .when_some(run.last_prompt.clone(), |this, p| {
                this.child(field("last prompt", p, hue::zinc(400)))
            })
            .when_some(run.model.clone(), |this, m| {
                this.child(field("model", m, hue::zinc(300)))
            })
            .when_some(usage, |this, u| {
                this.child(field("usage", u, hue::zinc(300)))
            })
            .child(field(
                "started",
                time::relative(&run.started_at, now),
                hue::zinc(300),
            ))
            .when_some(run.live.clone(), |this, l| {
                let tty = l.tty.map(|t| format!(" · {t}")).unwrap_or_default();
                this.child(field(
                    "process",
                    format!("pid {}{tty}", l.pid),
                    hue::zinc(300),
                ))
            })
            .child(field("map", map_line, hue::zinc(400)));
        body = body.child(section("Run").child(details));

        v_flex()
            .id("agent-detail-pane")
            .h_full()
            .w(px(PANE_WIDTH))
            .flex_none()
            .bg(hue::zinc(950))
            .border_l_1()
            .border_color(hue::zinc(800))
            .child(header)
            .child(body)
            .into_any_element()
    }
}
