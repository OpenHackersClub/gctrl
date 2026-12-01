//! The issue detail panel (`IssueDetailPanel`): properties, labels, and the
//! Details, Comments and Events tabs. Descriptions, acceptance criteria and
//! comments render as Markdown.

use super::style::{Priority, actor_prefix, local_date, local_date_time, status_color, thousands};
use crate::kernel::api::board::{self, Comment, Issue, IssueEvent, NewComment};
use crate::kernel::{self, KernelError};
use crate::platform::external_url;
use crate::shell::toast;
use crate::ui::{hue, pill};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, px,
};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    Details,
    Comments,
    Events,
}

pub type UpdateFn = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct IssueDetail {
    pub issue: Issue,
    pub comments: Vec<Comment>,
    pub events: Vec<IssueEvent>,
    pub tab: DetailTab,
    pub draft: Entity<TextareaState>,
    pub submitting: bool,
    on_update: UpdateFn,
    _comments_task: Task<()>,
    _events_task: Task<()>,
}

impl IssueDetail {
    /// Load the issue's comments and events. `on_update` runs after a
    /// comment posts, so the page refreshes its issues.
    pub fn new(
        issue: Issue,
        on_update: UpdateFn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Add a comment...")
                .auto_grow(3, 8)
        });
        cx.observe(&draft, |_, _, cx| cx.notify()).detach();
        let comments_task = Self::load_comments(&issue.id, window, cx);
        let id = issue.id.clone();
        let events_task = kernel::run_in(
            window,
            cx,
            move |k| board::events(k, &id),
            |this: &mut Self, result, window, cx| {
                match result {
                    Ok(events) => this.events = events,
                    Err(e) => toast::kernel_error(window, cx, &e),
                }
                cx.notify();
            },
        );
        Self {
            issue,
            comments: Vec::new(),
            events: Vec::new(),
            tab: DetailTab::Details,
            draft,
            submitting: false,
            on_update,
            _comments_task: comments_task,
            _events_task: events_task,
        }
    }

    fn load_comments(id: &str, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let id = id.to_string();
        kernel::run_in(
            window,
            cx,
            move |k| board::comments(k, &id),
            |this: &mut Self, result, window, cx| {
                match result {
                    Ok(comments) => this.comments = comments,
                    Err(e) => toast::kernel_error(window, cx, &e),
                }
                cx.notify();
            },
        )
    }

    /// Replace the shown issue with a fresher copy of the same issue.
    pub fn refresh_issue(&mut self, issue: &Issue, cx: &mut Context<Self>) {
        if issue.id == self.issue.id && *issue != self.issue {
            self.issue = issue.clone();
            cx.notify();
        }
    }

    pub fn set_tab(&mut self, tab: DetailTab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
    }

    /// Post the draft comment, then reload comments and tell the page.
    pub fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.draft.read(cx).value().trim().to_string();
        if body.is_empty() || self.submitting {
            return;
        }
        self.submitting = true;
        cx.notify();
        let id = self.issue.id.clone();
        kernel::run_in(
            window,
            cx,
            move |k| -> Result<Vec<Comment>, KernelError> {
                board::add_comment(k, &id, &NewComment::by_user(body))?;
                board::comments(k, &id)
            },
            |this: &mut Self, result, window, cx| {
                this.submitting = false;
                match result {
                    Ok(comments) => {
                        this.comments = comments;
                        this.draft.update(cx, |d, cx| d.set_value("", window, cx));
                        (this.on_update)(window, cx);
                    }
                    Err(e) => toast::kernel_error(window, cx, &e),
                }
                cx.notify();
            },
        )
        .detach();
    }

    /// The sheet title: id and status.
    pub fn title(&self) -> Div {
        let color = status_color(self.issue.status);
        h_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(hue::emerald().opacity(0.8))
                    .child(self.issue.id.clone()),
            )
            .child(pill(self.issue.status.label(), color))
    }

    fn property(label: &'static str, value: impl IntoElement) -> Div {
        v_flex().gap(px(2.)).child(heading(label)).child(
            div()
                .text_size(px(13.))
                .text_color(hue::zinc(300))
                .child(value),
        )
    }

    fn properties(&self, cx: &mut Context<Self>) -> Div {
        let i = &self.issue;
        let priority = Priority::parse(&i.priority);
        let mut props: Vec<AnyElement> = vec![
            Self::property(
                "Priority",
                h_flex()
                    .gap_1p5()
                    .child(div().size(px(8.)).rounded_full().bg(priority.color()))
                    .child(priority.as_str()),
            )
            .into_any_element(),
            Self::property(
                "Assignee",
                match &i.assignee_name {
                    Some(name) => div()
                        .child(format!(
                            "{} {name}",
                            actor_prefix(i.assignee_type.as_deref())
                        ))
                        .into_any_element(),
                    None => div()
                        .text_color(hue::zinc(600))
                        .child("Unassigned")
                        .into_any_element(),
                },
            )
            .into_any_element(),
            Self::property("Cost", format!("${:.2}", i.total_cost_usd)).into_any_element(),
            Self::property("Tokens", thousands(i.total_tokens)).into_any_element(),
        ];
        if !i.session_ids.is_empty() {
            props.push(
                Self::property("Sessions", i.session_ids.len().to_string()).into_any_element(),
            );
        }
        if !i.pr_numbers.is_empty() {
            let prs: Vec<String> = i.pr_numbers.iter().map(|n| format!("#{n}")).collect();
            props.push(
                Self::property("PRs", div().text_color(hue::violet()).child(prs.join(", ")))
                    .into_any_element(),
            );
        }
        if let Some(n) = i.github_issue_number {
            let value = match i.github_url.clone() {
                Some(url) => div()
                    .id("github-link")
                    .cursor_pointer()
                    .text_color(hue::emerald().opacity(0.8))
                    .hover(|s| s.text_color(hue::emerald()))
                    .child(format!("#{n} ↗"))
                    .on_click(cx.listener(move |_, _, _, cx| external_url::open(&url, cx)))
                    .into_any_element(),
                None => div()
                    .text_color(hue::zinc(400))
                    .child(format!("#{n}"))
                    .into_any_element(),
            };
            props.push(Self::property("GitHub", value).into_any_element());
        }
        props.push(
            Self::property(
                "Created",
                div()
                    .text_xs()
                    .text_color(hue::zinc(500))
                    .child(local_date(&i.created_at)),
            )
            .into_any_element(),
        );
        let mut grid = v_flex().gap_2p5();
        let mut props = props.into_iter();
        while let Some(left) = props.next() {
            let right = props.next();
            grid = grid.child(
                h_flex()
                    .gap_4()
                    .child(div().flex_1().child(left))
                    .child(div().flex_1().children(right)),
            );
        }
        grid
    }

    fn details(&self) -> Div {
        let i = &self.issue;
        let description = i.description.as_deref().filter(|d| !d.is_empty());
        let criteria = i
            .acceptance_criteria
            .as_deref()
            .filter(|c| !c.trim().is_empty());
        let nothing = description.is_none()
            && i.session_ids.is_empty()
            && i.parent_id.is_none()
            && criteria.is_none()
            && i.blocked_by.is_empty()
            && i.blocking.is_empty();
        v_flex()
            .gap_4()
            .when_some(description, |el, d| {
                el.child(section(
                    "Description",
                    markdown(format!("desc-{}", i.id), d),
                ))
            })
            .child(section(
                "Created By",
                div().text_sm().text_color(hue::zinc(400)).child(format!(
                    "{} {}",
                    actor_prefix(Some(&i.created_by_type)),
                    i.created_by_name
                )),
            ))
            .when_some(i.parent_id.clone(), |el, parent| {
                el.child(section(
                    "Parent Issue",
                    h_flex().child(chip(parent, hue::emerald())),
                ))
            })
            .when(!i.session_ids.is_empty(), |el| {
                el.child(section(
                    "Linked Sessions",
                    v_flex()
                        .gap_1()
                        .items_start()
                        .children(i.session_ids.iter().map(|s| chip(s.clone(), cyan()))),
                ))
            })
            .when_some(criteria, |el, c| {
                el.child(section(
                    "Acceptance Criteria",
                    markdown(format!("ac-{}", i.id), c),
                ))
            })
            .when(!i.blocked_by.is_empty(), |el| {
                el.child(section(
                    "Blocked By",
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .children(i.blocked_by.iter().map(|id| chip(id.clone(), hue::rose()))),
                ))
            })
            .when(!i.blocking.is_empty(), |el| {
                el.child(section(
                    "Blocking",
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .children(i.blocking.iter().map(|id| chip(id.clone(), hue::amber()))),
                ))
            })
            .when(nothing, |el| {
                el.child(muted_center("No additional details"))
            })
    }

    fn comments_tab(&self, cx: &mut Context<Self>) -> Div {
        let can_send = !self.submitting && !self.draft.read(cx).value().trim().is_empty();
        v_flex()
            .gap_3()
            .children(self.comments.iter().map(|c| {
                v_flex()
                    .gap_1p5()
                    .p_3()
                    .bg(hue::zinc(900).opacity(0.4))
                    .border_1()
                    .border_color(hue::zinc(800).opacity(0.5))
                    .child(
                        h_flex()
                            .gap_2()
                            .text_size(px(11.))
                            .child(div().text_color(hue::zinc(400)).child(format!(
                                "{} {}",
                                actor_prefix(Some(&c.author_type)),
                                c.author_name
                            )))
                            .child(
                                div()
                                    .text_color(hue::zinc(600))
                                    .child(local_date_time(&c.created_at)),
                            ),
                    )
                    .child(markdown(format!("comment-{}", c.id), &c.body))
            }))
            .when(self.comments.is_empty(), |el| {
                el.child(muted_center("No comments yet"))
            })
            .child(
                v_flex()
                    .pt_2()
                    .gap_2()
                    .child(Textarea::new(&self.draft))
                    .child(
                        h_flex().child(
                            Button::new("add-comment")
                                .label(if self.submitting {
                                    "Sending…"
                                } else {
                                    "Comment"
                                })
                                .primary()
                                .small()
                                .disabled(!can_send)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.add_comment(window, cx)),
                                ),
                        ),
                    ),
            )
    }

    fn events_tab(&self) -> Div {
        if self.events.is_empty() {
            return v_flex().child(muted_center("No events recorded"));
        }
        let last = self.events.len() - 1;
        v_flex().children(self.events.iter().enumerate().map(|(ix, ev)| {
            h_flex()
                .items_start()
                .gap_3()
                .py_2()
                .child(
                    v_flex()
                        .items_center()
                        .h_full()
                        .child(
                            div()
                                .mt_1p5()
                                .size(px(6.))
                                .rounded_full()
                                .bg(hue::zinc(600)),
                        )
                        .when(ix < last, |el| {
                            el.child(div().w(px(1.)).flex_1().bg(hue::zinc(800)))
                        }),
                )
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            h_flex()
                                .gap_1()
                                .text_size(px(12.))
                                .child(
                                    div()
                                        .text_color(hue::zinc(500))
                                        .child(ev.actor_name.clone()),
                                )
                                .child(
                                    div()
                                        .text_color(hue::zinc(400))
                                        .child(ev.event_type.replace('_', " ")),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(hue::zinc(600))
                                .child(local_date_time(&ev.timestamp)),
                        ),
                )
        }))
    }

    fn tab_bar(&self, cx: &mut Context<Self>) -> Div {
        let tabs = [
            (DetailTab::Details, "details"),
            (DetailTab::Comments, "comments"),
            (DetailTab::Events, "events"),
        ];
        h_flex()
            .gap_1()
            .border_b_1()
            .border_color(hue::zinc(800).opacity(0.5))
            .children(tabs.map(|(tab, label)| {
                let active = self.tab == tab;
                let text = match tab {
                    DetailTab::Comments if !self.comments.is_empty() => {
                        format!("{} {}", label.to_uppercase(), self.comments.len())
                    }
                    _ => label.to_uppercase(),
                };
                div()
                    .id(label)
                    .px_3()
                    .py_2()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active {
                        hue::emerald()
                    } else {
                        hue::zinc(500)
                    })
                    .when(active, |el| el.border_b_2().border_color(hue::emerald()))
                    .hover(|s| s.text_color(hue::zinc(300)))
                    .child(text)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_tab(tab, cx)))
            }))
    }
}

