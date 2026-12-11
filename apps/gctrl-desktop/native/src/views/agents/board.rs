//! The page: toolbar, column headers, lanes, cards and lane links. Ports the
//! layout of the SPA's `AgentsPage`, `AgentRunCard` and `LaneLinks`.

use super::graph::{self, Page};
use super::lanes::{
    Column, Lane, LaneLink, LinkKind, card_goal, card_headline, card_progress, format_usage,
    lane_summary,
};
use super::list::Layout;
use super::{AgentsView, BoardStatus, VIRTUAL_LANE_RUNS, search};
use crate::kernel::api::agents::{AgentRun, Harness};
use crate::platform::external_url;
use crate::ui::{self, hue, time};
use chrono::{DateTime, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, list, px, rgb, uniform_list,
};
use std::ops::Range;

/// Width of a state column; the board scrolls horizontally below it.
const COLUMN_MIN: f32 = 220.;
/// Width of the collapsed Done column.
const DONE_COLLAPSED: f32 = 112.;
const COLUMN_GAP: f32 = 12.;
/// Row height of a card in a virtualized column.
const VIRTUAL_CARD: f32 = 136.;
/// Height of a virtualized lane's columns.
const VIRTUAL_LANE_HEIGHT: f32 = 560.;

pub(super) fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Column header accent.
pub(super) fn column_accent(c: Column) -> Hsla {
    match c {
        Column::NeedsYou => color(0xf43f5e),
        Column::Running => color(0xf59e0b),
        Column::Idle => color(0x34d399),
        Column::Resumable => color(0x71717a),
        Column::Done => color(0x3f3f46),
    }
}

/// Card left-edge accent.
pub(super) fn card_accent(c: Column) -> Hsla {
    match c {
        Column::NeedsYou => color(0xf43f5e),
        Column::Running => color(0xfbbf24),
        Column::Idle => color(0x34d399),
        Column::Resumable => hue::zinc(600),
        Column::Done => hue::zinc(800),
    }
}

/// Harness mark: label, colour, full name.
pub(super) fn harness_mark(h: Harness) -> (&'static str, Hsla, &'static str) {
    match h {
        Harness::ClaudeCode => ("CC", color(0xfdba74), "Claude Code"),
        Harness::Codex => ("CX", color(0x7dd3fc), "Codex"),
        Harness::Hermes => ("HM", color(0xf0abfc), "Hermes Agent"),
        Harness::Pi => ("PI", color(0x5eead4), "Pi"),
        Harness::Antigravity => ("AG", color(0xa5b4fc), "Antigravity"),
        Harness::Other => ("??", hue::zinc(400), "Agent"),
    }
}

/// Session-map states worth a chip; `active` is the default and shows none.
pub(super) fn status_chip(status: &str) -> Option<Hsla> {
    match status {
        "blocked" => Some(hue::rose()),
        "handoff" => Some(hue::amber()),
        "done" => Some(hue::emerald()),
        _ => None,
    }
}

pub(super) fn small_text(size: f32) -> Div {
    div().text_size(px(size))
}

