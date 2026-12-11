//! The issue board at `/` and `/projects/:key`: the SPA's `KanbanBoard`,
//! `IssueCard`, `ProjectSelector`, `IssueDetailPanel` and
//! `CreateIssueDialog`, with the auto-dispatch sequence from `App.tsx`.
//!
//! Dragging a card to another column moves it at once and calls
//! `issues.move`; on error the card returns to its column. A move into In
//! Progress runs [`dispatch::run`].

pub mod card;
pub mod create;
pub mod detail;
pub mod dispatch;
pub mod page;
pub mod style;

use crate::kernel;
use crate::kernel::api::board::{self, AcceptanceRollup, Issue, IssueStatus};
use crate::shell::{BoardView, Nav, toast};
use crate::ui::hue;
use card::{CardPreview, DraggedIssue};
use gpui::{
    AnyElement, AppContext as _, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::{h_flex, v_flex};
use page::{BoardPage, BoardState};
use std::collections::HashMap;
use style::{VISIBLE_STATUSES, status_color};

pub struct IssueBoard {
    pub board: BoardState,
    /// Acceptance rollups by issue id, for the card badges.
    pub acceptance: HashMap<String, AcceptanceRollup>,
}

impl IssueBoard {
    pub fn new(
        project: Option<String>,
        nav: Nav,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            board: BoardState::new(project, BoardView::Kanban, nav),
            acceptance: HashMap::new(),
        };
        page::load_projects(&mut this, window, cx);
        this
    }

    /// The issues in `status`'s column, in list order.
    pub fn column(&self, status: IssueStatus) -> Vec<&Issue> {
        self.board
            .issues
            .iter()
            .flatten()
            .filter(|i| i.status == status)
            .collect()
    }

    /// Move `id` to `to` now and call `issues.move`. A failure puts the card
    /// back and shows the kernel's error; a move into In Progress then
    /// auto-dispatches.
    pub fn move_issue(
        &mut self,
        id: &str,
        to: IssueStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(issue) = self
            .board
            .issues
            .as_mut()
            .and_then(|list| list.iter_mut().find(|i| i.id == id))
        else {
            return;
        };
        let from = issue.status;
        if from == to {
            return;
        }
        let before = issue.clone();
        issue.status = to;
        cx.notify();
        let issue_id = id.to_string();
        kernel::run_in(
            window,
            cx,
            move |k| board::move_issue(k, &issue_id, to),
            move |this: &mut Self, result, window, cx| {
                match result {
                    Ok(moved) => {
                        if let Some(fresh) = moved.issue {
                            this.replace(fresh);
                        }
                        this.load_acceptance(vec![before.id.clone()], window, cx);
                        if to == IssueStatus::InProgress {
                            this.dispatch(before, window, cx);
                        }
                    }
                    Err(e) => {
                        if let Some(i) = this.find_mut(&before.id).filter(|i| i.status == to) {
                            i.status = from;
                        }
                        toast::kernel_error(window, cx, &e);
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    /// Run the auto-dispatch sequence for `issue`, then reload issues so the
    /// assignee shows.
    fn dispatch(&mut self, issue: Issue, window: &mut Window, cx: &mut Context<Self>) {
        let id = issue.id.clone();
        kernel::run_in(
            window,
            cx,
            move |k| dispatch::run(k, &issue),
            move |this: &mut Self, result, window, cx| {
                match result {
                    Ok(done) => toast::success(window, cx, done.message()),
                    Err(_) => toast::error(window, cx, dispatch::failure_message(&id)),
                }
                page::load_issues(this, window, cx);
            },
        )
        .detach();
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut Issue> {
        self.board.issues.as_mut()?.iter_mut().find(|i| i.id == id)
    }

    fn replace(&mut self, fresh: Issue) {
        if let Some(i) = self.find_mut(&fresh.id) {
            *i = fresh;
        }
    }

    /// `GET /issues/{id}/acceptance` for each id. Failures leave the badge
    /// off, as the SPA's `AcceptanceBadge` does.
    fn load_acceptance(&mut self, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        kernel::run_in(
            window,
            cx,
            move |k| {
                Ok(ids
                    .into_iter()
                    .filter_map(|id| board::acceptance(k, &id).ok().map(|r| (id, r)))
                    .collect::<Vec<_>>())
            },
            |this: &mut Self, result, _, cx| {
                if let Ok(rollups) = result {
                    this.acceptance.extend(rollups);
                    cx.notify();
                }
            },
        )
        .detach();
    }

    fn open_issue(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(issue) = self.board.issue(id).cloned() {
            page::open_detail(self, issue, window, cx);
        }
    }

    fn render_column(&self, status: IssueStatus, cx: &mut Context<Self>) -> AnyElement {
        let accent = status_color(status);
        let issues = self.column(status);
        let loading = self.board.issues.is_none();
        let cards: Vec<AnyElement> =
            if loading {
                vec![
                    card::skeleton().into_any_element(),
                    card::skeleton().into_any_element(),
                ]
            } else if issues.is_empty() {
                vec![
                    div()
                        .py_8()
                        .flex()
                        .justify_center()
                        .text_size(px(11.))
                        .text_color(hue::zinc(700))
                        .child("empty")
                        .into_any_element(),
                ]
            } else {
                issues
                    .iter()
                    .map(|issue| {
                        let rollup = self.acceptance.get(&issue.id).cloned();
                        let dragged = DraggedIssue {
                            id: issue.id.clone(),
                            status: issue.status,
                            issue: (*issue).clone(),
                            acceptance: rollup.clone(),
                        };
                        let id = issue.id.clone();
                        card::card(issue, rollup.as_ref())
                            .id(page::id("card", &issue.id))
                            .cursor_pointer()
                            .hover(|s| s.bg(hue::zinc(900)).border_color(hue::zinc(700)))
                            .on_drag(dragged, |d, _, _, cx| cx.new(|_| CardPreview(d.clone())))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_issue(&id, window, cx)
                            }))
                            .test_support()
                            .into_any_element()
                    })
                    .collect()
            };
        v_flex()
            .id(status.as_str())
            .flex_1()
            .min_w(px(220.))
            .max_w(px(320.))
            .h_full()
            .drag_over::<DraggedIssue>(move |style, d, _, _| {
                if d.status == status {
                    style
                } else {
                    style.bg(hue::emerald().opacity(0.05))
                }
            })
            .on_drop(cx.listener(move |this, d: &DraggedIssue, window, cx| {
                this.move_issue(&d.id, status, window, cx)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .px_2()
                    .py_2()
                    .mb_2()
                    .border_t_2()
                    .border_color(accent)
                    .child(div().size(px(6.)).rounded_full().bg(accent))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hue::zinc(400))
                            .child(status.label().to_uppercase()),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(10.))
                            .text_color(hue::zinc(600))
                            .child(issues.len().to_string()),
                    ),
            )
            .child(
                v_flex()
                    .id(page::id("cards", status.as_str()))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_2()
                    .px(px(2.))
                    .pb_4()
                    .children(cards),
            )
            .test_support()
            .into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(gate) = page::gate(
            self,
            "Select or create a project to start tracking issues",
            cx,
        ) {
            return gate;
        }
        if self.board.issues.is_none()
            && let Some(e) = &self.board.issues_error
        {
            return page::load_error(e, cx, |this: &mut Self, window, cx| {
                this.board.issues_error = None;
                page::load_issues(this, window, cx);
                cx.notify();
            });
        }
        h_flex()
            .id("kanban")
            .flex_1()
            .min_h_0()
            .items_start()
            .gap_3()
            .px_4()
            .py_3()
            .overflow_x_scroll()
            .children(
                VISIBLE_STATUSES
                    .into_iter()
                    .map(|s| self.render_column(s, cx))
                    .collect::<Vec<_>>(),
            )
            .into_any_element()
    }
}

impl BoardPage for IssueBoard {
    fn board(&self) -> &BoardState {
        &self.board
    }

    fn board_mut(&mut self) -> &mut BoardState {
        &mut self.board
    }

    fn project_changed(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.acceptance.clear();
    }

    fn issues_loaded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self
            .board
            .issues
            .iter()
            .flatten()
            .map(|i| i.id.clone())
            .collect();
        self.load_acceptance(ids, window, cx);
    }
}

impl Render for IssueBoard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .child(page::header(self, cx))
            .child(self.body(cx))
    }
}

#[cfg(test)]
pub(crate) mod tests;
