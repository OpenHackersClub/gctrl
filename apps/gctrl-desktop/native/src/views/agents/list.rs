//! The board's **List** layout: one row per run, filtered by column tab and
//! sorted by Status, Project or Updated. Behavior:
//! `vault/specs/architecture/apps/agent-panel.md` § Board page item 10.
//!
//! - Rows have a fixed height and render through `uniform_list`, so a board
//!   of hundreds of runs lays out only the rows in view.
//! - The scroll handle and the keyboard selection live on the view, so a
//!   5 s poll keeps both.

use super::board::{card_accent, column_accent, harness_mark, small_text, status_chip};
use super::lanes::{
    Column, card_goal, card_headline, column_for, format_usage, locale_cmp, millis,
};
use super::{AgentsView, BoardStatus};
use crate::kernel::api::agents::AgentRun;
use crate::platform::external_url;
use crate::ui::{self, hue, time};
use chrono::{DateTime, Utc};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
    relative, uniform_list,
};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::ops::Range;

/// Height of a list row.
const ROW_H: f32 = 52.;

/// The board's two layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    #[default]
    Kanban,
    List,
}

impl Layout {
    pub const ALL: [Layout; 2] = [Layout::Kanban, Layout::List];

    pub fn label(self) -> &'static str {
        match self {
            Layout::Kanban => "Kanban",
            Layout::List => "List",
        }
    }

    /// The value stored in the prefs file.
    pub fn key(self) -> &'static str {
        match self {
            Layout::Kanban => "kanban",
            Layout::List => "list",
        }
    }

    pub fn parse(key: &str) -> Option<Layout> {
        Layout::ALL.into_iter().find(|l| l.key() == key)
    }
}

/// A tab of the list: every open run, or one column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListTab {
    /// Every column but Done.
    #[default]
    Open,
    Only(Column),
}

impl ListTab {
    pub const ALL: [ListTab; 6] = [
        ListTab::Open,
        ListTab::Only(Column::NeedsYou),
        ListTab::Only(Column::Running),
        ListTab::Only(Column::Idle),
        ListTab::Only(Column::Resumable),
        ListTab::Only(Column::Done),
    ];

    pub fn label(self) -> &'static str {
        match self {
            ListTab::Open => "Open",
            ListTab::Only(c) => c.label(),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ListTab::Open => "open",
            ListTab::Only(Column::NeedsYou) => "needs-you",
            ListTab::Only(Column::Running) => "running",
            ListTab::Only(Column::Idle) => "idle",
            ListTab::Only(Column::Resumable) => "resumable",
            ListTab::Only(Column::Done) => "done",
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    pub fn includes(self, c: Column) -> bool {
        match self {
            ListTab::Open => c != Column::Done,
            ListTab::Only(only) => only == c,
        }
    }
}

/// What the list sorts by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    /// Column urgency, then newest first.
    #[default]
    Status,
    /// Project name, then newest first.
    Project,
    /// Newest first.
    Updated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sort {
    pub key: SortKey,
    pub reversed: bool,
}

impl Sort {
    /// A click on a header: the same header again reverses the order, a
    /// different one sorts by it in its natural order.
    pub fn click(self, key: SortKey) -> Sort {
        if self.key == key {
            Sort {
                key,
                reversed: !self.reversed,
            }
        } else {
            Sort {
                key,
                reversed: false,
            }
        }
    }
}

/// Runs per tab over the shown projects, in [`ListTab::ALL`] order.
pub fn tab_counts(
    runs: &[AgentRun],
    needs_you: &HashSet<String>,
    hidden: &HashSet<String>,
) -> [usize; 6] {
    let mut counts = [0; 6];
    for r in runs.iter().filter(|r| !hidden.contains(&r.project_key)) {
        let c = column_for(r, needs_you);
        for (i, tab) in ListTab::ALL.iter().enumerate() {
            if tab.includes(c) {
                counts[i] += 1;
            }
        }
    }
    counts
}

/// The rows of `tab`, sorted: indexes into `runs`.
pub fn row_order(
    runs: &[AgentRun],
    needs_you: &HashSet<String>,
    hidden: &HashSet<String>,
    tab: ListTab,
    sort: Sort,
) -> Vec<usize> {
    let mut rows: Vec<(usize, Column)> = runs
        .iter()
        .enumerate()
        .filter(|(_, r)| !hidden.contains(&r.project_key))
        .map(|(i, r)| (i, column_for(r, needs_you)))
        .filter(|(_, c)| tab.includes(*c))
        .collect();
    let newest = |a: usize, b: usize| millis(&runs[b].updated_at).cmp(&millis(&runs[a].updated_at));
    rows.sort_by(|&(a, ca), &(b, cb)| {
        let primary = match sort.key {
            SortKey::Status => ca.index().cmp(&cb.index()),
            SortKey::Project => locale_cmp(&runs[a].project_key, &runs[b].project_key),
            SortKey::Updated => Ordering::Equal,
        };
        primary
            .then_with(|| newest(a, b))
            .then_with(|| runs[a].id.cmp(&runs[b].id))
    });
    if sort.reversed {
        rows.reverse();
    }
    rows.into_iter().map(|(i, _)| i).collect()
}

/// The id `step` rows from `current` in `ids`, clamped to the ends; the
/// first id when nothing is selected or the selection left the list.
pub fn move_selection(ids: &[&str], current: Option<&str>, step: isize) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let next = match ids.iter().position(|i| Some(*i) == current) {
        None => 0,
        Some(i) => (i as isize + step).clamp(0, ids.len() as isize - 1) as usize,
    };
    Some(ids[next].to_string())
}