impl Render for IssueDetail {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let i = &self.issue;
        let body = match self.tab {
            DetailTab::Details => self.details(),
            DetailTab::Comments => self.comments_tab(cx),
            DetailTab::Events => self.events_tab(),
        };
        v_flex()
            .id("issue-detail")
            .size_full()
            .gap_4()
            .overflow_y_scroll()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hue::zinc(100))
                    .child(i.title.clone()),
            )
            .child(self.properties(cx))
            .when(!i.labels.is_empty(), |el| {
                el.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(heading("Labels"))
                        .children(i.labels.iter().map(|l| chip(l.clone(), hue::zinc(400)))),
                )
            })
            .child(self.tab_bar(cx))
            .child(body)
    }
}

fn heading(text: &'static str) -> Div {
    div()
        .text_size(px(10.))
        .text_color(hue::zinc(600))
        .child(SharedString::from(text.to_uppercase()))
}

fn section(label: &'static str, body: impl IntoElement) -> Div {
    v_flex().gap_1p5().child(heading(label)).child(body)
}

fn chip(text: String, color: gpui_kit::Hsla) -> Div {
    div()
        .px_1p5()
        .py(px(1.))
        .text_xs()
        .text_color(color.opacity(0.8))
        .bg(color.opacity(0.1))
        .border_1()
        .border_color(color.opacity(0.2))
        .child(text)
}

fn cyan() -> gpui_kit::Hsla {
    gpui_kit::rgb(0x22d3ee).into()
}

fn muted_center(text: &'static str) -> Div {
    div()
        .py_4()
        .w_full()
        .flex()
        .justify_center()
        .text_sm()
        .text_color(hue::zinc(600))
        .child(text)
}

fn markdown(id: String, text: &str) -> TextView {
    TextView::markdown(SharedString::from(id), text.to_string())
        .selectable(true)
        .text_sm()
        .text_color(hue::zinc(300))
}
