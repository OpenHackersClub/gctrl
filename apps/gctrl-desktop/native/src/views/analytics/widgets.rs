//! Building blocks the Analytics tabs share: cards, KPI tiles, tables,
//! percentage bars, segmented choices and status badges.

use crate::kernel::KernelError;
use crate::kernel::api::analytics::{CreatedBy, SessionStatus};
use crate::shell::toast;
use crate::ui::{self, hue};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Toggle, ToggleGroup};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Div, FontWeight, Hsla, IntoElement, ParentElement as _,
    SharedString, Styled as _, Window, div, px, relative,
};

/// Monospace face for ids, prompts and numbers.
pub const MONO: &str = "Menlo";

/// Toast `e` in the window behind `handle`. Results delivered by
/// `kernel::run` carry no window, so tabs keep their window's handle.
pub fn toast_error(handle: AnyWindowHandle, e: &KernelError, cx: &mut App) {
    handle
        .update(cx, |_, window, cx| toast::kernel_error(window, cx, e))
        .ok();
}

/// A bordered card with a title row; content follows as children.
pub fn panel(title: impl Into<SharedString>, subtitle: Option<String>) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded_md()
        .border_1()
        .border_color(hue::zinc(800))
        .bg(hue::zinc(900).opacity(0.4))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .px_4()
                .py_3()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hue::zinc(100))
                        .child(title.into()),
                )
                .children(subtitle.map(|s| {
                    div()
                        .text_size(px(11.))
                        .font_family(MONO)
                        .text_color(hue::zinc(500))
                        .child(s)
                })),
        )
}

/// Muted text inside a card for an empty section.
pub fn empty_row(text: impl Into<SharedString>) -> Div {
    div()
        .px_4()
        .pb_4()
        .text_sm()
        .text_color(hue::zinc(500))
        .child(text.into())
}

/// A small footnote under a tab.
pub fn note(text: impl Into<SharedString>) -> Div {
    div()
        .px_1()
        .text_size(px(11.))
        .font_family(MONO)
        .text_color(hue::zinc(600))
        .child(text.into())
}

/// A KPI tile: uppercase label over a large value; `accent` tints it.
pub fn kpi(label: impl Into<SharedString>, value: impl Into<SharedString>, accent: bool) -> Div {
    if accent {
        tile(label, value, hue::emerald())
            .border_color(hue::emerald().opacity(0.3))
            .bg(hue::emerald().opacity(0.05))
    } else {
        tile(label, value, hue::zinc(100))
    }
}

/// A KPI tile with the value in `color`.
pub fn tile(label: impl Into<SharedString>, value: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(hue::zinc(800))
        .bg(hue::zinc(900).opacity(0.4))
        .child(
            div()
                .mb_1()
                .text_size(px(11.))
                .font_family(MONO)
                .text_color(hue::zinc(500))
                .child(label.into().to_uppercase()),
        )
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(value.into()),
        )
}

/// A table column: header text, fixed width (`None` shares the rest) and
/// alignment.
#[derive(Clone, Copy)]
pub struct Col {
    pub label: &'static str,
    pub width: Option<f32>,
    pub right: bool,
}

pub const fn col(label: &'static str) -> Col {
    Col {
        label,
        width: None,
        right: false,
    }
}

pub const fn col_w(label: &'static str, width: f32, right: bool) -> Col {
    Col {
        label,
        width: Some(width),
        right,
    }
}

fn cell_box(col: &Col) -> Div {
    let d = div()
        .px_2()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis();
    let d = match col.width {
        Some(w) => d.w(px(w)).flex_shrink_0(),
        None => d.flex_1().min_w_0(),
    };
    if col.right { d.flex().justify_end() } else { d }
}

/// The header row of a table.
pub fn header(cols: &[Col]) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(32.))
        .px_2()
        .border_y_1()
        .border_color(hue::zinc(800))
        .bg(hue::zinc(900).opacity(0.3))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(hue::zinc(500))
        .children(cols.iter().map(|c| cell_box(c).child(c.label)))
}

