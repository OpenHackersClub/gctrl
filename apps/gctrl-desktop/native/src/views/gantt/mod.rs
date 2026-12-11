//! The Gantt view at `/projects/:key/gantt`: the SPA's `GanttBoard` and
//! `useGantt`. A time axis, one swimlane per status with issues, a bar per
//! scheduled issue, and a tray of unscheduled issues.
//!
//! Dragging a bar shifts both dates by whole days; dragging its left or
//! right edge moves one date; dropping it in another lane also moves the
//! issue. Dropping an unscheduled issue on the timeline schedules it for
//! [`geom::DEFAULT_SPAN_DAYS`] days from the day under the pointer. Each
//! change shows at once and calls `issues.schedule` (and `issues.move`); a
//! failure restores the previous dates or status and shows the kernel's
//! error. When the last pending change settles, the view reloads the
//! timeline and the issue list.

pub mod geom;

use crate::kernel::api::board::{
    self, GanttIssue, GanttRange, GanttView as Timeline, IssueStatus, SchedulePatch,
};
use crate::kernel::{self, KernelError};
use crate::shell::{BoardView, Nav, toast};
use crate::ui::{self, hue};
use crate::views::issues::page::{self, BoardPage, BoardState};
use crate::views::issues::style::{actor_prefix, status_color};
use geom::{
    DEFAULT_SPAN_DAYS, Rect, ZoomMode, add_days, bar_rect, column_date_at, day_ticks, days_between,
    snap_delta_days,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Div, DragMoveEvent, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, px, rgb,
};
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Selectable as _, Sizable as _, h_flex, v_flex};

const ROW_HEIGHT: f32 = 40.;
const SWIMLANE_HEADER_WIDTH: f32 = 160.;
const AXIS_HEIGHT: f32 = 36.;

/// `STATUS_ACCENT`: the board's status colours, with cancelled in grey.
fn lane_color(status: IssueStatus) -> Hsla {
    match status {
        IssueStatus::Cancelled => hue::zinc(500),
        s => status_color(s),
    }
}

/// The timeline's date span: the kernel's range widened to include today,
/// with a zoom-dependent margin (a third of it before, all of it after).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub min: String,
    pub max: String,
}

pub fn padded_range(range: &GanttRange, today: &str, zoom: ZoomMode) -> Span {
    let server_min = range.min.as_deref().unwrap_or(today);
    let server_max = range.max.as_deref().unwrap_or(today);
    let min = server_min.min(today);
    let max = server_max.max(today);
    let pad: i64 = match zoom {
        ZoomMode::Day => 7,
        ZoomMode::Week => 21,
        ZoomMode::Month => 60,
        ZoomMode::Quarter => 180,
    };
    Span {
        min: add_days(min, -(pad / 3)).unwrap_or_else(|| min.to_string()),
        max: add_days(max, pad).unwrap_or_else(|| max.to_string()),
    }
}

/// `MM/DD`.
fn format_tick(date: &str) -> String {
    format!("{}/{}", &date[5..7], &date[8..10])
}

