//! Sessions tab: the latest 100 sessions as a list, timeline or heatmap,
//! and a detail pane with the span tree and captured prompts. The list
//! follows `/api/sessions/stream`; the pane of a running session follows
//! `/api/sessions/{id}/stream`.

use super::charts::{self, HeatMode, OnPick};
use super::format;
use super::widgets::{self, MONO};
use crate::kernel::api::analytics::{
    self as api, PromptTurn, SessionKind, SessionQuery, SessionStatus, SessionSummary, StreamEvent,
    TraceNode, TraceTree,
};
use crate::kernel::sse::{self, SseEvent};
use crate::kernel::{self, KernelError};
use crate::shell::{AnalyticsTab, Nav, Route};
use crate::ui::{self, hue};
use chrono::Utc;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Sizable as _, VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, Role, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Task, UniformListScrollHandle, Window, div, px,
    size, uniform_list,
};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

/// How many sessions the list loads.
pub const LIST_LIMIT: u32 = 100;

/// One rendering of the loaded list; switching does not refetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    List,
    Timeline,
    Heatmap,
}

impl Mode {
    pub const OPTIONS: [(Mode, &'static str); 3] = [
        (Mode::List, "list"),
        (Mode::Timeline, "timeline"),
        (Mode::Heatmap, "heatmap"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailTab {
    #[default]
    Trace,
    Prompts,
}

// ───────────────────────── Span tree ─────────────────────────

/// One line of the span tree, indented by `depth`.
#[derive(Debug, Clone, PartialEq)]
pub struct SpanRow {
    pub depth: usize,
    pub span_type: String,
    pub label: String,
    pub duration_ms: Option<u64>,
    pub cost_usd: Option<f64>,
    pub error: bool,
}

/// The span's operation, else its model, else the first 8 characters of
/// its id.
pub fn span_label(n: &TraceNode) -> String {
    [&n.operation, &n.model]
        .into_iter()
        .flatten()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| n.span_id.chars().take(8).collect())
}

/// Depth-first rows of a span tree, each child after its parent.
pub fn flatten(nodes: &[TraceNode]) -> Vec<SpanRow> {
    fn walk(nodes: &[TraceNode], depth: usize, out: &mut Vec<SpanRow>) {
        for n in nodes {
            out.push(SpanRow {
                depth,
                span_type: n.span_type.clone(),
                label: span_label(n),
                duration_ms: n.duration_ms,
                cost_usd: n.cost_usd,
                error: n.status == "error",
            });
            walk(&n.children, depth + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(nodes, 0, &mut out);
    out
}

// ───────────────────────── Prompt rows ─────────────────────────

const PROMPT_HEADER_H: f32 = 24.;
const PROMPT_LINE_H: f32 = 18.;
/// Characters per line at the pane's width in 12 px Menlo.
const PROMPT_COLS: usize = 64;
const COLLAPSED_LINES: usize = 6;
/// An expanded body taller than this scrolls inside its row.
const EXPANDED_LINES: usize = 30;
/// Header, body padding, card border and the gap under the row.
const PROMPT_CHROME: f32 = PROMPT_HEADER_H + 16. + 3. + 8.;

/// Body lines a prompt row shows.
pub fn prompt_lines(content: &str, expanded: bool) -> usize {
    let (text, _) = format::preview(content, expanded);
    let max = if expanded {
        EXPANDED_LINES
    } else {
        COLLAPSED_LINES
    };
    format::wrapped_lines(&text, PROMPT_COLS).clamp(1, max)
}

/// The fixed height of a prompt row in the virtual list.
pub fn prompt_height(content: &str, expanded: bool) -> f32 {
    PROMPT_CHROME + prompt_lines(content, expanded) as f32 * PROMPT_LINE_H
}

fn role_color(role: &str) -> gpui_kit::Hsla {
    match role {
        "user" => hue::sky(),
        "assistant" => hue::emerald(),
        "system" => hue::amber(),
        "tool" => hue::violet(),
        _ => hue::zinc(400),
    }
}

// ───────────────────────── State ─────────────────────────

/// The detail pane of the selected session.
pub struct Detail {
    pub(crate) id: String,
    pub(crate) tab: DetailTab,
    pub(crate) tree: Option<TraceTree>,
    pub(crate) rows: Vec<SpanRow>,
    pub(crate) tree_error: Option<String>,
    pub(crate) prompts: Option<Vec<PromptTurn>>,
    pub(crate) prompts_error: Option<String>,
    pub(crate) expanded: HashSet<String>,
    /// Open while the session runs.
    pub(crate) stream: Option<Task<()>>,
    span_scroll: UniformListScrollHandle,
    prompt_scroll: VirtualListScrollHandle,
    _tree: Task<()>,
    _prompts: Task<()>,
}

impl Detail {
    fn new(id: String) -> Self {
        Self {
            id,
            tab: DetailTab::Trace,
            tree: None,
            rows: Vec::new(),
            tree_error: None,
            prompts: None,
            prompts_error: None,
            expanded: HashSet::new(),
            stream: None,
            span_scroll: UniformListScrollHandle::new(),
            prompt_scroll: VirtualListScrollHandle::new(),
            _tree: Task::ready(()),
            _prompts: Task::ready(()),
        }
    }
}

pub struct SessionsTab {
    pub(crate) kind: SessionKind,
    pub(crate) sessions: Vec<SessionSummary>,
    pub(crate) loaded: bool,
    pub(crate) error: Option<String>,
    pub(crate) mode: Mode,
    pub(crate) heat_mode: HeatMode,
    pub(crate) selected: Option<String>,
    /// The selected session, fetched by id when the list does not hold it.
    pub(crate) fallback: Option<SessionSummary>,
    pub(crate) detail: Option<Detail>,
    nav: Nav,
    window: AnyWindowHandle,
    list_scroll: UniformListScrollHandle,
    _load: Task<()>,
    _lookup: Task<()>,
    _stream: Task<()>,
}

fn fail(window: AnyWindowHandle, e: &KernelError, cx: &mut App) -> String {
    widgets::toast_error(window, e, cx);
    e.message()
}

impl SessionsTab {
    pub fn new(
        kind: SessionKind,
        selected: Option<String>,
        nav: Nav,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stream = sse::subscribe(cx, api::STREAM_PATH, Self::on_stream);
        let mut tab = Self {
            kind,
            sessions: Vec::new(),
            loaded: false,
            error: None,
            mode: Mode::default(),
            heat_mode: HeatMode::default(),
            selected: None,
            fallback: None,
            detail: None,
            nav,
            window: window.window_handle(),
            list_scroll: UniformListScrollHandle::new(),
            _load: Task::ready(()),
            _lookup: Task::ready(()),
            _stream: stream,
        };
        tab.refresh(cx);
        if let Some(id) = selected {
            tab.open(Some(id), cx);
        }
        tab
    }

    pub fn set_kind(&mut self, kind: SessionKind, cx: &mut Context<Self>) {
        if self.kind != kind {
            self.kind = kind;
            self.refresh(cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = SessionQuery {
            limit: Some(LIST_LIMIT),
            status: None,
            kind: self.kind,
        };
        self._load = kernel::run(
            cx,
            move |k| api::list_sessions(k, &query),
            |this, result, cx| {
                match result {
                    Ok(list) => {
                        this.sessions = list;
                        this.loaded = true;
                        this.error = None;
                        this.find_selected(cx);
                    }
                    Err(e) => this.error = Some(fail(this.window, &e, cx)),
                }
                cx.notify();
            },
        );
    }

    /// The selected session's summary, from the list or the lookup.
    pub fn summary(&self) -> Option<&SessionSummary> {
        let id = self.selected.as_deref()?;
        self.sessions
            .iter()
            .find(|s| s.id == id)
            .or(self.fallback.as_ref().filter(|s| s.id == id))
    }

    /// Fetch the selected session by id when the loaded list lacks it.
    fn find_selected(&mut self, cx: &mut Context<Self>) {
        self.sync_detail_stream(cx);
        let Some(id) = self.selected.clone() else {
            return;
        };
        if !self.loaded || self.summary().is_some() {
            return;
        }
        let query = id.clone();
        self._lookup = kernel::run(
            cx,
            move |k| api::get_session(k, &query),
            move |this, result, cx| {
                if this.selected.as_deref() != Some(id.as_str()) {
                    return;
                }
                match result {
                    Ok(s) => this.fallback = Some(s),
                    Err(e) => {
                        fail(this.window, &e, cx);
                    }
                }
                this.sync_detail_stream(cx);
                cx.notify();
            },
        );
    }

    /// Select a session (or none) and record the route.
    pub fn select(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected == id {
            return;
        }
        let route = Route::Analytics {
            tab: AnalyticsTab::Sessions,
            session_id: id.clone(),
        };
        self.nav.set_route(&route.path(), window, cx);
        self.open(id, cx);
    }

    fn open(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.selected = id.clone();
        self.detail = id.map(Detail::new);
        if self.detail.is_some() {
            self.load_tree(cx);
            self.find_selected(cx);
        }
        cx.notify();
    }

    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        cx.notify();
    }

    pub fn set_heat_mode(&mut self, mode: HeatMode, cx: &mut Context<Self>) {
        self.heat_mode = mode;
        cx.notify();
    }

    pub fn set_detail_tab(&mut self, tab: DetailTab, cx: &mut Context<Self>) {
        let Some(d) = &mut self.detail else {
            return;
        };
        d.tab = tab;
        if tab == DetailTab::Prompts {
            self.load_prompts(cx);
        }
        cx.notify();
    }

    pub fn toggle_prompt(&mut self, prompt_id: &str, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.detail
            && !d.expanded.remove(prompt_id)
        {
            d.expanded.insert(prompt_id.to_string());
        }
        cx.notify();
    }

    fn load_tree(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.detail.as_ref().map(|d| d.id.clone()) else {
            return;
        };
        let query = id.clone();
        let task = kernel::run(
            cx,
            move |k| api::session_tree(k, &query),
            move |this, result, cx| {
                let window = this.window;
                let Some(d) = this.detail.as_mut().filter(|d| d.id == id) else {
                    return;
                };
                match result {
                    Ok(t) => {
                        d.rows = flatten(&t.spans);
                        d.tree = Some(t);
                        d.tree_error = None;
                    }
                    Err(e) => d.tree_error = Some(fail(window, &e, cx)),
                }
                cx.notify();
            },
        );
        if let Some(d) = &mut self.detail {
            d._tree = task;
        }
    }

    fn load_prompts(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.detail.as_ref().map(|d| d.id.clone()) else {
            return;
        };
        let query = id.clone();
        let task = kernel::run(
            cx,
            move |k| api::session_prompts(k, &query),
            move |this, result, cx| {
                let window = this.window;
                let Some(d) = this.detail.as_mut().filter(|d| d.id == id) else {
                    return;
                };
                match result {
                    Ok(p) => {
                        d.prompts = Some(p.prompts);
                        d.prompts_error = None;
                    }
                    Err(e) => d.prompts_error = Some(fail(window, &e, cx)),
                }
                cx.notify();
            },
        );
        if let Some(d) = &mut self.detail {
            d._prompts = task;
        }
    }

    /// Follow the selected session's stream while it runs.
    fn sync_detail_stream(&mut self, cx: &mut Context<Self>) {
        let live = self.summary().is_some_and(SessionSummary::is_live);
        let Some(id) = self.detail.as_ref().map(|d| d.id.clone()) else {
            return;
        };
        let open = self.detail.as_ref().is_some_and(|d| d.stream.is_some());
        if live && !open {
            let task = sse::subscribe(cx, api::session_stream_path(&id), Self::on_detail_stream);
            if let Some(d) = &mut self.detail {
                d.stream = Some(task);
            }
        } else if !live
            && open
            && let Some(d) = &mut self.detail
        {
            d.stream = None;
        }
    }

    pub(crate) fn on_stream(&mut self, ev: SseEvent, cx: &mut Context<Self>) {
        if ev.is_replay_gap() {
            self.refresh(cx);
            return;
        }
        if let Some(ev) = StreamEvent::from_sse(&ev) {
            self.apply(ev, cx);
        }
    }

    /// Fold a list stream event into the loaded rows. A started session
    /// shows as a placeholder until the next refetch; with a kind filter
    /// the tab refetches instead, because the event carries no provenance.
    pub fn apply(&mut self, ev: StreamEvent, cx: &mut Context<Self>) {
        match ev {
            StreamEvent::SessionStarted {
                session_id,
                agent_name,
                started_at,
            } => {
                if self.kind != SessionKind::All {
                    self.refresh(cx);
                    return;
                }
                if !self.sessions.iter().any(|s| s.id == session_id) {
                    self.sessions.insert(
                        0,
                        SessionSummary::placeholder(&session_id, &agent_name, &started_at),
                    );
                }
            }
            StreamEvent::SessionEnded {
                session_id,
                status,
                ended_at,
            } => {
                let ended = SessionStatus::ended(&status);
                for s in self
                    .sessions
                    .iter_mut()
                    .chain(self.fallback.as_mut())
                    .filter(|s| s.id == session_id)
                {
                    s.ended_at = Some(ended_at.clone());
                    s.status = ended.clone();
                }
            }
            _ => return,
        }
        self.sync_detail_stream(cx);
        cx.notify();
    }

    /// A span or a replay gap on the selected session's stream refetches the
    /// tree, and the prompts while their tab shows.
    pub fn on_detail_stream(&mut self, ev: SseEvent, cx: &mut Context<Self>) {
        let span = matches!(
            StreamEvent::from_sse(&ev),
            Some(StreamEvent::SessionSpan { .. })
        );
        if !(span || ev.is_replay_gap()) {
            return;
        }
        self.load_tree(cx);
        if self
            .detail
            .as_ref()
            .is_some_and(|d| d.tab == DetailTab::Prompts)
        {
            self.load_prompts(cx);
        }
    }

    // ───────────────────────── Rendering ─────────────────────────

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity().downgrade();
        let n = self.sessions.len();
        div()
            .flex()
            .items_center()
            .gap_3()
            .h(px(36.))
            .px_4()
            .flex_shrink_0()
            .border_b_1()
            .border_color(hue::zinc(800))
            .child(
                div()
                    .text_size(px(10.))
                    .font_family(MONO)
                    .text_color(hue::zinc(500))
                    .child("VIEW"),
            )
            .child(widgets::segmented(
                "sessions-mode",
                &Mode::OPTIONS,
                self.mode,
                move |m, _, cx| {
                    entity.update(cx, |this, cx| this.set_mode(m, cx)).ok();
                },
            ))
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(11.))
                    .font_family(MONO)
                    .text_color(hue::zinc(500))
                    .child(format::count(n, "session")),
            )
    }

    fn pick(&self, cx: &mut Context<Self>) -> OnPick {
        let entity = cx.entity().downgrade();
        Rc::new(move |index, window, cx| {
            entity
                .update(cx, |this, cx| {
                    let id = this.sessions.get(index).map(|s| s.id.clone());
                    if id.is_some() {
                        this.select(id, window, cx);
                    }
                })
                .ok();
        })
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.sessions.is_empty() {
            return ui::empty("No sessions yet. Spawn an agent and this table will populate.")
                .into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(widgets::header(&LIST_COLS))
            .child(
                uniform_list(
                    "sessions-list",
                    self.sessions.len(),
                    cx.processor(|this, range: Range<usize>, _window, cx| {
                        let now = Utc::now();
                        range
                            .filter_map(|ix| this.render_row(ix, now, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.list_scroll)
                .flex_1(),
            )
            .into_any_element()
    }

    fn render_row(
        &self,
        ix: usize,
        now: chrono::DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let s = self.sessions.get(ix)?;
        let selected = self.selected.as_deref() == Some(s.id.as_str());
        let id = s.id.clone();
        let cells: Vec<AnyElement> = vec![
            widgets::status_badge(&s.status, s.is_live()).into_any_element(),
            widgets::text(
                if s.agent_name.is_empty() {
                    "—".to_string()
                } else {
                    s.agent_name.clone()
                },
                hue::zinc(100),
            ),
            widgets::text(format::local_datetime(&s.started_at), hue::zinc(500)),
            widgets::text(
                format::duration(format::session_duration(s, now)),
                hue::zinc(500),
            ),
            widgets::text(
                format::thousands(s.total_input_tokens + s.total_output_tokens),
                hue::zinc(500),
            ),
            widgets::text(format::cost(s.total_cost_usd), hue::emerald()),
            widgets::text(s.id.clone(), hue::zinc(600)),
        ];
        Some(
            widgets::row(&LIST_COLS, cells)
                .id(SharedString::from(format!("session-{}", s.id)))
                .role(Role::Row)
                .aria_label(SharedString::from(format!("Session {}", s.id)))
                .aria_selected(selected)
                .cursor_pointer()
                .when(selected, |d| d.bg(hue::emerald().opacity(0.08)))
                .hover(|d| d.bg(hue::zinc(900)))
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.select(Some(id.clone()), window, cx)
                    }),
                )
                .test_support()
                .into_any_element(),
        )
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selected.as_deref();
        match self.mode {
            Mode::List => self.render_list(cx),
            Mode::Timeline => div()
                .id("sessions-timeline")
                .size_full()
                .overflow_y_scroll()
                .child(charts::render_timeline(
                    &self.sessions,
                    selected,
                    Utc::now().timestamp_millis(),
                    self.pick(cx),
                ))
                .into_any_element(),
            Mode::Heatmap => {
                let entity = cx.entity().downgrade();
                let picker = widgets::segmented(
                    "heat-mode",
                    &HeatMode::OPTIONS,
                    self.heat_mode,
                    move |m, _, cx| {
                        entity.update(cx, |this, cx| this.set_heat_mode(m, cx)).ok();
                    },
                );
                div()
                    .id("sessions-heatmap")
                    .size_full()
                    .overflow_scroll()
                    .child(charts::render_heatmap(
                        &self.sessions,
                        selected,
                        self.heat_mode,
                        picker,
                        self.pick(cx),
                    ))
                    .into_any_element()
            }
        }
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> Option<Div> {
        let d = self.detail.as_ref()?;
        let s = self.summary()?;
        let live = s.is_live();
        let field = |label: &'static str, value: AnyElement| {
            div()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(hue::zinc(600))
                        .child(label.to_uppercase()),
                )
                .child(
                    div()
                        .text_color(hue::zinc(200))
                        .overflow_hidden()
                        .child(value),
                )
        };
        let plain = |t: String| widgets::text(t, hue::zinc(200));
        let fields = [
            field(
                "Agent",
                plain(if s.agent_name.is_empty() {
                    "—".into()
                } else {
                    s.agent_name.clone()
                }),
            ),
            field(
                "Status",
                widgets::status_badge(&s.status, live).into_any_element(),
            ),
            field("Started", plain(format::local_datetime(&s.started_at))),
            field(
                "Ended",
                plain(
                    s.ended_at
                        .as_deref()
                        .map(format::local_datetime)
                        .unwrap_or("—".into()),
                ),
            ),
            field(
                "Tokens",
                plain(format!(
                    "{} in / {} out",
                    format::thousands(s.total_input_tokens),
                    format::thousands(s.total_output_tokens)
                )),
            ),
            field(
                "Cost",
                widgets::text(format::cost(s.total_cost_usd), hue::emerald()),
            ),
            field(
                "Provenance",
                widgets::provenance(s.created_by).into_any_element(),
            ),
        ];
        let mut grid = div()
            .flex()
            .flex_wrap()
            .gap_y_2()
            .text_xs()
            .font_family(MONO);
        for f in fields {
            grid = grid.child(div().w(relative_half()).pr_4().child(f));
        }

        let prompts_label = match &d.prompts {
            Some(p) if !p.is_empty() => format!("Prompts {}", p.len()),
            _ => "Prompts".to_string(),
        };
        let tabs = TabBar::new("session-detail-tabs")
            .underline()
            .small()
            .selected_index(match d.tab {
                DetailTab::Trace => 0,
                DetailTab::Prompts => 1,
            })
            .child(Tab::new().label("Trace"))
            .child(Tab::new().label(prompts_label))
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                let tab = if *ix == 0 {
                    DetailTab::Trace
                } else {
                    DetailTab::Prompts
                };
                this.set_detail_tab(tab, cx);
            }));

        let body = match d.tab {
            DetailTab::Trace => self.render_trace(d, cx),
            DetailTab::Prompts => self.render_prompts(d, cx),
        };

        Some(
            div()
                .w(px(540.))
                .flex_shrink_0()
                .h_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .bg(hue::zinc(950))
                .border_l_1()
                .border_color(hue::zinc(800))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(40.))
                        .px_4()
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(hue::zinc(800))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.))
                                .font_family(MONO)
                                .text_color(hue::zinc(400))
                                .child(d.id.clone()),
                        )
                        .child(
                            div()
                                .id("session-detail-close")
                                .role(Role::Button)
                                .aria_label("Close")
                                .px_1()
                                .text_lg()
                                .text_color(hue::zinc(500))
                                .cursor_pointer()
                                .hover(|s| s.text_color(hue::zinc(200)))
                                .child("×")
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.select(None, window, cx)
                                    }),
                                )
                                .test_support(),
                        ),
                )
                .child(
                    div()
                        .p_4()
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(hue::zinc(800))
                        .child(grid),
                )
                .child(div().flex_shrink_0().child(tabs))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .p_3()
                        .text_xs()
                        .font_family(MONO)
                        .child(body),
                ),
        )
    }

    fn render_trace(&self, d: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let muted = |t: &str| {
            div()
                .text_color(hue::zinc(600))
                .child(t.to_string())
                .into_any_element()
        };
        if let (None, Some(e)) = (&d.tree, &d.tree_error) {
            return ui::error_state(
                format!("Error: {e}"),
                cx.listener(|this, _, _, cx| this.load_tree(cx)),
            )
            .into_any_element();
        }
        if d.tree.is_none() {
            return muted("Loading…");
        }
        if d.rows.is_empty() {
            return muted("No spans yet.");
        }
        uniform_list(
            "span-tree",
            d.rows.len(),
            cx.processor(|this, range: Range<usize>, _window, _cx| {
                let Some(d) = &this.detail else {
                    return Vec::new();
                };
                range
                    .filter_map(|ix| d.rows.get(ix).map(span_row))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&d.span_scroll)
        .size_full()
        .into_any_element()
    }

    fn render_prompts(&self, d: &Detail, cx: &mut Context<Self>) -> AnyElement {
        if let (None, Some(e)) = (&d.prompts, &d.prompts_error) {
            return ui::error_state(
                format!("Error: {e}"),
                cx.listener(|this, _, _, cx| this.load_prompts(cx)),
            )
            .into_any_element();
        }
        let Some(prompts) = &d.prompts else {
            return div()
                .text_color(hue::zinc(600))
                .child("Loading…")
                .into_any_element();
        };
        if prompts.is_empty() {
            return div()
                .text_color(hue::zinc(600))
                .child("No prompt bodies captured for this session.")
                .child(
                    div()
                        .mt_2()
                        .text_size(px(11.))
                        .text_color(hue::zinc(700))
                        .child("External agents land here once they call through the LLM relay on :4319 with an x-session-id header."),
                )
                .into_any_element();
        }
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(
            prompts
                .iter()
                .map(|p| {
                    size(
                        px(0.),
                        px(prompt_height(&p.content, d.expanded.contains(&p.id))),
                    )
                })
                .collect(),
        );
        v_virtual_list(
            cx.entity(),
            "prompt-list",
            sizes,
            |this, range: Range<usize>, _window, cx| {
                range
                    .filter_map(|ix| this.render_prompt(ix, cx))
                    .collect::<Vec<_>>()
            },
        )
        .track_scroll(&d.prompt_scroll)
        .size_full()
        .into_any_element()
    }

    fn render_prompt(&self, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.detail.as_ref()?;
        let turn = d.prompts.as_ref()?.get(ix)?;
        let expanded = d.expanded.contains(&turn.id);
        let (text, toggles) = format::preview(&turn.content, expanded);
        let lines = prompt_lines(&turn.content, expanded);
        let scrolls = expanded && format::wrapped_lines(&text, PROMPT_COLS) > EXPANDED_LINES;
        let id = turn.id.clone();
        let role = role_color(&turn.role);
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(PROMPT_HEADER_H))
            .px_2()
            .border_b_1()
            .border_color(hue::zinc(800))
            .text_size(px(10.))
            .child(
                div()
                    .w(px(24.))
                    .flex()
                    .justify_end()
                    .text_color(hue::zinc(600))
                    .child(turn.turn_ordinal.to_string()),
            )
            .child(
                div()
                    .px_1p5()
                    .border_1()
                    .border_color(role.opacity(0.4))
                    .rounded_sm()
                    .text_color(role)
                    .child(turn.role.clone()),
            )
            .children(turn.tokens.map(|t| {
                div()
                    .text_color(hue::zinc(600))
                    .child(format!("{} tok", format::thousands(t.max(0) as u64)))
            }))
            .when(toggles, |h| {
                h.child(div().flex_1()).child(
                    div()
                        .id(SharedString::from(format!("prompt-toggle-{id}")))
                        .role(Role::Button)
                        .aria_label(if expanded {
                            "Collapse prompt"
                        } else {
                            "Expand prompt"
                        })
                        .text_size(px(11.))
                        .text_color(hue::zinc(500))
                        .cursor_pointer()
                        .hover(|s| s.text_color(hue::zinc(200)))
                        .child(if expanded { "collapse" } else { "expand" })
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_prompt(&id, cx)))
                        .test_support(),
                )
            });
        let body = div()
            .id(SharedString::from(format!("prompt-body-{}", turn.id)))
            .px_2()
            .py_2()
            .h(px(lines as f32 * PROMPT_LINE_H + 16.))
            .text_color(hue::zinc(200))
            .line_height(px(PROMPT_LINE_H))
            .map(|b| {
                if scrolls {
                    b.overflow_y_scroll()
                } else {
                    b.overflow_hidden()
                }
            })
            .child(text);
        Some(
            div()
                .h(px(prompt_height(&turn.content, expanded)))
                .pb_2()
                .child(
                    div()
                        .border_1()
                        .border_color(hue::zinc(800))
                        .rounded_sm()
                        .bg(hue::zinc(950).opacity(0.4))
                        .child(header)
                        .child(body),
                )
                .into_any_element(),
        )
    }
}