impl AgentsView {
    pub(super) fn render_page(
        &mut self,
        now: DateTime<Utc>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let pane = self
            .inspected
            .as_deref()
            .and_then(|id| self.run(id))
            .map(|run| self.render_pane(run, now, cx));
        v_flex()
            .id("agents-page")
            .key_context("AgentsBoard")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let key = e.keystroke.key.as_str();
                if this.viewer_key(key, cx)
                    || (this.page == Page::Board && this.list_key(key, window, cx))
                {
                    cx.stop_propagation();
                    return;
                }
                let k = &e.keystroke;
                let m = &k.modifiers;
                if k.key == "escape" && this.inspected.is_some() {
                    this.close_pane(cx);
                } else if m.platform
                    && !(m.control || m.alt || m.shift || m.function)
                    && matches!(k.key.as_str(), "k" | "f")
                {
                    this.open_search("", window, cx);
                } else if let Some(typed) = search::typed_char(e)
                    && this.page == Page::Board
                    && !this.filter.read(cx).typing(window, cx)
                {
                    // A key typed into the Projects filter stays there.
                    this.open_search(&typed, window, cx);
                } else {
                    return;
                }
                cx.stop_propagation();
            }))
            .size_full()
            .min_w_0()
            .child(self.render_toolbar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(match (self.page, self.layout) {
                        (Page::Board, Layout::Kanban) => div()
                            .id("agents-board")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_x_scroll()
                            .px_4()
                            .child(self.render_board(cx)),
                        (Page::Board, Layout::List) => div()
                            .id("agents-list")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.render_list(cx)),
                        _ => div()
                            .id("agents-graph")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.render_graph_page(cx)),
                    })
                    .children(pane),
            )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let counts = self.data.as_ref().map(|d| {
            let projects = self.lanes.len();
            if self.hidden.is_empty() {
                format!("{} runs · {projects} projects", d.runs.len())
            } else {
                let shown_runs: usize = self.totals().iter().sum();
                let shown = self.visible_lanes().count();
                format!(
                    "{shown_runs} of {} runs · {shown} of {projects} projects",
                    d.runs.len()
                )
            }
        });
        let hidden_counts = self
            .data
            .as_ref()
            .filter(|d| d.hidden.headless > 0 || d.hidden.stale > 0)
            .map(|d| {
                format!(
                    "hidden: {} headless · {} stale",
                    d.hidden.headless, d.hidden.stale
                )
            });
        let shown_projects = self
            .projects
            .iter()
            .filter(|o| !self.hidden.contains(&o.key))
            .count();
        let filter = self.filter.clone();
        let filter_label = format!("Projects {shown_projects}/{} ▾", self.projects.len());
        let filtered = !self.hidden.is_empty();

        let board = self.page == Page::Board;
        let network = self.page == Page::Network;
        let pages = h_flex().children(Page::ALL.into_iter().map(|p| {
            let button = Button::new(SharedString::from(format!("agents-page-{}", p.key())))
                .label(p.label())
                .xsmall();
            let button = if p == self.page {
                button.primary()
            } else {
                button.outline()
            };
            button.on_click(cx.listener(move |this, _, window, cx| this.set_page(p, window, cx)))
        }));
        let layouts = h_flex().children(Layout::ALL.into_iter().map(|l| {
            let button = Button::new(SharedString::from(format!("agents-layout-{}", l.key())))
                .label(l.label())
                .xsmall();
            let button = if l == self.layout {
                button.primary()
            } else {
                button.outline()
            };
            button.on_click(cx.listener(move |this, _, window, cx| this.set_layout(l, window, cx)))
        }));
        let ranges = h_flex().children([graph::Range::Week, graph::Range::All].into_iter().map(
            |r| {
                let (id, label) = match r {
                    graph::Range::Week => ("agents-range-week", "Last 7 days"),
                    graph::Range::All => ("agents-range-all", "All time"),
                };
                let button = Button::new(id).label(label).xsmall();
                let button = if r == self.graphs.range {
                    button.primary()
                } else {
                    button.outline()
                };
                button.on_click(cx.listener(move |this, _, _, cx| this.set_range(r, cx)))
            },
        ));

        let select = if self.selecting {
            h_flex()
                .gap_2()
                .child(
                    Button::new("gather-open")
                        .label(format!("Gather {} into a Space…", self.selected.len()))
                        .primary()
                        .xsmall()
                        .disabled(self.selected.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| this.open_gather(window, cx))),
                )
                .child(
                    Button::new("select-cancel")
                        .label("Cancel")
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| this.set_selecting(false, cx))),
                )
        } else {
            h_flex().child(
                Button::new("agents-select")
                    .label("Select")
                    .outline()
                    .xsmall()
                    .tooltip("Select runs to gather into one iTerm2 window on a Space")
                    .on_click(cx.listener(|this, _, _, cx| this.set_selecting(true, cx))),
            )
        };

        h_flex()
            .gap_4()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(hue::zinc(800))
            .text_size(px(11.))
            .child(pages)
            .when(board, |this| this.child(layouts))
            .when(network, |this| this.child(ranges))
            .when(!network, |this| {
                this.child(
                    Checkbox::new("toggle-headless")
                        .label("Show headless")
                        .small()
                        .checked(self.include_headless)
                        .on_click(
                            cx.listener(|this, on: &bool, _, cx| {
                                this.set_include_headless(*on, cx)
                            }),
                        ),
                )
                .child(
                    Checkbox::new("toggle-stale")
                        .label("Show stale (7d+)")
                        .small()
                        .checked(self.include_stale)
                        .on_click(
                            cx.listener(|this, on: &bool, _, cx| this.set_include_stale(*on, cx)),
                        ),
                )
                .when_some(hidden_counts, |this, t| {
                    this.child(div().text_color(hue::zinc(600)).child(t))
                })
            })
            .child(
                div()
                    .ml_auto()
                    .text_color(hue::zinc(500))
                    .child(counts.filter(|_| board).unwrap_or_default()),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("agents-search")
                            .label("Search ⌘K")
                            .icon(IconName::Search)
                            .outline()
                            .xsmall()
                            .tooltip(
                                "Search every session, stale and headless included — or start typing",
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_search("", window, cx)),
                            ),
                    )
                    .when(self.page != Page::Tasks, |this| {
                        this.child(
                            Popover::new("project-filter")
                                .anchor(Anchor::TopRight)
                                .trigger(
                                    Button::new("project-filter-button")
                                        .label(filter_label)
                                        .xsmall()
                                        .when(filtered, |b| b.primary())
                                        .when(!filtered, |b| b.outline()),
                                )
                                .content(move |_, _, _| filter.clone()),
                        )
                    }),
            )
            .when(board, |this| this.child(select))
            .when_some(
                self.error.as_ref().filter(|_| self.data.is_some()),
                |this, e| {
                    let msg: SharedString = e.message().into();
                    this.child(
                        div()
                            .id("agents-stale")
                            .text_color(hue::rose())
                            .tooltip(move |window, cx| Tooltip::new(msg.clone()).build(window, cx))
                            .child("kernel unreachable — showing last result"),
                    )
                },
            )
    }

    fn column_width(&self, c: Column) -> Div {
        let d = div().flex_none();
        if c == Column::Done && !self.show_done {
            d.w(px(DONE_COLLAPSED))
        } else {
            d.flex_1().flex_basis(px(COLUMN_MIN)).min_w(px(COLUMN_MIN))
        }
    }

    fn board_min_width(&self) -> f32 {
        let done = if self.show_done {
            COLUMN_MIN
        } else {
            DONE_COLLAPSED
        };
        4. * COLUMN_MIN + done + 4. * COLUMN_GAP + 24.
    }

    fn render_board(&self, cx: &mut Context<Self>) -> AnyElement {
        let totals = self.totals();
        let header = h_flex().gap(px(COLUMN_GAP)).px_3().pt_3().pb_2().children(
            Column::ALL.into_iter().map(|c| {
                let accent = column_accent(c);
                self.column_width(c)
                    .id(SharedString::from(format!("agents-column-{}", c.index())))
                    .child(
                        h_flex()
                            .gap_2()
                            .px_2()
                            .py_1p5()
                            .border_t_2()
                            .border_color(accent)
                            .child(div().size(px(6.)).rounded_full().bg(accent))
                            .child(
                                small_text(12.)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(hue::zinc(400))
                                    .child(c.label().to_uppercase()),
                            )
                            .child(
                                small_text(10.)
                                    .ml_auto()
                                    .text_color(hue::zinc(600))
                                    .child(totals[c.index()].to_string()),
                            )
                            .when(c == Column::Done, |this| {
                                this.child(
                                    div()
                                        .id("done-toggle")
                                        .cursor_pointer()
                                        .text_size(px(10.))
                                        .text_color(hue::zinc(500))
                                        .hover(|s| s.text_color(hue::zinc(300)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_done = !this.show_done;
                                            cx.notify();
                                        }))
                                        .child(if self.show_done { "◂" } else { "▸" }),
                                )
                            }),
                    )
            }),
        );

        let body = match self.status() {
            BoardStatus::Starting => ui::kernel_starting().into_any_element(),
            BoardStatus::Error(text) => {
                ui::error_state(text, cx.listener(|this, _, _, cx| this.reload(true, cx)))
                    .into_any_element()
            }
            BoardStatus::Empty(text) => ui::empty(text).into_any_element(),
            BoardStatus::Lanes(_) => list(
                self.lane_list.clone(),
                cx.processor(|this, ix: usize, _window, cx| {
                    let now = this.now;
                    match this.visible_lanes().nth(ix) {
                        Some(lane) => div()
                            .pb_2()
                            .child(this.render_lane(lane, now, cx))
                            .into_any_element(),
                        None => div().into_any_element(),
                    }
                }),
            )
            .flex_1()
            .min_h_0()
            .into_any_element(),
        };

        v_flex()
            .min_w(px(self.board_min_width()))
            .h_full()
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_lane(&self, lane: &Lane, now: DateTime<Utc>, cx: &mut Context<Self>) -> AnyElement {
        let expanded = self.lane_expanded(lane);
        let key = lane.project_key.clone();
        let header = h_flex()
            .id(SharedString::from(format!("lane-header-{key}")))
            .w_full()
            .gap_2()
            .px_3()
            .py_1p5()
            .cursor_pointer()
            .hover(|s| s.bg(hue::zinc(900)))
            .on_click(cx.listener({
                let key = key.clone();
                move |this, _, _, cx| this.toggle_lane(&key, cx)
            }))
            .child(
                small_text(10.)
                    .w(px(12.))
                    .text_color(hue::zinc(500))
                    .child(if expanded { "▾" } else { "▸" }),
            )
            .child(
                small_text(13.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hue::zinc(200))
                    .child(key.clone()),
            )
            .when(lane.live, |this| {
                this.child(div().size(px(6.)).rounded_full().bg(hue::emerald()))
            })
            .when(!expanded, |this| {
                this.child(
                    small_text(11.)
                        .truncate()
                        .text_color(hue::zinc(500))
                        .child(lane_summary(lane, now)),
                )
            })
            .test_support();

        let mut section = v_flex()
            .border_1()
            .border_color(hue::zinc(800).opacity(0.6))
            .bg(hue::zinc(950))
            .child(header)
            .children(self.render_links(lane, now, cx));

        if expanded {
            let virtualized = lane.total() > VIRTUAL_LANE_RUNS;
            let row = h_flex()
                .items_stretch()
                .gap(px(COLUMN_GAP))
                .px_3()
                .pb_3()
                .pt_1()
                .when(virtualized, |this| this.h(px(VIRTUAL_LANE_HEIGHT)))
                .children(Column::ALL.into_iter().map(|c| {
                    let base = self.column_width(c).flex().flex_col().gap_2().min_w_0();
                    let base = if c == Column::Done && !self.show_done {
                        let n = lane.counts[c.index()];
                        base.px_2()
                            .pt_2()
                            .text_size(px(10.))
                            .text_color(hue::zinc(600))
                            .child(if n > 0 {
                                format!("{n} done")
                            } else {
                                String::new()
                            })
                    } else if virtualized {
                        let key = lane.project_key.clone();
                        base.child(
                            uniform_list(
                                SharedString::from(format!(
                                    "lane-{}-col-{}",
                                    lane.project_key,
                                    c.index()
                                )),
                                lane.counts[c.index()],
                                cx.processor(move |this, range: Range<usize>, _, cx| {
                                    this.virtual_cards(&key, c, range, cx)
                                }),
                            )
                            .h_full(),
                        )
                    } else {
                        base.children(
                            lane.column(c)
                                .iter()
                                .map(|run| self.render_card(run, c, now, cx)),
                        )
                    };
                    base.into_any_element()
                }));
            section = section.child(row);
        }
        section
            .id(SharedString::from(format!("agents-lane-{key}")))
            .into_any_element()
    }

    /// Cards `range` of column `c` in lane `key`, each in a fixed-height row.
    fn virtual_cards(
        &self,
        key: &str,
        c: Column,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let now = Utc::now();
        let Some(lane) = self.lanes.iter().find(|l| l.project_key == key) else {
            return Vec::new();
        };
        let runs = lane.column(c);
        range
            .filter_map(|i| runs.get(i))
            .map(|run| {
                div()
                    .h(px(VIRTUAL_CARD))
                    .pb_2()
                    .overflow_hidden()
                    .child(self.render_card(run, c, now, cx))
                    .into_any_element()
            })
            .collect()
    }

    /// A lane renders virtualized columns.
    pub fn lane_is_virtual(&self, key: &str) -> bool {
        self.lanes
            .iter()
            .find(|l| l.project_key == key)
            .is_some_and(|l| self.lane_expanded(l) && l.total() > VIRTUAL_LANE_RUNS)
    }

    fn render_link(&self, link: &LaneLink, i: usize, prefix: &str) -> AnyElement {
        let tip: Vec<String> = [link.title.clone(), link.state.clone()]
            .into_iter()
            .flatten()
            .collect();
        let tip: SharedString = tip.join(" · ").into();
        let label = link.label.clone();
        let id = SharedString::from(format!("{prefix}-{i}"));
        match link.url.clone() {
            Some(url) => {
                let c = if link.kind == LinkKind::Report {
                    hue::sky()
                } else {
                    hue::violet()
                };
                div()
                    .id(id)
                    .flex_none()
                    .cursor_pointer()
                    .text_color(c)
                    .hover(|s| s.text_color(hue::zinc(100)))
                    .when(!tip.is_empty(), |this| {
                        this.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        external_url::open(&url, cx)
                    })
                    .child(label)
                    .test_support()
                    .into_any_element()
            }
            None => div()
                .id(id)
                .flex_none()
                .text_color(hue::zinc(300))
                .when(!tip.is_empty(), |this| {
                    this.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })
                .child(label)
                .into_any_element(),
        }
    }

    /// The lane's latest PRs, issues and reports: four on one line, the full
    /// list with titles and times when expanded.
    fn render_links(
        &self,
        lane: &Lane,
        now: DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        const SHOWN: usize = 4;
        if lane.links.is_empty() {
            return None;
        }
        let key = lane.project_key.clone();
        let open = self.links_open.contains(&key);
        let more = lane.links.len().saturating_sub(SHOWN);
        let toggle = div()
            .id(SharedString::from(format!("lane-links-toggle-{key}")))
            .flex_none()
            .cursor_pointer()
            .text_color(hue::zinc(500))
            .hover(|s| s.text_color(hue::zinc(300)))
            .on_click(cx.listener({
                let key = key.clone();
                move |this, _, _, cx| this.toggle_links(&key, cx)
            }))
            .child(if open {
                "▴ less".to_string()
            } else if more > 0 {
                format!("+{more} more ▾")
            } else {
                "▾".to_string()
            });
        let line = h_flex()
            .gap_3()
            .min_w_0()
            .overflow_hidden()
            .child(div().flex_none().text_color(hue::zinc(600)).child("↳"))
            .when(!open, |this| {
                this.children(lane.links.iter().take(SHOWN).enumerate().map(|(i, l)| {
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .child(self.render_link(l, i, &format!("lane-link-{key}")))
                        .when_some(l.state.clone(), |this, s| {
                            this.child(div().text_color(hue::zinc(500)).child(s))
                        })
                }))
            })
            .child(toggle);
        let list = open.then(|| {
            v_flex()
                .mt_1()
                .pl_5()
                .gap_0p5()
                .children(lane.links.iter().enumerate().map(|(i, l)| {
                    h_flex()
                        .gap_2()
                        .min_w_0()
                        .child(self.render_link(l, i, &format!("lane-link-full-{key}")))
                        .when_some(l.state.clone(), |this, s| {
                            this.child(div().flex_none().text_color(hue::zinc(500)).child(s))
                        })
                        .when_some(l.title.clone(), |this, t| {
                            this.child(div().truncate().text_color(hue::zinc(400)).child(t))
                        })
                        .child(
                            div()
                                .flex_none()
                                .ml_auto()
                                .pl_2()
                                .text_color(hue::zinc(600))
                                .child(time::relative(&l.at, now)),
                        )
                }))
        });
        Some(
            v_flex()
                .px_3()
                .pb_1p5()
                .text_size(px(11.))
                .child(line)
                .children(list)
                .into_any_element(),
        )
    }

    pub(super) fn render_card(
        &self,
        run: &AgentRun,
        column: Column,
        now: DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (mark, mark_color, mark_title) = harness_mark(run.harness);
        let headline = card_headline(run);
        let goal = card_goal(run);
        let progress = card_progress(run);
        let usage = format_usage(run);
        let status = run.progress.as_ref().and_then(|p| p.status.clone());
        let chip = status.as_deref().and_then(status_chip);
        // Claude keys transcripts by cwd: a removed worktree cannot be resumed.
        let blocked = run.live.is_none() && !run.cwd_exists;
        let busy = self.opening.as_deref() == Some(run.id.as_str());
        let selected = self.selected.contains(&run.id);
        let inspected = self.inspected.as_deref() == Some(run.id.as_str());
        let queued = self
            .data
            .as_ref()
            .is_some_and(|d| d.gather_queue.contains(&run.id));
        let terminal_action = if run.live.is_some() {
            "Go to iTerm2"
        } else {
            "Resume in iTerm2"
        };
        let tooltip: SharedString = [
            run.goal.as_ref().map(|g| format!("Goal: {g}")),
            run.progress
                .as_ref()
                .and_then(|p| p.summary.as_ref())
                .map(|s| format!("Now: {s}")),
            run.last_prompt
                .as_ref()
                .map(|p| format!("Last prompt: {p}")),
            Some(ui::shorten_home(&run.cwd)),
            run.resume_command
                .clone()
                .or_else(|| blocked.then(|| "worktree removed".into())),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
        .into();

        let top = h_flex()
            .gap_1p5()
            .min_w_0()
            .when(self.selecting, |this| {
                this.child(
                    Checkbox::new(SharedString::from(format!("agent-select-{}", run.id)))
                        .checked(selected)
                        .tab_stop(false),
                )
            })
            .child(
                div()
                    .flex_none()
                    .size(px(6.))
                    .rounded_full()
                    .bg(card_accent(column)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("harness-{}", run.id)))
                    .flex_none()
                    .px_1()
                    .text_size(px(9.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(mark_color)
                    .bg(mark_color.opacity(0.1))
                    .border_1()
                    .border_color(mark_color.opacity(0.25))
                    .tooltip(move |window, cx| Tooltip::new(mark_title).build(window, cx))
                    .child(mark),
            )
            .child(
                small_text(12.)
                    .truncate()
                    .text_color(if run.name.is_some() {
                        hue::zinc(200)
                    } else {
                        hue::zinc(500)
                    })
                    .child(headline.clone()),
            )
            .when_some(run.worktree.clone(), |this, w| {
                this.child(
                    small_text(11.)
                        .flex_none()
                        .text_color(hue::zinc(500))
                        .child(format!("[/{w}]")),
                )
            });

        let progress_row = (progress.is_some() || chip.is_some()).then(|| {
            h_flex()
                .gap_1p5()
                .min_w_0()
                .text_size(px(11.5))
                .text_color(hue::zinc(400))
                .when_some(chip.zip(status.clone()), |this, (c, s)| {
                    this.child(ui::pill(s.to_uppercase(), c).text_size(px(9.)).flex_none())
                })
                .when_some(progress, |this, p| {
                    this.child(div().truncate().child(format!("▸ {p}")))
                })
        });

        let open_id = run.id.clone();
        let bottom = h_flex()
            .gap_2()
            .flex_wrap()
            .text_size(px(10.))
            .text_color(hue::zinc(500))
            .when_some(
                run.git_branch.clone().filter(|_| run.worktree.is_none()),
                |this, b| this.child(div().max_w(px(144.)).truncate().child(b)),
            )
            .child(time::relative(&run.updated_at, now))
            .when_some(usage, |this, u| {
                this.child(div().text_color(hue::zinc(400)).child(u))
            })
            .when_some(run.pr.clone(), |this, pr| {
                let url = pr.url.clone();
                this.child(
                    div()
                        .id(SharedString::from(format!("agent-pr-{}", run.id)))
                        .px_1p5()
                        .cursor_pointer()
                        .text_color(color(0xc4b5fd))
                        .bg(hue::violet().opacity(0.1))
                        .border_1()
                        .border_color(hue::violet().opacity(0.2))
                        .hover(|s| s.bg(hue::violet().opacity(0.2)))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            external_url::open(&url, cx)
                        })
                        .child(format!("#{}", pr.number))
                        .test_support(),
                )
            })
            .when(blocked, |this| {
                this.child(ui::pill("worktree removed", hue::zinc(500)).text_size(px(10.)))
            })
            .when(queued, |this| {
                this.child(
                    div()
                        .id(SharedString::from(format!("agent-queued-{}", run.id)))
                        .tooltip(|window, cx| {
                            Tooltip::new("Moves to the gather window when this turn ends")
                                .build(window, cx)
                        })
                        .child(ui::pill("waiting to move", hue::amber()).text_size(px(10.))),
                )
            })
            .when(!self.selecting, |this| {
                this.child(
                    div().ml_auto().child(
                        Button::new(SharedString::from(format!("agent-iterm-{}", run.id)))
                            .label("iTerm2 ↗")
                            .outline()
                            .xsmall()
                            .disabled(blocked || busy)
                            .tooltip(
                                run.resume_command
                                    .clone()
                                    .unwrap_or_else(|| terminal_action.into()),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                // The card's own click opens the pane.
                                cx.stop_propagation();
                                this.open_run(&open_id, window, cx)
                            })),
                    ),
                )
            });

        let click_id = run.id.clone();
        let ring = selected || inspected;
        h_flex()
            .id(SharedString::from(format!("agent-card-{}", run.id)))
            .w_full()
            .items_stretch()
            .bg(hue::zinc(900))
            .border_1()
            .border_color(if ring {
                hue::emerald().opacity(0.7)
            } else {
                hue::zinc(800)
            })
            .cursor_pointer()
            .hover(|s| s.border_color(hue::zinc(700)))
            .when(busy, |this| this.opacity(0.6))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.selecting {
                    this.toggle_selected(&click_id, cx)
                } else {
                    this.inspect(&click_id, window, cx)
                }
            }))
            .child(div().w(px(2.)).flex_none().bg(card_accent(column)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .px_3()
                    .py_2p5()
                    .gap_1p5()
                    .child(top)
                    .when_some(goal, |this, g| {
                        this.child(
                            small_text(12.5)
                                .text_color(hue::zinc(200))
                                .line_clamp(2)
                                .child(g),
                        )
                    })
                    .children(progress_row)
                    .child(bottom),
            )
            .test_support()
            .into_any_element()
    }
}