/// One body row of a table; `cells` line up with `cols`.
pub fn row(cols: &[Col], cells: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(ROW_HEIGHT))
        .px_2()
        .border_b_1()
        .border_color(hue::zinc(800).opacity(0.6))
        .text_sm()
        .children(
            cols.iter()
                .zip(cells)
                .map(|(c, cell)| cell_box(c).child(cell)),
        )
}

pub const ROW_HEIGHT: f32 = 34.;

/// A table: header and rows.
pub fn table(cols: &[Col], rows: Vec<Vec<AnyElement>>) -> Div {
    div()
        .flex()
        .flex_col()
        .child(header(cols))
        .children(rows.into_iter().map(|cells| row(cols, cells)))
}

/// Coloured text, for table cells.
pub fn text(s: impl Into<SharedString>, color: Hsla) -> AnyElement {
    div()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_color(color)
        .child(s.into())
        .into_any_element()
}

/// A labelled bar: `label`, a bar filled to `pct` (0–100), the count and
/// the percentage.
pub fn bar_row(label: AnyElement, pct: f64, count: String, color: Hsla) -> Div {
    let frac = (pct.clamp(0.0, 100.0) / 100.0) as f32;
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_4()
        .py_2()
        .border_t_1()
        .border_color(hue::zinc(800))
        .text_sm()
        .font_family(MONO)
        .child(
            div()
                .w(px(112.))
                .flex_shrink_0()
                .overflow_hidden()
                .child(label),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .h(px(8.))
                .bg(hue::zinc(900))
                .border_1()
                .border_color(hue::zinc(800))
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(relative(frac))
                        .bg(color.opacity(0.4)),
                ),
        )
        .child(
            div()
                .w(px(64.))
                .flex()
                .justify_end()
                .text_color(hue::zinc(400))
                .child(count),
        )
        .child(
            div()
                .w(px(56.))
                .flex()
                .justify_end()
                .text_color(hue::zinc(500))
                .child(super::format::percent(pct)),
        )
}

/// A single-choice segmented control. Clicking the chosen item again keeps
/// it chosen.
pub fn segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    current: T,
    on_pick: impl Fn(T, &mut Window, &mut App) + 'static,
) -> ToggleGroup {
    let values: Vec<T> = options.iter().map(|(v, _)| *v).collect();
    ToggleGroup::new(id)
        .single()
        .segmented()
        .xsmall()
        .children(options.iter().map(|(v, label)| {
            Toggle::new(SharedString::from(*label))
                .label(*label)
                .checked(*v == current)
        }))
        .on_click(move |checked: &Vec<bool>, window, cx| {
            if let Some(i) = checked.iter().position(|c| *c) {
                on_pick(values[i], window, cx);
            }
        })
}

/// The status badge of a session; a running session shows `live`.
pub fn status_badge(status: &SessionStatus, live: bool) -> Div {
    if live {
        return ui::pill("● live", hue::emerald());
    }
    let color = match status {
        SessionStatus::Failed => hue::rose(),
        SessionStatus::Cancelled => hue::amber(),
        _ => hue::zinc(400),
    };
    ui::pill(SharedString::from(status.as_str().to_string()), color)
}

/// `internal (api)`: the filter vocabulary, then the raw provenance.
pub fn provenance(created_by: CreatedBy) -> Div {
    let color = match created_by.view() {
        "internal" => hue::emerald(),
        "external" => hue::sky(),
        _ => hue::zinc(500),
    };
    div()
        .flex()
        .gap_1()
        .text_size(px(11.))
        .font_family(MONO)
        .child(
            div()
                .text_color(color)
                .child(created_by.view().to_uppercase()),
        )
        .child(
            div()
                .text_color(hue::zinc(600))
                .child(format!("({})", created_by.as_str())),
        )
}

/// The colour of an HTTP status code.
pub fn http_color(code: u16) -> Hsla {
    match code {
        500.. => hue::rose(),
        400..=499 => hue::amber(),
        300..=399 => hue::zinc(400),
        _ => hue::emerald(),
    }
}

/// An inline code span.
pub fn code(s: impl Into<SharedString>) -> Div {
    div()
        .font_family(MONO)
        .text_color(hue::zinc(200))
        .child(s.into())
}
