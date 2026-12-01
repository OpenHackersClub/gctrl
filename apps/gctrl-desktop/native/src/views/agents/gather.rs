//! The gather dialog, ported from the SPA's `GatherDialog`: the user
//! desktops from `GET /api/macos/spaces` (the current one preselected), a
//! preview of how each run moves, and **Close the panes they leave behind**
//! (on by default). Confirm hands the choice to [`AgentsView::gather`].

use super::AgentsView;
use super::lanes::{GatherPreview, gather_preview};
use crate::kernel;
use crate::kernel::api::agents::{self, AgentRun, MacosSpace};
use crate::ui::hue;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    Context, IntoElement, ParentElement as _, Render, Styled as _, Task, WeakEntity, Window, div,
    px,
};

pub struct GatherDialog {
    board: WeakEntity<AgentsView>,
    pub preview: GatherPreview,
    /// None until the Spaces load; empty when the kernel has none to offer.
    pub spaces: Option<Vec<MacosSpace>>,
    pub space_id: Option<i64>,
    pub close_old: bool,
    _load: Task<()>,
}

/// `Name (Desktop 2)`, with `— this Space` on the current one.
pub fn space_label(s: &MacosSpace) -> String {
    let base = match &s.name {
        Some(n) if !n.is_empty() => format!("{n} ({})", s.system_label),
        _ => s.system_label.clone(),
    };
    if s.is_current {
        format!("{base} — this Space")
    } else {
        base
    }
}

impl GatherDialog {
    pub fn new(board: WeakEntity<AgentsView>, runs: Vec<AgentRun>, cx: &mut Context<Self>) -> Self {
        let preview = gather_preview(&runs);
        let load = kernel::run(cx, agents::spaces, |this, result, cx| {
            let desktops: Vec<MacosSpace> = result
                .unwrap_or_default()
                .into_iter()
                .filter(|s| s.kind == "user")
                .collect();
            this.space_id = desktops.iter().find(|s| s.is_current).map(|s| s.id);
            this.spaces = Some(desktops);
            cx.notify();
        });
        Self {
            board,
            preview,
            spaces: None,
            space_id: None,
            close_old: true,
            _load: load,
        }
    }

    fn current(&self) -> Option<i64> {
        self.spaces
            .as_ref()?
            .iter()
            .find(|s| s.is_current)
            .map(|s| s.id)
    }

    /// The Space to switch to; None stays on the current Space.
    pub fn target(&self) -> Option<i64> {
        if self.space_id == self.current() {
            None
        } else {
            self.space_id
        }
    }

    pub fn select_space(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        self.space_id = id;
        cx.notify();
    }

    pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (target, close_old) = (self.target(), self.close_old);
        self.board
            .update(cx, |board, cx| board.gather(target, close_old, window, cx))
            .ok();
    }
}

impl Render for GatherDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.board.upgrade().is_some_and(|b| b.read(cx).gathering);
        let spaces = self.spaces.clone().unwrap_or_default();
        let picker = if spaces.is_empty() {
            div()
                .text_color(hue::zinc(500))
                .child("This Space")
                .into_any_element()
        } else {
            let selected = spaces.iter().position(|s| Some(s.id) == self.space_id);
            let ids: Vec<i64> = spaces.iter().map(|s| s.id).collect();
            RadioGroup::vertical("gather-space")
                .children(
                    spaces
                        .iter()
                        .map(|s| Radio::new(("gather-space", s.id as usize)).label(space_label(s))),
                )
                .selected_index(selected)
                .on_change(cx.listener(move |this, ix: &usize, _, cx| {
                    this.select_space(ids.get(*ix).copied(), cx)
                }))
                .into_any_element()
        };

        v_flex()
            .gap_3()
            .text_size(px(12.))
            .text_color(hue::zinc(300))
            .child(div().text_size(px(11.)).text_color(hue::zinc(500)).child(
                "Opens one iTerm2 window on the chosen Space and resumes each run as a tab.",
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_color(hue::zinc(500)).child("Space"))
                    .child(picker),
            )
            .child(
                v_flex().gap_0p5().text_color(hue::zinc(400)).children(
                    self.preview
                        .lines()
                        .into_iter()
                        .map(|l| div().child(format!("· {l}"))),
                ),
            )
            .child(
                Checkbox::new("gather-close-old")
                    .label(
                        "Close the panes they leave behind (only when nothing but a shell is left)",
                    )
                    .checked(self.close_old)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.close_old = *on;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(
                        Button::new("gather-cancel")
                            .label("Cancel")
                            .ghost()
                            .small()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("gather-confirm")
                            .label(if busy { "Gathering…" } else { "Gather" })
                            .primary()
                            .small()
                            .disabled(busy || self.preview.actionable() == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space(id: i64, name: Option<&str>, current: bool) -> MacosSpace {
        MacosSpace {
            id,
            display_id: 0,
            display_uuid: String::new(),
            index: id,
            kind: "user".into(),
            name: name.map(str::to_string),
            system_label: format!("Desktop {id}"),
            is_current: current,
        }
    }

    #[test]
    fn space_labels_name_the_current_space() {
        assert_eq!(space_label(&space(1, None, true)), "Desktop 1 — this Space");
        assert_eq!(
            space_label(&space(2, Some("Focus"), false)),
            "Focus (Desktop 2)"
        );
    }
}