/// Both dates moved by `days`; an absent date stays absent.
fn shift_both(issue: &GanttIssue, days: i64) -> Option<SchedulePatch> {
    if issue.start_date.is_none() && issue.due_date.is_none() {
        return None;
    }
    let shift = |d: &Option<String>| d.as_deref().and_then(|d| add_days(d, days));
    Some(SchedulePatch::both(
        shift(&issue.start_date),
        shift(&issue.due_date),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragKind {
    Move,
    ResizeStart,
    ResizeEnd,
    Unscheduled,
}

/// What a dragged bar, bar edge or tray item carries.
#[derive(Debug, Clone)]
pub struct GanttDrag {
    pub kind: DragKind,
    pub issue: GanttIssue,
    /// The bar's width, for the preview.
    pub width: f32,
}

/// The preview under the pointer: a bar, or a thin line for an edge.
struct DragPreview(GanttDrag);

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let d = &self.0;
        match d.kind {
            DragKind::ResizeStart | DragKind::ResizeEnd => {
                div().w(px(2.)).h(px(ROW_HEIGHT - 4.)).bg(hue::emerald())
            }
            _ => h_flex()
                .h(px(32.))
                .w(px(d.width))
                .gap_2()
                .px_2()
                .text_size(px(11.))
                .text_color(rgb(0xa7f3d0))
                .bg(hue::emerald().opacity(0.2))
                .border_1()
                .border_color(hue::emerald().opacity(0.5))
                .shadow_lg()
                .child(div().opacity(0.6).child(d.issue.id.clone()))
                .child(div().truncate().child(d.issue.title.clone())),
        }
    }
}

pub struct GanttView {
    pub board: BoardState,
    pub zoom: ZoomMode,
    /// The last good timeline; `None` until the first load succeeds.
    pub data: Option<Timeline>,
    pub error: Option<KernelError>,
    /// Today as `YYYY-MM-DD` (UTC), for the padding and the today line.
    pub today: String,
    /// Changes sent and not yet answered.
    pending: usize,
    /// A change succeeded since the last reload.
    stale: bool,
    /// The pointer's window `x` when a bar or edge was pressed.
    press_x: Option<f32>,
    /// The window `x` of the timeline's first column, from the last drag move.
    grid_x: Option<f32>,
    load_task: Option<Task<()>>,
}

impl GanttView {
    pub fn new(
        project: Option<String>,
        nav: Nav,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            board: BoardState::new(project, BoardView::Gantt, nav),
            zoom: ZoomMode::Week,
            data: None,
            error: None,
            today: geom::format_date(chrono::Utc::now().date_naive()),
            pending: 0,
            stale: false,
            press_x: None,
            grid_x: None,
            load_task: None,
        };
        page::load_projects(&mut this, window, cx);
        this
    }

    /// `GET /projects/{id}/gantt` for the selected project.
    pub fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project_id) = self.board.project.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        let wanted = project_id.clone();
        self.load_task = Some(kernel::run_in(
            window,
            cx,
            move |k| board::gantt(k, &project_id),
            move |this: &mut Self, result, window, cx| {
                if this.board.project.as_ref().map(|p| &p.id) != Some(&wanted) {
                    return;
                }
                match result {
                    Ok(data) => {
                        this.data = Some(data);
                        this.error = None;
                    }
                    Err(e) if this.data.is_none() => this.error = Some(e),
                    Err(e) => toast::kernel_error(window, cx, &e),
                }
                cx.notify();
            },
        ));
    }

    pub fn span(&self) -> Option<Span> {
        Some(padded_range(
            &self.data.as_ref()?.range,
            &self.today,
            self.zoom,
        ))
    }

    pub fn set_zoom(&mut self, zoom: ZoomMode, cx: &mut Context<Self>) {
        self.zoom = zoom;
        cx.notify();
    }

    pub fn row(&self, id: &str) -> Option<&GanttIssue> {
        self.data.as_ref()?.issues.iter().find(|i| i.id == id)
    }

    fn row_mut(&mut self, id: &str) -> Option<&mut GanttIssue> {
        self.data.as_mut()?.issues.iter_mut().find(|i| i.id == id)
    }

    /// Reload once every pending change has answered and one succeeded.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending == 0 && std::mem::take(&mut self.stale) {
            self.load(window, cx);
            page::load_issues(self, window, cx);
        }
        cx.notify();
    }

    /// Apply `patch` now and send `issues.schedule`; restore the old dates
    /// if it fails.
    pub fn update_schedule(
        &mut self,
        id: &str,
        patch: SchedulePatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.row_mut(id) else {
            return;
        };
        let prev = (row.start_date.clone(), row.due_date.clone());
        if let Some(start) = &patch.start_date {
            row.start_date = start.clone();
        }
        if let Some(due) = &patch.due_date {
            row.due_date = due.clone();
        }
        self.pending += 1;
        cx.notify();
        let issue_id = id.to_string();
        kernel::run_in(
            window,
            cx,
            {
                let issue_id = issue_id.clone();
                move |k| board::schedule(k, &issue_id, &patch)
            },
            move |this: &mut Self, result, window, cx| {
                this.pending -= 1;
                match result {
                    Ok(_) => this.stale = true,
                    Err(e) => {
                        if let Some(row) = this.row_mut(&issue_id) {
                            (row.start_date, row.due_date) = prev;
                        }
                        toast::kernel_error(window, cx, &e);
                    }
                }
                this.settle(window, cx);
            },
        )
        .detach();
    }

    /// Move `id` to `to` now and send `issues.move`; restore the old status
    /// if it fails. Gantt moves do not auto-dispatch, as in the SPA.
    pub fn move_status(
        &mut self,
        id: &str,
        to: IssueStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.row_mut(id) else {
            return;
        };
        let from = row.status;
        row.status = to;
        self.pending += 1;
        cx.notify();
        let issue_id = id.to_string();
        kernel::run_in(
            window,
            cx,
            {
                let issue_id = issue_id.clone();
                move |k| board::move_issue(k, &issue_id, to)
            },
            move |this: &mut Self, result, window, cx| {
                this.pending -= 1;
                match result {
                    Ok(_) => this.stale = true,
                    Err(e) => {
                        if let Some(row) = this.row_mut(&issue_id) {
                            row.status = from;
                        }
                        toast::kernel_error(window, cx, &e);
                    }
                }
                this.settle(window, cx);
            },
        )
        .detach();
    }

    /// A bar or edge dropped `delta_px` from where it was pressed, over
    /// `lane` (or outside every lane).
    pub fn drop_bar(
        &mut self,
        kind: DragKind,
        issue: &GanttIssue,
        delta_px: f32,
        lane: Option<IssueStatus>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cfg = self.zoom.config();
        let days = snap_delta_days(delta_px, cfg.col_width, cfg.snap_days);
        match kind {
            DragKind::Move => {
                if days != 0
                    && let Some(patch) = shift_both(issue, days)
                {
                    self.update_schedule(&issue.id, patch, window, cx);
                }
                if let Some(to) = lane.filter(|l| *l != issue.status) {
                    self.move_status(&issue.id, to, window, cx);
                }
            }
            DragKind::ResizeStart => {
                if days != 0
                    && let Some(start) = issue.start_date.as_deref().and_then(|s| add_days(s, days))
                {
                    self.update_schedule(&issue.id, SchedulePatch::start(start), window, cx);
                }
            }
            DragKind::ResizeEnd => {
                if days != 0
                    && let Some(due) = issue.due_date.as_deref().and_then(|d| add_days(d, days))
                {
                    self.update_schedule(&issue.id, SchedulePatch::due(due), window, cx);
                }
            }
            DragKind::Unscheduled => {}
        }
    }

    /// An unscheduled issue dropped `x` pixels from the timeline's first
    /// column: schedule it from that day, and move it when dropped in
    /// another status's lane.
    pub fn drop_unscheduled(
        &mut self,
        issue: &GanttIssue,
        x: f32,
        lane: Option<IssueStatus>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(span) = self.span() else {
            return;
        };
        let col = self.zoom.config().col_width;
        let start = column_date_at(x, 0., col, &span.min, &span.max);
        let due = add_days(&start, DEFAULT_SPAN_DAYS - 1);
        self.update_schedule(&issue.id, SchedulePatch::both(Some(start), due), window, cx);
        if let Some(to) = lane.filter(|l| *l != issue.status) {
            self.move_status(&issue.id, to, window, cx);
        }
    }

    fn on_drop(
        &mut self,
        d: &GanttDrag,
        lane: Option<IssueStatus>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pointer = f32::from(window.mouse_position().x);
        match d.kind {
            DragKind::Unscheduled => {
                if let Some(origin) = self.grid_x {
                    self.drop_unscheduled(&d.issue, pointer - origin, lane, window, cx);
                }
            }
            kind => {
                let delta = self.press_x.take().map_or(0., |p| pointer - p);
                self.drop_bar(kind, &d.issue, delta, lane, window, cx);
            }
        }
    }

    fn open_issue(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(issue) = self.board.issue(id).cloned() {
            page::open_detail(self, issue, window, cx);
        }
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .gap_3()
            .px_4()
            .py_2()
            .flex_shrink_0()
            .border_b_1()
            .border_color(hue::zinc(800).opacity(0.6))
            .child(ui::section_label("Zoom"))
            .child(
                h_flex()
                    .gap_px()
                    .p_px()
                    .bg(hue::zinc(800).opacity(0.6))
                    .children(ZoomMode::ALL.map(|z| {
                        Button::new(z.label())
                            .label(z.label())
                            .xsmall()
                            .ghost()
                            .selected(self.zoom == z)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_zoom(z, cx)))
                    })),
            )
            .child(
                div()
                    .ml_auto()
                    .text_size(px(11.))
                    .text_color(hue::zinc(600))
                    .child("Group by: status"),
            )
    }

    fn press(
        cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(|this, ev: &MouseDownEvent, _, _| this.press_x = Some(f32::from(ev.position.x)))
    }

    fn bar(&self, issue: &GanttIssue, rect: Rect, cx: &mut Context<Self>) -> AnyElement {
        let cancelled = issue.status == IssueStatus::Cancelled;
        let accent = lane_color(issue.status);
        let drag = |kind| GanttDrag {
            kind,
            issue: issue.clone(),
            width: rect.width,
        };
        let id = issue.id.clone();
        let body = h_flex()
            .id(page::id("bar", &issue.id))
            .size_full()
            .gap_2()
            .pl_3()
            .pr_3()
            .text_size(px(11.))
            .bg(if cancelled {
                hue::zinc(900).opacity(0.4)
            } else {
                hue::zinc(900).opacity(0.8)
            })
            .border_1()
            .border_color(hue::zinc(800))
            .text_color(if cancelled {
                hue::zinc(600)
            } else {
                hue::zinc(200)
            })
            .when(cancelled, |el| el.line_through().cursor_not_allowed())
            .when(!cancelled, |el| {
                el.cursor_grab()
                    .hover(|s| s.border_color(hue::zinc(700)))
                    .on_mouse_down(MouseButton::Left, Self::press(cx))
                    .on_drag(drag(DragKind::Move), |d, _, _, cx| {
                        cx.new(|_| DragPreview(d.clone()))
                    })
            })
            .on_click(cx.listener(move |this, _, window, cx| this.open_issue(&id, window, cx)))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.))
                    .bg(accent),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(hue::zinc(500))
                    .child(issue.id.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(issue.title.clone()),
            )
            .when_some(issue.assignee_name.clone(), |el, name| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.))
                        .text_color(hue::zinc(500))
                        .child(format!(
                            "{}{name}",
                            actor_prefix(issue.assignee_type.as_deref())
                        )),
                )
            })
            .test_support();
        let handle = |kind: DragKind, cx: &mut Context<Self>| {
            let start = kind == DragKind::ResizeStart;
            div()
                .id(page::id(
                    if start { "edge-start" } else { "edge-end" },
                    &issue.id,
                ))
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(12.))
                .map(|el| {
                    if start {
                        el.left(px(-4.))
                    } else {
                        el.right(px(-4.))
                    }
                })
                .occlude()
                .cursor_ew_resize()
                .on_mouse_down(MouseButton::Left, Self::press(cx))
                .on_drag(drag(kind), |d, _, _, cx| cx.new(|_| DragPreview(d.clone())))
                .test_support()
        };
        let start_handle =
            (!cancelled && issue.start_date.is_some()).then(|| handle(DragKind::ResizeStart, cx));
        let end_handle =
            (!cancelled && issue.due_date.is_some()).then(|| handle(DragKind::ResizeEnd, cx));
        div()
            .absolute()
            .top(px(4.))
            .left(px(rect.left))
            .w(px(rect.width))
            .h(px(32.))
            .child(body)
            .children(start_handle)
            .children(end_handle)
            .into_any_element()
    }

    fn grid(&self, data: &Timeline, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.zoom.config();
        let col = cfg.col_width;
        let span = padded_range(&data.range, &self.today, self.zoom);
        let ticks = day_ticks(&span.min, &span.max);
        let total = ticks.len() as f32 * col;
        let label_every = match self.zoom {
            ZoomMode::Day | ZoomMode::Week => 1,
            ZoomMode::Month => 7,
            ZoomMode::Quarter => 14,
        };
        let lanes: Vec<(IssueStatus, Vec<&GanttIssue>)> = IssueStatus::ALL
            .into_iter()
            .map(|status| {
                let rows = data
                    .issues
                    .iter()
                    .filter(|i| {
                        i.status == status && (i.start_date.is_some() || i.due_date.is_some())
                    })
                    .collect::<Vec<_>>();
                (status, rows)
            })
            .filter(|(_, rows)| !rows.is_empty())
            .collect();
        let lane_height = |n: usize| px(n as f32 * ROW_HEIGHT + 1.);

        let headers = v_flex()
            .w(px(SWIMLANE_HEADER_WIDTH))
            .flex_shrink_0()
            .border_r_1()
            .border_color(hue::zinc(800).opacity(0.8))
            .child(
                div()
                    .h(px(AXIS_HEIGHT))
                    .border_b_1()
                    .border_color(hue::zinc(800).opacity(0.8)),
            )
            .children(lanes.iter().map(|(status, rows)| {
                let accent = lane_color(*status);
                h_flex()
                    .items_start()
                    .h(lane_height(rows.len()))
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(hue::zinc(800).opacity(0.4))
                    .border_l_2()
                    .child(div().mt(px(5.)).size(px(6.)).rounded_full().bg(accent))
                    .child(
                        div()
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hue::zinc(400))
                            .child(status.label().to_uppercase()),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(10.))
                            .text_color(hue::zinc(600))
                            .child(rows.len().to_string()),
                    )
            }))
            .when(lanes.is_empty(), |el| {
                el.child(div().h(px(ROW_HEIGHT * 2.)))
            });

        let axis = h_flex()
            .h(px(AXIS_HEIGHT))
            .border_b_1()
            .border_color(hue::zinc(800).opacity(0.8))
            .children(ticks.iter().enumerate().map(|(ix, t)| {
                div()
                    .w(px(col))
                    .h_full()
                    .flex_shrink_0()
                    .relative()
                    .border_r_1()
                    .border_color(hue::zinc(800).opacity(0.4))
                    .text_size(px(9.))
                    .text_color(hue::zinc(500))
                    .when(ix % label_every == 0, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_1()
                                .top_1()
                                .whitespace_nowrap()
                                .child(format_tick(t)),
                        )
                    })
            }));

        let tracks: Vec<AnyElement> = lanes
            .iter()
            .map(|(status, rows)| {
                let lane = *status;
                v_flex()
                    .id(page::id("lane", lane.as_str()))
                    .w_full()
                    .h(lane_height(rows.len()))
                    .border_b_1()
                    .border_color(hue::zinc(800).opacity(0.4))
                    .drag_over::<GanttDrag>(|style, _, _, _| style.bg(hue::emerald().opacity(0.05)))
                    .on_drop(cx.listener(move |this, d: &GanttDrag, window, cx| {
                        this.on_drop(d, Some(lane), window, cx)
                    }))
                    .children(
                        rows.iter()
                            .map(|issue| {
                                let rect = bar_rect(
                                    issue.start_date.as_deref(),
                                    issue.due_date.as_deref(),
                                    &span.min,
                                    col,
                                    DEFAULT_SPAN_DAYS,
                                );
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(ROW_HEIGHT))
                                    .border_b_1()
                                    .border_color(hue::zinc(900).opacity(0.6))
                                    .children(rect.map(|r| self.bar(issue, r, cx)))
                            })
                            .collect::<Vec<_>>(),
                    )
                    .test_support()
                    .into_any_element()
            })
            .collect();

        let today_left = (self.today >= span.min && self.today <= span.max)
            .then(|| days_between(&span.min, &self.today))
            .flatten()
            .map(|d| d as f32 * col);

        let timeline = div()
            .id("gantt-time")
            .relative()
            .w(px(total))
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<GanttDrag>, _, _| {
                this.grid_x = Some(f32::from(ev.bounds.origin.x));
            }))
            .on_drop(
                cx.listener(|this, d: &GanttDrag, window, cx| this.on_drop(d, None, window, cx)),
            )
            .child(axis)
            .children(tracks)
            .when(lanes.is_empty(), |el| {
                el.child(
                    div()
                        .h(px(ROW_HEIGHT * 2.))
                        .flex()
                        .items_center()
                        .px_4()
                        .text_xs()
                        .text_color(hue::zinc(600))
                        .child("Drop an unscheduled issue on the timeline to schedule it"),
                )
            })
            .when_some(today_left, |el, left| {
                el.child(
                    div()
                        .absolute()
                        .top(px(AXIS_HEIGHT))
                        .bottom_0()
                        .left(px(left))
                        .w(px(1.))
                        .bg(rgb(0xf43f5e))
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(-14.))
                                .px_1()
                                .text_size(px(9.))
                                .bg(rgb(0xf43f5e))
                                .text_color(hue::zinc(950))
                                .child("today"),
                        ),
                )
            })
            .test_support();

        div()
            .id("gantt-grid")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                h_flex().items_start().child(headers).child(
                    div()
                        .id("gantt-timeline")
                        .flex_1()
                        .min_w_0()
                        .overflow_x_scroll()
                        .child(timeline),
                ),
            )
            .into_any_element()
    }

    fn tray(&self, data: &Timeline, cx: &mut Context<Self>) -> Option<Div> {
        let unscheduled: Vec<&GanttIssue> = data
            .issues
            .iter()
            .filter(|i| i.start_date.is_none() && i.due_date.is_none())
            .collect();
        if unscheduled.is_empty() {
            return None;
        }
        Some(
            v_flex()
                .flex_shrink_0()
                .max_h(px(180.))
                .gap_2()
                .p_3()
                .border_t_1()
                .border_color(hue::zinc(800).opacity(0.8))
                .bg(hue::zinc(950))
                .child(
                    h_flex()
                        .gap_2()
                        .child(ui::section_label("Unscheduled"))
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(hue::zinc(600))
                                .child(unscheduled.len().to_string()),
                        ),
                )
                .child(
                    h_flex()
                        .id("gantt-unscheduled")
                        .flex_wrap()
                        .gap_1p5()
                        .overflow_y_scroll()
                        .children(unscheduled.into_iter().map(|issue| {
                            let id = issue.id.clone();
                            let drag = GanttDrag {
                                kind: DragKind::Unscheduled,
                                issue: issue.clone(),
                                width: DEFAULT_SPAN_DAYS as f32 * self.zoom.config().col_width,
                            };
                            h_flex()
                                .id(page::id("unscheduled", &issue.id))
                                .max_w(px(240.))
                                .gap_1p5()
                                .px_2()
                                .py_1()
                                .text_size(px(11.))
                                .text_color(hue::zinc(300))
                                .bg(hue::zinc(900).opacity(0.6))
                                .border_1()
                                .border_color(hue::zinc(800))
                                .cursor_grab()
                                .hover(|s| s.border_color(hue::zinc(700)))
                                .on_drag(drag, |d, _, _, cx| cx.new(|_| DragPreview(d.clone())))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_issue(&id, window, cx)
                                }))
                                .child(div().text_color(hue::zinc(500)).child(issue.id.clone()))
                                .child(div().truncate().child(issue.title.clone()))
                                .test_support()
                        })),
                ),
        )
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(gate) = page::gate(self, "Select a project to view its timeline", cx) {
            return gate;
        }
        let content = match (&self.data, &self.error) {
            (Some(data), _) => v_flex()
                .flex_1()
                .min_h_0()
                .child(self.grid(data, cx))
                .children(self.tray(data, cx))
                .into_any_element(),
            (None, Some(e)) => page::load_error(e, cx, |this: &mut Self, window, cx| {
                this.error = None;
                this.load(window, cx);
                cx.notify();
            }),
            (None, None) => ui::loading("Loading…").into_any_element(),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(self.toolbar(cx))
            .child(content)
            .into_any_element()
    }
}

impl BoardPage for GanttView {
    fn board(&self) -> &BoardState {
        &self.board
    }

    fn board_mut(&mut self) -> &mut BoardState {
        &mut self.board
    }

    fn project_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.data = None;
        self.error = None;
        self.load(window, cx);
    }

    fn issue_created(
        &mut self,
        _issue: &board::Issue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load(window, cx);
    }
}

impl Render for GanttView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .child(page::header(self, cx))
            .child(self.body(cx))
    }
}

#[cfg(test)]
mod tests;