impl AgentsView {
    /// Switch between Kanban and List, and store the choice.
    pub fn set_layout(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if self.layout == layout {
            return;
        }
        self.layout = layout;
        self.save_prefs();
        // ↑, ↓ and Enter read the page's key handler.
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn set_list_tab(&mut self, tab: ListTab, cx: &mut Context<Self>) {
        self.list_tab = tab;
        cx.notify();
    }

    /// Sort by `key`, or reverse the order when the list already sorts by it.
    pub fn sort_list(&mut self, key: SortKey, cx: &mut Context<Self>) {
        self.list_sort = self.list_sort.click(key);
        cx.notify();
    }

    /// The shown rows, in order.
    pub(super) fn list_rows(&self) -> Vec<&AgentRun> {
        let Some(d) = &self.data else {
            return Vec::new();
        };
        row_order(
            &d.runs,
            &self.needs_you,
            &self.hidden,
            self.list_tab,
            self.list_sort,
        )
        .into_iter()
        .map(|i| &d.runs[i])
        .collect()
    }

    /// Keys of the List layout when the page holds the focus: ↑ and ↓ move
    /// the selection, Enter opens the pane. Returns whether the key was used.
    pub(super) fn list_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.layout != Layout::List || !self.focus.is_focused(window) {
            return false;
        }
        let step = match key {
            "down" => 1,
            "up" => -1,
            "enter" => {
                if let Some(id) = self.list_selected.clone() {
                    self.show(&id, window, cx);
                }
                return true;
            }
            _ => return false,
        };
        let rows = self.list_rows();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        if let Some(next) = move_selection(&ids, self.list_selected.as_deref(), step) {
            if let Some(ix) = ids.iter().position(|i| *i == next) {
                self.list_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            }
            self.list_selected = Some(next);
        }
        cx.notify();
        true
    }

    /// The tabs, the header and the rows.
    pub(super) fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let runs = self.data.as_ref().map_or(&[][..], |d| &d.runs[..]);
        let counts = tab_counts(runs, &self.needs_you, &self.hidden);
        let tabs = h_flex()
            .gap_1()
            .px_4()
            .py_2()
            .children(ListTab::ALL.into_iter().map(|t| {
                let button = Button::new(SharedString::from(format!("agents-tab-{}", t.key())))
                    .label(format!("{} {}", t.label(), counts[t.index()]))
                    .xsmall();
                let button = if t == self.list_tab {
                    button.primary()
                } else {
                    button.ghost()
                };
                button.on_click(cx.listener(move |this, _, _, cx| this.set_list_tab(t, cx)))
            }));

