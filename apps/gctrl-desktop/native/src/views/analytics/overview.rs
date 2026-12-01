//! Overview tab: live, session, span and cost KPIs, and cost by model and
//! by agent. Counts follow the session stream between refetches.

use super::format;
use super::widgets::{self, MONO, col, col_w, panel, text};
use crate::kernel::api::analytics::{
    self as api, AnalyticsOverview, CostAnalytics, SessionKind, SessionQuery, StreamEvent,
    SyncStatus,
};
use crate::kernel::sse::{self, SseEvent};
use crate::kernel::{self, KernelError};
use crate::ui::{self, hue};
use gpui_kit::component::button::Button;
use gpui_kit::{
    AnyWindowHandle, App, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};

/// Everything the tab shows, loaded together as the SPA's `Promise.all`.
#[derive(Debug, Clone, PartialEq)]
pub struct OverviewData {
    pub overview: AnalyticsOverview,
    pub cost: CostAnalytics,
    pub live: usize,
}

pub struct OverviewTab {
    pub(crate) kind: SessionKind,
    pub(crate) data: Option<OverviewData>,
    pub(crate) error: Option<String>,
    /// The cloud Worker's sync state; `None` on a local kernel.
    pub(crate) sync: Option<SyncStatus>,
    window: AnyWindowHandle,
    _load: Task<()>,
    _sync: Task<()>,
    _stream: Task<()>,
}

impl OverviewTab {
    pub fn new(kind: SessionKind, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stream = sse::subscribe(cx, api::STREAM_PATH, Self::on_stream);
        let mut tab = Self {
            kind,
            data: None,
            error: None,
            sync: None,
            window: window.window_handle(),
            _load: Task::ready(()),
            _sync: Task::ready(()),
            _stream: stream,
        };
        tab.refresh(cx);
        tab
    }

    pub fn set_kind(&mut self, kind: SessionKind, cx: &mut Context<Self>) {
        if self.kind != kind {
            self.kind = kind;
            self.refresh(cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let kind = self.kind;
        self._load = kernel::run(
            cx,
            move |k| {
                let overview = api::overview(k, kind)?;
                let cost = api::cost(k, kind)?;
                let live = api::list_sessions(
                    k,
                    &SessionQuery {
                        limit: Some(200),
                        status: Some("active".into()),
                        kind,
                    },
                )?;
                // Only the cloud Worker serves sync state; its absence is not
                // an error.
                let sync = api::sync_status(k).ok();
                Ok((
                    OverviewData {
                        overview,
                        cost,
                        live: live.len(),
                    },
                    sync,
                ))
            },
            |this, result, cx| {
                match result {
                    Ok((data, sync)) => {
                        this.data = Some(data);
                        this.sync = sync;
                        this.error = None;
                    }
                    Err(e) => this.failed(&e, cx),
                }
                cx.notify();
            },
        );
    }

    fn failed(&mut self, e: &KernelError, cx: &mut App) {
        self.error = Some(e.message());
        widgets::toast_error(self.window, e, cx);
    }

    pub(crate) fn on_stream(&mut self, ev: SseEvent, cx: &mut Context<Self>) {
        if ev.is_replay_gap() {
            self.refresh(cx);
            return;
        }
        self.apply(StreamEvent::from_sse(&ev), cx);
    }

    /// Adjust the live count for a stream event. With a kind filter the
    /// event does not say which population the session belongs to, so the
    /// tab refetches instead.
    pub fn apply(&mut self, ev: Option<StreamEvent>, cx: &mut Context<Self>) {
        match ev {
            Some(StreamEvent::SessionStarted { .. }) => {
                if self.kind == SessionKind::All {
                    if let Some(d) = &mut self.data {
                        d.live += 1;
                    }
                    cx.notify();
                } else {
                    self.refresh(cx);
                }
            }
            Some(StreamEvent::SessionEnded { .. }) => {
                if self.kind == SessionKind::All
                    && let Some(d) = &mut self.data
                {
                    d.live = d.live.saturating_sub(1);
                }
                self.refresh(cx);
            }
            _ => {}
        }
    }

    fn sync_now(&mut self, cx: &mut Context<Self>) {
        self._sync = kernel::run(cx, api::sync, |this, result, cx| {
            match result {
                Ok(s) => {
                    this.sync = Some(s);
                    this.refresh(cx);
                }
                Err(e) => this.failed(&e, cx),
            }
            cx.notify();
        });
    }

    fn render_error(&self, error: &str, cx: &mut Context<Self>) -> Div {
        let hint = match &self.sync {
            None => "Is the kernel running on :4318?",
            Some(s) if !s.kernel_url_configured => {
                "Worker is running but KERNEL_URL is not configured — set it via `wrangler secret put KERNEL_URL`."
            }
            Some(_) => "Last sync state is below — check resources marked `error`.",
        };
        ui::error_state(
            format!("Failed to load overview: {error}"),
            cx.listener(|this, _, _, cx| this.refresh(cx)),
        )
        .child(div().text_sm().text_color(hue::zinc(500)).child(hint))
        .children(self.sync.as_ref().map(sync_panel))
    }

    fn render_never_synced(&self, sync: &SyncStatus, cx: &mut Context<Self>) -> Div {
        let body = div()
            .p_8()
            .flex()
            .flex_col()
            .gap_3()
            .text_sm()
            .font_family(MONO)
            .text_color(hue::zinc(400))
            .child(
                div()
                    .text_color(hue::zinc(200))
                    .child("No analytics data yet."),
            );
        if sync.kernel_url_configured {
            body.child("The kernel sync hasn't run yet — it ticks every 2 minutes.")
                .child(
                    div().child(
                        Button::new("sync-now")
                            .label("Sync now")
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| this.sync_now(cx))),
                    ),
                )
        } else {
            body.child(
                "KERNEL_URL is not configured on this Worker — analytics will stay empty until it's set.",
            )
        }
    }
}

