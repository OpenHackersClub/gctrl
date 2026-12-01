//! The kanban card (`IssueCard`), its acceptance badge (`AcceptanceBadge`)
//! and the preview that follows the pointer while a card is dragged.

use super::style::{Priority, actor_prefix};
use crate::kernel::api::board::{AcceptanceRollup, Issue, IssueStatus};
use crate::ui::hue;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, Div, FontWeight, Hsla, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, px, rgb,
};

/// The value a dragged card carries to the column it is dropped on.
#[derive(Debug, Clone)]
pub struct DraggedIssue {
    pub id: String,
    pub status: IssueStatus,
    pub issue: Issue,
    pub acceptance: Option<AcceptanceRollup>,
}

/// The card drawn under the pointer while dragging.
pub struct CardPreview(pub DraggedIssue);

impl Render for CardPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        card(&self.0.issue, self.0.acceptance.as_ref())
            .w(px(260.))
            .border_color(hue::emerald().opacity(0.3))
            .shadow_lg()
    }
}

fn tag(text: impl Into<SharedString>, fg: Hsla, bg: Hsla, border: Hsla) -> Div {
    div()
        .px_1p5()
        .py(px(1.))
        .text_size(px(10.))
        .text_color(fg)
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(text.into())
}

/// `AC passed/total`, rose when any check failed, emerald when all passed,
/// amber otherwise. Nothing when the issue has no checks.
pub fn acceptance_badge(rollup: Option<&AcceptanceRollup>) -> Option<Div> {
    let r = rollup.filter(|r| r.total > 0)?;
    let all = r.passed == r.total;
    let failed = r.failed > 0;
    let tone = if failed {
        hue::rose()
    } else if all {
        hue::emerald()
    } else {
        hue::amber()
    };
    let mark = if all {
        " ✓"
    } else if failed {
        " ✗"
    } else {
        ""
    };
    Some(tag(
        format!("AC {}/{}{mark}", r.passed, r.total),
        tone,
        tone.opacity(0.1),
        tone.opacity(0.2),
    ))
}

/// The card body: id and priority, title, then assignee, cost, acceptance,
/// labels and the GitHub issue or first PR.
pub fn card(issue: &Issue, acceptance: Option<&AcceptanceRollup>) -> Div {
    let priority = Priority::parse(&issue.priority);
    let agent = issue.assignee_type.as_deref() == Some("agent");
    let (assignee_fg, assignee_tone) = if agent {
        (rgb(0x22d3ee).into(), rgb(0x06b6d4).into())
    } else {
        (rgb(0xfcd34d).into(), rgb(0xf59e0b).into())
    };
    let assignee_tone: Hsla = assignee_tone;
    let stripe = if priority == Priority::None {
        hue::zinc(700)
    } else {
        priority.color()
    };

    v_flex()
        .relative()
        .gap_1p5()
        .px_3()
        .py_2p5()
        .bg(hue::zinc(900).opacity(0.8))
        .border_1()
        .border_color(hue::zinc(800))
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(2.))
                .bg(stripe),
        )
        .child(
            h_flex()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(hue::zinc(500))
                        .child(issue.id.clone()),
                )
                .when(priority != Priority::None, |el| {
                    el.child(
                        div()
                            .px_1p5()
                            .py(px(1.))
                            .text_size(px(9.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(priority.color())
                            .bg(priority.color().opacity(0.12))
                            .child(priority.badge()),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(hue::zinc(200))
                .line_clamp(2)
                .child(issue.title.clone()),
        )
        .child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .when_some(issue.assignee_name.clone(), |el, name| {
                    el.child(tag(
                        format!("{}{name}", actor_prefix(issue.assignee_type.as_deref())),
                        assignee_fg,
                        assignee_tone.opacity(0.1),
                        assignee_tone.opacity(0.2),
                    ))
                })
                .when(issue.total_cost_usd > 0., |el| {
                    el.child(
                        div()
                            .text_size(px(10.))
                            .text_color(hue::zinc(500))
                            .child(format!("${:.2}", issue.total_cost_usd)),
                    )
                })
                .children(acceptance_badge(acceptance))
                .children(issue.labels.iter().map(|l| {
                    tag(
                        l.clone(),
                        hue::zinc(400),
                        hue::zinc(800),
                        hue::zinc(700).opacity(0.5),
                    )
                }))
                .map(
                    |el| match (issue.github_issue_number, issue.pr_numbers.first()) {
                        (Some(n), _) => el.child(
                            div()
                                .ml_auto()
                                .text_size(px(10.))
                                .text_color(hue::zinc(500))
                                .child(format!("GH#{n}")),
                        ),
                        (None, Some(pr)) => el.child(
                            div()
                                .ml_auto()
                                .text_size(px(10.))
                                .text_color(hue::violet().opacity(0.6))
                                .child(format!("PR#{pr}")),
                        ),
                        (None, None) => el,
                    },
                ),
        )
}

/// A placeholder card while a column loads.
pub fn skeleton() -> Div {
    v_flex()
        .gap_2()
        .p_3()
        .bg(hue::zinc(900).opacity(0.4))
        .border_1()
        .border_color(hue::zinc(800).opacity(0.6))
        .child(div().h(px(12.)).w(px(64.)).rounded_sm().bg(hue::zinc(800)))
        .child(div().h(px(16.)).w_full().rounded_sm().bg(hue::zinc(800)))
        .child(div().h(px(12.)).w(px(96.)).rounded_sm().bg(hue::zinc(800)))
}