fn relative_half() -> gpui_kit::DefiniteLength {
    gpui_kit::relative(0.5)
}

const LIST_COLS: [widgets::Col; 7] = [
    widgets::col_w("Status", 104., false),
    widgets::col("Agent"),
    widgets::col_w("Started", 156., false),
    widgets::col_w("Dur", 80., true),
    widgets::col_w("Tokens", 96., true),
    widgets::col_w("Cost", 88., true),
    widgets::col_w("ID", 168., false),
];

fn span_row(r: &SpanRow) -> AnyElement {
    let color = if r.error { hue::rose() } else { hue::zinc(300) };
    div()
        .flex()
        .items_center()
        .gap_2()
        .h(px(22.))
        .pl(px(r.depth as f32 * 14.))
        .text_color(color)
        .child(
            div()
                .w(px(56.))
                .flex_shrink_0()
                .text_size(px(10.))
                .text_color(hue::zinc(600))
                .child(r.span_type.to_uppercase()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(r.label.clone()),
        )
        .children(r.duration_ms.map(|ms| {
            div()
                .flex_shrink_0()
                .text_size(px(11.))
                .text_color(hue::zinc(600))
                .child(format!("{ms}ms"))
        }))
        .children(r.cost_usd.filter(|c| *c > 0.0).map(|c| {
            div()
                .flex_shrink_0()
                .text_size(px(11.))
                .text_color(hue::emerald().opacity(0.7))
                .child(format::cost(c))
        }))
        .into_any_element()
}

impl Render for SessionsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().flex().flex_col().size_full().min_h_0();
        if !self.loaded {
            return match self.error.clone() {
                Some(e) => root.child(ui::error_state(
                    format!("Failed to load sessions: {e}"),
                    cx.listener(|this, _, _, cx| this.refresh(cx)),
                )),
                None => root.child(ui::kernel_starting()),
            };
        }
        root.child(self.toolbar(cx)).child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .font_weight(FontWeight::NORMAL)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(self.render_body(cx)),
                )
                .children(self.render_detail(cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(v: serde_json::Value) -> TraceNode {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn flattens_the_span_tree_depth_first() {
        let tree = vec![
            node(json!({
                "span_id": "aaaaaaaaaaaa", "type": "span", "operation": "agent.run", "status": "ok",
                "duration_ms": 900, "cost_usd": 0.0,
                "children": [
                    { "span_id": "b1", "type": "generation", "operation": null, "model": "m-1",
                      "status": "error", "cost_usd": 0.01, "duration_ms": 40,
                      "children": [ { "span_id": "c1", "type": "event", "operation": "", "model": "", "status": "ok" } ] },
                    { "span_id": "b2", "type": "span", "operation": "tool.read", "status": "ok" }
                ]
            })),
            node(json!({ "span_id": "dddddddddddd", "type": "event", "status": "ok" })),
        ];
        let rows = flatten(&tree);
        let shape: Vec<_> = rows.iter().map(|r| (r.depth, r.label.as_str())).collect();
        assert_eq!(
            shape,
            [
                (0, "agent.run"),
                (1, "m-1"),
                (2, "c1"),
                (1, "tool.read"),
                (0, "dddddddd")
            ]
        );
        assert!(rows[1].error);
        assert_eq!(rows[1].cost_usd, Some(0.01));
        assert_eq!(rows[0].duration_ms, Some(900));
        assert!(!rows[0].error);
    }

    #[test]
    fn prompt_rows_have_fixed_heights() {
        assert_eq!(prompt_lines("short", false), 1);
        // 300 characters and an ellipsis wrap to 5 lines of 64.
        let long = "word ".repeat(200);
        assert_eq!(prompt_lines(&long, false), 5);
        assert_eq!(prompt_lines(&long, true), 16);
        let tall = "line\n".repeat(200);
        assert_eq!(prompt_lines(&tall, false), COLLAPSED_LINES);
        assert_eq!(prompt_lines(&tall, true), EXPANDED_LINES);
        assert!(prompt_height(&long, true) > prompt_height(&long, false));
        assert_eq!(prompt_height("short", false), PROMPT_CHROME + PROMPT_LINE_H);
    }
}