/// Sync state per resource, under the load error.
fn sync_panel(status: &SyncStatus) -> Div {
    if status.resources.is_empty() {
        return div()
            .mt_4()
            .text_xs()
            .text_color(hue::zinc(500))
            .child("No sync attempts recorded yet.");
    }
    div()
        .mt_4()
        .text_xs()
        .child(
            div()
                .mb_1()
                .text_color(hue::zinc(400))
                .child("Sync state by resource:"),
        )
        .children(status.resources.iter().map(|r| {
            let (mark, color) = if r.ok() {
                ("✓", hue::emerald())
            } else {
                ("✗", hue::rose())
            };
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .font_family(MONO)
                        .text_color(color)
                        .child(format!("{mark} {}", r.resource)),
                )
                .child(
                    div()
                        .text_color(hue::zinc(500))
                        .child(r.last_synced_at.clone()),
                )
                .children(
                    r.last_error
                        .clone()
                        .map(|e| div().text_color(hue::rose()).child(e)),
                )
        }))
}

/// Name, cost and count, or "No data yet.".
fn cost_table(
    title: &'static str,
    count_label: &'static str,
    rows: Vec<(String, f64, u64)>,
) -> Div {
    let cols = [
        col("Name"),
        col_w("Cost", 96., true),
        col_w(count_label, 80., true),
    ];
    let card = panel(title, None);
    if rows.is_empty() {
        return card.child(widgets::empty_row("No data yet."));
    }
    card.child(widgets::table(
        &cols,
        rows.into_iter()
            .map(|(name, cost, n)| {
                vec![
                    text(name, hue::zinc(100)),
                    text(format::cost(cost), hue::emerald()),
                    text(n.to_string(), hue::zinc(500)),
                ]
            })
            .collect(),
    ))
}

impl Render for OverviewTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .id("analytics-overview")
            .size_full()
            .overflow_y_scroll();
        let Some(data) = self.data.clone() else {
            return match self.error.clone() {
                Some(e) => root.child(self.render_error(&e, cx)),
                None => root.child(ui::kernel_starting()),
            };
        };
        if let Some(sync) = self.sync.clone()
            && data.overview.total_sessions == 0
            && sync.resources.is_empty()
        {
            return root.child(self.render_never_synced(&sync, cx));
        }

        let suffix = match self.kind {
            SessionKind::All => String::new(),
            k => format!(" ({})", k.label()),
        };
        let live_label = match self.kind {
            SessionKind::All => "Live sessions".to_string(),
            k => format!("Live ({})", k.label()),
        };
        let o = &data.overview;
        root.child(
            div()
                .p_6()
                .flex()
                .flex_col()
                .gap_6()
                .child(
                    div()
                        .flex()
                        .gap_4()
                        .child(widgets::kpi(live_label, data.live.to_string(), true))
                        .child(widgets::kpi(
                            format!("Total sessions{suffix}"),
                            o.total_sessions.to_string(),
                            false,
                        ))
                        .child(widgets::kpi(
                            format!("Spans{suffix}"),
                            format::thousands(o.total_spans),
                            false,
                        ))
                        .child(widgets::kpi(
                            format!("Total cost{suffix}"),
                            format::cost(o.total_cost_usd),
                            false,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap_4()
                        .child(
                            div().flex_1().min_w_0().child(cost_table(
                                "Cost by model",
                                "calls",
                                data.cost
                                    .by_model
                                    .iter()
                                    .map(|m| (m.model.clone(), m.cost, m.calls))
                                    .collect(),
                            )),
                        )
                        .child(
                            div().flex_1().min_w_0().child(cost_table(
                                "Cost by agent",
                                "sessions",
                                data.cost
                                    .by_agent
                                    .iter()
                                    .map(|a| (a.agent.clone(), a.cost, a.sessions))
                                    .collect(),
                            )),
                        ),
                )
                .child(div().h(px(1.))),
        )
    }
}
