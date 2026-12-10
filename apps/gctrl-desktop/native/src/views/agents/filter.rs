//! The Projects popover, ported from the SPA's `ProjectFilter`: one checkbox
//! per project with its run count and a live mark, a text filter, **All**,
//! **None**, **Live only**, and **only** per project. It reads the options
//! and hidden set from the board and writes changes back through
//! [`AgentsView::set_hidden`].

use super::AgentsView;
use super::lanes::{ProjectOption, hide_all_but_live};
use crate::ui::hue;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, WeakEntity, Window, div, px,
};
use std::collections::HashSet;

pub struct ProjectFilter {
    board: WeakEntity<AgentsView>,
    query: Entity<InputState>,
    _query_changed: Subscription,
}

impl ProjectFilter {
    pub fn new(board: WeakEntity<AgentsView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Filter projects"));
        let sub = cx.subscribe(&query, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            board,
            query,
            _query_changed: sub,
        }
    }

    /// Whether the text filter holds focus: keys typed there stay there.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.query.focus_handle(cx).is_focused(window)
    }

    /// Options whose key contains the query, case-insensitively.
    pub fn matches(options: &[ProjectOption], query: &str) -> Vec<ProjectOption> {
        let q = query.trim().to_lowercase();
        options
            .iter()
            .filter(|o| q.is_empty() || o.key.to_lowercase().contains(&q))
            .cloned()
            .collect()
    }

    fn update_hidden(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&[ProjectOption], &HashSet<String>) -> HashSet<String>,
    ) {
        self.board
            .update(cx, |board, cx| {
                let next = f(&board.projects, &board.hidden);
                board.set_hidden(next, cx);
            })
            .ok();
        cx.notify();
    }
}

/// Tick or untick `key`.
pub fn toggled(hidden: &HashSet<String>, key: &str) -> HashSet<String> {
    let mut next = hidden.clone();
    if !next.remove(key) {
        next.insert(key.to_string());
    }
    next
}

/// Show only `key`: hide every other project.
pub fn only(options: &[ProjectOption], key: &str) -> HashSet<String> {
    options
        .iter()
        .filter(|o| o.key != key)
        .map(|o| o.key.clone())
        .collect()
}

impl Render for ProjectFilter {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (options, hidden) = self
            .board
            .upgrade()
            .map(|b| {
                let b = b.read(cx);
                (b.projects.clone(), b.hidden.clone())
            })
            .unwrap_or_default();
        let query = self.query.read(cx).value().to_string();
        let matches = Self::matches(&options, &query);

        let actions = h_flex()
            .gap_3()
            .child(
                Button::new("filter-all")
                    .label("All")
                    .ghost()
                    .xsmall()
                    .on_click(
                        cx.listener(|this, _, _, cx| this.update_hidden(cx, |_, _| HashSet::new())),
                    ),
            )
            .child(
                Button::new("filter-none")
                    .label("None")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.update_hidden(cx, |o, _| o.iter().map(|o| o.key.clone()).collect())
                    })),
            )
            .child(
                Button::new("filter-live")
                    .label("Live only")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.update_hidden(cx, |o, _| hide_all_but_live(o))
                    })),
            );

        let mut list = v_flex()
            .id("project-filter-list")
            .max_h(px(320.))
            .overflow_y_scroll()
            .py_1();
        for o in &matches {
            let key = o.key.clone();
            let only_key = o.key.clone();
            list = list.child(
                h_flex()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .child(
                        Checkbox::new(SharedString::from(format!("project-option-{}", o.key)))
                            .checked(!hidden.contains(&o.key))
                            .on_click(cx.listener(move |this, _: &bool, _, cx| {
                                let key = key.clone();
                                this.update_hidden(cx, move |_, h| toggled(h, &key))
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(hue::zinc(200))
                            .child(o.key.clone()),
                    )
                    .when(o.live, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .size(px(6.))
                                .rounded_full()
                                .bg(hue::emerald()),
                        )
                    })
                    .child(div().text_color(hue::zinc(600)).child(o.runs.to_string()))
                    .child(
                        Button::new(SharedString::from(format!("project-only-{}", o.key)))
                            .label("only")
                            .ghost()
                            .xsmall()
                            .tooltip(format!("Show only {}", o.key))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let key = only_key.clone();
                                this.update_hidden(cx, move |o, _| only(o, &key))
                            })),
                    ),
            );
        }
        if matches.is_empty() {
            list = list.child(
                div()
                    .px_2()
                    .py_2()
                    .text_color(hue::zinc(600))
                    .child("No projects match."),
            );
        }

        v_flex()
            .w(px(288.))
            .text_size(px(11.))
            .child(
                v_flex()
                    .gap_2()
                    .pb_2()
                    .border_b_1()
                    .border_color(hue::zinc(800))
                    .child(Input::new(&self.query).id("project-filter-input").small())
                    .child(actions),
            )
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt(key: &str, live: bool) -> ProjectOption {
        ProjectOption {
            key: key.into(),
            runs: 1,
            live,
        }
    }

    #[test]
    fn text_filter_matches_case_insensitively() {
        let options = [opt("api", false), opt("Web", true)];
        let keys: Vec<String> = ProjectFilter::matches(&options, " we ")
            .into_iter()
            .map(|o| o.key)
            .collect();
        assert_eq!(keys, vec!["Web"]);
        assert_eq!(ProjectFilter::matches(&options, "").len(), 2);
    }

    #[test]
    fn only_hides_every_other_project_and_toggle_flips_one() {
        let options = [opt("api", false), opt("web", true), opt("cli", false)];
        let hidden = only(&options, "web");
        assert!(hidden.contains("api") && hidden.contains("cli") && !hidden.contains("web"));
        let back = toggled(&hidden, "api");
        assert!(!back.contains("api"));
        assert!(toggled(&back, "api").contains("api"));
    }
}