        let body = match self.status() {
            BoardStatus::Starting => ui::kernel_starting().into_any_element(),
            BoardStatus::Error(text) => {
                ui::error_state(text, cx.listener(|this, _, _, cx| this.reload(true, cx)))
                    .into_any_element()
            }
            _ => {
                let n = self.list_rows().len();
                if n == 0 {
                    ui::empty(if self.hidden.is_empty() {
                        "No runs in this tab."
                    } else {
                        "No runs in this tab for the shown projects."
                    })
                    .into_any_element()
                } else {
                    uniform_list(
                        "agents-list-rows",
                        n,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            let now = Utc::now();
                            let rows = this.list_rows();
                            range
                                .filter_map(|i| rows.get(i).copied())
                                .map(|run| this.render_list_row(run, now, cx))
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.list_scroll)
                    .flex_1()
                    .min_h_0()
                    .into_any_element()
                }
            }
        };
        v_flex()
            .size_full()
            .min_w_0()
            .child(tabs)
            .child(self.render_list_header(cx))
            .child(body)
            .into_any_element()
    }

    fn render_list_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let head = |key: SortKey, id: &'static str, label: &'static str, w: Option<f32>| {
            let active = self.list_sort.key == key;
            let arrow = match (active, self.list_sort.reversed) {
                (false, _) => "",
                (true, false) => " ▾",
                (true, true) => " ▴",
            };
            let d = div()
                .id(id)
                .cursor_pointer()
                .text_color(if active {
                    hue::zinc(200)
                } else {
                    hue::zinc(500)
                })
                .hover(|s| s.text_color(hue::zinc(200)))
                .on_click(cx.listener(move |this, _, _, cx| this.sort_list(key, cx)))
                .child(format!("{label}{arrow}"))
                .test_support();
            match w {
                Some(w) if w > 100. && w < 200. => d.w(px(w)).flex_shrink(1.).min_w_0(),
                Some(w) => d.w(px(w)).flex_none(),
                None => d.flex_1().min_w_0(),
            }
        };
        h_flex()
            .gap_3()
            .px_4()
            .py_1p5()
            .border_b_1()
            .border_color(hue::zinc(800))
            .text_size(px(11.))
            .when(self.selecting, |d| d.child(div().w(px(16.)).flex_none()))
            .child(head(
                SortKey::Status,
                "agents-sort-status",
                "Status",
                Some(92.),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(hue::zinc(500))
                    .child("Run"),
            )
            .child(head(
                SortKey::Project,
                "agents-sort-project",
                "Project",
                Some(120.),
            ))
            .child(
                div()
                    .w(px(240.))
                    .flex_shrink(1.)
                    .min_w_0()
                    .overflow_hidden()
                    .text_color(hue::zinc(500))
                    .child("Progress"),
            )
            .child(
                div()
                    .w(px(150.))
                    .flex_shrink(1.)
                    .min_w_0()
                    .overflow_hidden()
                    .text_color(hue::zinc(500))
                    .child("Branch"),
            )
            .child(
                div()
                    .w(px(64.))
                    .flex_none()
                    .text_color(hue::zinc(500))
                    .child("Usage"),
            )
            .child(head(
                SortKey::Updated,
                "agents-sort-updated",
                "Updated",
                Some(72.),
            ))
            .child(div().w(px(76.)).flex_none())
            .into_any_element()
    }

    fn render_list_row(
        &self,
        run: &AgentRun,
        now: DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column = column_for(run, &self.needs_you);
        let accent = column_accent(column);
        let (mark, mark_color, mark_title) = harness_mark(run.harness);
        let status = run.progress.as_ref().and_then(|p| p.status.clone());
        let chip = status.as_deref().and_then(status_chip);
        let step = run
            .progress
            .as_ref()
            .and_then(|p| p.current_step.clone().or_else(|| p.summary.clone()))
            .filter(|t| !t.is_empty());
        let (done, total) = run
            .progress
            .as_ref()
            .map_or((0, 0), |p| (p.steps_done, p.steps_total));
        let blocked = run.live.is_none() && !run.cwd_exists;
        let busy = self.opening.as_deref() == Some(run.id.as_str());
        let selected = self.selected.contains(&run.id);
        let inspected = self.inspected.as_deref() == Some(run.id.as_str());
        let cursor = self.list_selected.as_deref() == Some(run.id.as_str());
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
            run.resume_command.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
        .into();

        let run_cell = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                h_flex()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        div()
                            .id(SharedString::from(format!("list-harness-{}", run.id)))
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
                        small_text(12.5)
                            .truncate()
                            .text_color(if run.name.is_some() {
                                hue::zinc(200)
                            } else {
                                hue::zinc(500)
                            })
                            .child(card_headline(run)),
                    )
                    .when_some(run.worktree.clone(), |d, w| {
                        d.child(
                            small_text(11.)
                                .flex_none()
                                .text_color(hue::zinc(500))
                                .child(format!("[/{w}]")),
                        )
                    }),
            )
            .child(
                small_text(11.5)
                    .truncate()
                    .text_color(hue::zinc(400))
                    .child(card_goal(run).unwrap_or_default()),
            );

        let progress_cell = v_flex()
            .w(px(240.))
            .flex_shrink(1.)
            .min_w_0()
            .overflow_hidden()
            .gap(px(3.))
            .child(
                h_flex()
                    .gap_1p5()
                    .min_w_0()
                    .when_some(chip.zip(status.clone()), |d, (c, s)| {
                        d.child(ui::pill(s.to_uppercase(), c).text_size(px(9.)).flex_none())
                    })
                    .child(
                        small_text(11.)
                            .truncate()
                            .text_color(hue::zinc(400))
                            .child(step.unwrap_or_default()),
                    ),
            )
            .when(total > 0, |d| {
                d.child(
                    h_flex()
                        .gap_1p5()
                        .child(
                            div()
                                .w(px(120.))
                                .h(px(4.))
                                .bg(hue::zinc(800))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(done.min(total) as f32 / total as f32))
                                        .bg(hue::emerald()),
                                ),
                        )
                        .child(
                            small_text(10.)
                                .text_color(hue::zinc(500))
                                .child(format!("{done}/{total}")),
                        ),
                )
            });

        let branch_cell = h_flex()
            .w(px(150.))
            .flex_shrink(1.)
            .min_w_0()
            .overflow_hidden()
            .gap_1p5()
            .min_w_0()
            .child(
                small_text(11.)
                    .truncate()
                    .text_color(hue::zinc(500))
                    .child(run.git_branch.clone().unwrap_or_default()),
            )
            .when_some(run.pr.clone(), |d, pr| {
                let url = pr.url.clone();
                d.child(
                    div()
                        .id(SharedString::from(format!("list-pr-{}", run.id)))
                        .flex_none()
                        .px_1p5()
                        .cursor_pointer()
                        .text_size(px(10.))
                        .text_color(hue::violet())
                        .bg(hue::violet().opacity(0.1))
                        .border_1()
                        .border_color(hue::violet().opacity(0.2))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            external_url::open(&url, cx)
                        })
                        .child(format!("#{}", pr.number))
                        .test_support(),
                )
            });

        let open_id = run.id.clone();
        let click_id = run.id.clone();
        let check_id = run.id.clone();
        h_flex()
            .id(SharedString::from(format!("agent-row-{}", run.id)))
            .h(px(ROW_H))
            .w_full()
            .gap_3()
            .px_4()
            .items_center()
            .border_b_1()
            .border_color(hue::zinc(900))
            .border_l_2()
            .border_color(if inspected || selected {
                hue::emerald().opacity(0.7)
            } else if cursor {
                hue::zinc(600)
            } else {
                gpui_kit::transparent_black()
            })
            .when(inspected || selected || cursor, |d| d.bg(hue::zinc(900)))
            .cursor_pointer()
            .hover(|s| s.bg(hue::zinc(900)))
            .when(busy, |d| d.opacity(0.6))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.list_selected = Some(click_id.clone());
                if this.selecting {
                    this.toggle_selected(&click_id, cx)
                } else {
                    this.inspect(&click_id, window, cx)
                }
            }))
            .when(self.selecting, |d| {
                d.child(
                    Checkbox::new(SharedString::from(format!("list-select-{check_id}")))
                        .checked(selected)
                        .tab_stop(false),
                )
            })
            .child(
                div().w(px(92.)).flex_none().child(
                    h_flex()
                        .gap_1p5()
                        .child(div().size(px(6.)).rounded_full().bg(card_accent(column)))
                        .child(
                            small_text(11.)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(accent)
                                .child(column.label()),
                        ),
                ),
            )
            .child(run_cell)
            .child(
                small_text(11.5)
                    .w(px(120.))
                    .flex_shrink(1.)
                    .min_w_0()
                    .overflow_hidden()
                    .truncate()
                    .text_color(hue::zinc(300))
                    .child(run.project_key.clone()),
            )
            .child(progress_cell)
            .child(branch_cell)
            .child(
                small_text(11.)
                    .w(px(64.))
                    .flex_none()
                    .text_color(hue::zinc(400))
                    .child(format_usage(run).unwrap_or_default()),
            )
            .child(
                v_flex()
                    .w(px(72.))
                    .flex_none()
                    .child(
                        small_text(11.)
                            .text_color(hue::zinc(500))
                            .child(time::relative(&run.updated_at, now)),
                    )
                    .when(queued, |d| {
                        d.child(
                            small_text(9.)
                                .text_color(hue::amber())
                                .child("waiting to move"),
                        )
                    }),
            )
            .child(div().w(px(76.)).flex_none().when(!self.selecting, |d| {
                d.child(
                    Button::new(SharedString::from(format!("agent-row-iterm-{}", run.id)))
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
                            // The row's own click opens the pane.
                            cx.stop_propagation();
                            this.open_run(&open_id, window, cx)
                        })),
                )
            }))
            .test_support()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_click_sorts_and_a_second_click_reverses() {
        let s = Sort::default();
        assert_eq!(
            s,
            Sort {
                key: SortKey::Status,
                reversed: false
            }
        );
        let s = s.click(SortKey::Project);
        assert_eq!(
            s,
            Sort {
                key: SortKey::Project,
                reversed: false
            }
        );
        let s = s.click(SortKey::Project);
        assert!(s.reversed);
        let s = s.click(SortKey::Updated);
        assert_eq!(
            s,
            Sort {
                key: SortKey::Updated,
                reversed: false
            }
        );
        assert!(Sort::default().click(SortKey::Status).reversed);
    }

    #[test]
    fn selection_moves_clamps_and_restarts_when_the_row_is_gone() {
        let ids = ["a", "b", "c"];
        assert_eq!(move_selection(&ids, None, 1).as_deref(), Some("a"));
        assert_eq!(move_selection(&ids, None, -1).as_deref(), Some("a"));
        assert_eq!(move_selection(&ids, Some("b"), 1).as_deref(), Some("c"));
        assert_eq!(move_selection(&ids, Some("c"), 1).as_deref(), Some("c"));
        assert_eq!(move_selection(&ids, Some("zz"), 1).as_deref(), Some("a"));
        assert_eq!(move_selection(&[], Some("a"), 1), None);
    }

    #[test]
    fn tabs_and_layouts_round_trip_their_keys() {
        for l in Layout::ALL {
            assert_eq!(Layout::parse(l.key()), Some(l));
        }
        assert_eq!(Layout::parse("grid"), None);
        assert!(ListTab::Open.includes(Column::Running));
        assert!(!ListTab::Open.includes(Column::Done));
        assert!(ListTab::Only(Column::Done).includes(Column::Done));
    }
}
