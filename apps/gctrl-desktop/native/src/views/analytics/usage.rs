//! Usage tab: cost by model and agent, latency percentiles, span types, and
//! the proxied network traffic panel. Rollups refetch when a session ends.

use super::format;
use super::widgets::{self, MONO, col, col_w, note, panel, text};
use crate::kernel::api::analytics::{
    self as api, CostAnalytics, LatencyAnalytics, NetDomain, NetTrafficRecord, NetTrafficStats,
    SessionKind, SpanAnalytics, StreamEvent,
};
use crate::kernel::sse::{self, SseEvent};
use crate::kernel::{self, KernelError};
use crate::ui::{self, hue};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task,
    Window, div, px,
};

/// The network panel's time window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetWindow {
    Hour,
    #[default]
    Day,
    Week,
    All,
}

impl NetWindow {
    pub const OPTIONS: [(NetWindow, &'static str); 4] = [
        (NetWindow::Hour, "1h"),
        (NetWindow::Day, "24h"),
        (NetWindow::Week, "7d"),
        (NetWindow::All, "all"),
    ];

    /// The kernel's `since` shorthand; `None` is all time.
    pub fn since(self) -> Option<&'static str> {
        match self {
            NetWindow::Hour => Some("1h"),
            NetWindow::Day => Some("24h"),
            NetWindow::Week => Some("7d"),
            NetWindow::All => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageData {
    pub cost: CostAnalytics,
    pub latency: LatencyAnalytics,
    pub spans: SpanAnalytics,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NetData {
    pub stats: NetTrafficStats,
    pub domains: Vec<NetDomain>,
    pub recent: Vec<NetTrafficRecord>,
}

impl NetData {
    /// No requests and no hosts in the window.
    pub fn is_empty(&self) -> bool {
        self.stats.total_requests == 0 && self.domains.is_empty()
    }
}

pub struct UsageTab {
    pub(crate) kind: SessionKind,
    pub(crate) data: Option<UsageData>,
    pub(crate) error: Option<String>,
    pub(crate) net_window: NetWindow,
    pub(crate) net: Option<NetData>,
    pub(crate) net_error: Option<String>,
    window: AnyWindowHandle,
    _load: Task<()>,
    _net: Task<()>,
    _stream: Task<()>,
}

impl UsageTab {
    pub fn new(kind: SessionKind, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stream = sse::subscribe(cx, api::STREAM_PATH, Self::on_stream);
        let mut tab = Self {
            kind,
            data: None,
            error: None,
            net_window: NetWindow::default(),
            net: None,
            net_error: None,
            window: window.window_handle(),
            _load: Task::ready(()),
            _net: Task::ready(()),
            _stream: stream,
        };
        tab.refresh(cx);
        tab.refresh_net(cx);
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
                Ok(UsageData {
                    cost: api::cost(k, kind)?,
                    latency: api::latency(k, kind)?,
                    spans: api::spans(k, kind)?,
                })
            },
            |this, result, cx| {
                match result {
                    Ok(d) => {
                        this.data = Some(d);
                        this.error = None;
                    }
                    Err(e) => this.error = Some(fail(this.window, &e, cx)),
                }
                cx.notify();
            },
        );
    }

    pub fn refresh_net(&mut self, cx: &mut Context<Self>) {
        let since = self.net_window.since();
        self._net = kernel::run(
            cx,
            move |k| {
                Ok(NetData {
                    stats: api::net_stats(k, since)?,
                    domains: api::net_domains(k, since, 10)?.domains,
                    recent: api::net_logs(k, since, 20)?,
                })
            },
            |this, result, cx| {
                match result {
                    Ok(d) => {
                        this.net = Some(d);
                        this.net_error = None;
                    }
                    Err(e) => this.net_error = Some(fail(this.window, &e, cx)),
                }
                cx.notify();
            },
        );
    }

    pub fn set_net_window(&mut self, w: NetWindow, cx: &mut Context<Self>) {
        if self.net_window != w {
            self.net_window = w;
            self.refresh_net(cx);
            cx.notify();
        }
    }

    pub(crate) fn on_stream(&mut self, ev: SseEvent, cx: &mut Context<Self>) {
        if ev.is_replay_gap()
            || matches!(
                StreamEvent::from_sse(&ev),
                Some(StreamEvent::SessionEnded { .. })
            )
        {
            self.refresh(cx);
        }
    }

    fn render_network(&self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity().downgrade();
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_sm()
                    .font_family(MONO)
                    .text_color(hue::zinc(300))
                    .child("PROXIED NETWORK TRAFFIC"),
            )
            .child(widgets::segmented(
                "net-window",
                &NetWindow::OPTIONS,
                self.net_window,
                move |w, _, cx| {
                    entity
                        .update(cx, |this, cx| this.set_net_window(w, cx))
                        .ok();
                },
            ));
        let section = div().flex().flex_col().gap_4().child(head);

        let Some(net) = &self.net else {
            return match &self.net_error {
                Some(e) => section.child(net_error(e, cx)),
                None => section.child(ui::loading("Loading…")),
            };
        };
        let section = if net.is_empty() {
            section.child(
                div()
                    .p_4()
                    .border_1()
                    .border_color(hue::zinc(800))
                    .text_xs()
                    .font_family(MONO)
                    .text_color(hue::zinc(500))
                    .child(
                        "No proxied requests in this window. Run `gctrl net setup` for the shell env block, then start an agent — its outbound traffic will flow through the local proxy and appear here.",
                    ),
            )
        } else {
            render_traffic(net)
                .into_iter()
                .fold(section, |s, el| s.child(el))
        };
        section.child(note(
            "Per-session attribution lands when the proxy starts tagging outbound traffic with Session-Id (spec Kernel Deps §2). Until then, requests show host/process-level grouping only.",
        ))
    }
}

fn fail(window: AnyWindowHandle, e: &KernelError, cx: &mut App) -> String {
    widgets::toast_error(window, e, cx);
    e.message()
}

fn net_error(e: &str, cx: &mut Context<UsageTab>) -> Div {
    ui::error_state(
        format!("Failed to load network: {e}"),
        cx.listener(|this, _, _, cx| this.refresh_net(cx)),
    )
    .border_1()
    .border_color(hue::zinc(800))
    .child(
        div()
            .text_xs()
            .text_color(hue::zinc(500))
            .child("Start the kernel with `gctrld serve --proxy` to generate the CA cert and start capturing traffic."),
    )
}

/// KPIs, top domains, status codes and recent requests.
fn render_traffic(net: &NetData) -> Vec<AnyElement> {
    let s = &net.stats;
    let mut out = vec![
        div()
            .flex()
            .gap_3()
            .child(widgets::kpi(
                "Requests",
                format::thousands(s.total_requests),
                false,
            ))
            .child(widgets::kpi(
                "Out (req body)",
                format::bytes(s.total_request_bytes),
                false,
            ))
            .child(widgets::kpi(
                "In (resp body)",
                format::bytes(s.total_response_bytes),
                false,
            ))
            .into_any_element(),
    ];
    if !net.domains.is_empty() {
        let cols = [
            col("Host"),
            col_w("Requests", 96., true),
            col_w("Out", 96., true),
            col_w("In", 96., true),
        ];
        out.push(
            panel(
                "Top domains",
                Some(format::count(net.domains.len(), "host")),
            )
            .child(widgets::table(
                &cols,
                net.domains
                    .iter()
                    .map(|d| {
                        vec![
                            text(d.host.clone(), hue::zinc(200)),
                            text(d.requests.to_string(), hue::zinc(400)),
                            text(format::bytes(d.request_bytes), hue::zinc(500)),
                            text(format::bytes(d.response_bytes), hue::emerald()),
                        ]
                    })
                    .collect(),
            ))
            .into_any_element(),
        );
    }
    if !s.by_status.is_empty() {
        out.push(
            panel("Status code distribution", None)
                .children(s.by_status.iter().map(|(code, n)| {
                    let pct = if s.total_requests > 0 {
                        *n as f64 / s.total_requests as f64 * 100.0
                    } else {
                        0.0
                    };
                    let color = widgets::http_color(*code);
                    let bar = if *code >= 400 { color } else { hue::emerald() };
                    widgets::bar_row(text(code.to_string(), color), pct, n.to_string(), bar)
                }))
                .into_any_element(),
        );
    }
    if !net.recent.is_empty() {
        let cols = [
            col_w("Time", 88., false),
            col_w("Method", 72., false),
            col("Host"),
            col("Path"),
            col_w("Status", 64., true),
            col_w("Latency", 80., true),
        ];
        out.push(
            panel(
                "Recent requests",
                Some(format!("latest {}", net.recent.len())),
            )
            .child(widgets::table(
                &cols,
                net.recent
                    .iter()
                    .map(|r| {
                        vec![
                            text(format::local_time(&r.timestamp), hue::zinc(500)),
                            text(r.method.clone(), hue::zinc(300)),
                            text(r.host.clone(), hue::zinc(200)),
                            text(format::path_of(&r.url), hue::zinc(400)),
                            ui::pill(
                                r.status_code.to_string(),
                                widgets::http_color(r.status_code),
                            )
                            .into_any_element(),
                            text(format!("{}ms", r.duration_ms), hue::zinc(500)),
                        ]
                    })
                    .collect(),
            ))
            .into_any_element(),
        );
    }
    out
}

impl Render for UsageTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().id("analytics-usage").size_full().overflow_y_scroll();
        let Some(d) = self.data.clone() else {
            return match self.error.clone() {
                Some(e) => root.child(ui::error_state(
                    format!("Failed to load usage: {e}"),
                    cx.listener(|this, _, _, cx| this.refresh(cx)),
                )),
                None => root.child(ui::kernel_starting()),
            };
        };

        let models = panel(
            "Providers — cost by model",
            Some(format::count(d.cost.by_model.len(), "model")),
        );
        let models = if d.cost.by_model.is_empty() {
            models.child(widgets::empty_row(
                "No model spend recorded in this window.",
            ))
        } else {
            models.child(widgets::table(
                &[
                    col("Model"),
                    col_w("Cost", 96., true),
                    col_w("Calls", 80., true),
                ],
                d.cost
                    .by_model
                    .iter()
                    .map(|m| {
                        vec![
                            text(m.model.clone(), hue::zinc(200)),
                            text(format::cost(m.cost), hue::emerald()),
                            text(m.calls.to_string(), hue::zinc(400)),
                        ]
                    })
                    .collect(),
            ))
        };

        let agents = panel(
            "Tools — cost by agent",
            Some(format::count(d.cost.by_agent.len(), "agent")),
        );
        let agents = if d.cost.by_agent.is_empty() {
            agents.child(widgets::empty_row(
                "No agent activity recorded in this window.",
            ))
        } else {
            agents.child(widgets::table(
                &[
                    col("Agent"),
                    col_w("Cost", 96., true),
                    col_w("Sessions", 80., true),
                ],
                d.cost
                    .by_agent
                    .iter()
                    .map(|a| {
                        vec![
                            text(a.agent.clone(), hue::zinc(200)),
                            text(format::cost(a.cost), hue::emerald()),
                            text(a.sessions.to_string(), hue::zinc(400)),
                        ]
                    })
                    .collect(),
            ))
        };

        let latency = panel("Performance — latency by model", None);
        let latency = if d.latency.by_model.is_empty() {
            latency.child(widgets::empty_row(
                "No generation spans with duration recorded.",
            ))
        } else {
            latency.child(widgets::table(
                &[
                    col("Model"),
                    col_w("p50", 96., true),
                    col_w("p95", 96., true),
                    col_w("p99", 96., true),
                ],
                d.latency
                    .by_model
                    .iter()
                    .map(|l| {
                        let p99 = if l.p99_ms > 5000.0 {
                            hue::amber()
                        } else {
                            hue::zinc(300)
                        };
                        vec![
                            text(l.model.clone(), hue::zinc(200)),
                            text(format::millis(l.p50_ms), hue::zinc(400)),
                            text(format::millis(l.p95_ms), hue::zinc(300)),
                            text(format::millis(l.p99_ms), p99),
                        ]
                    })
                    .collect(),
            ))
        };

        let spans = panel("Span type distribution", None);
        let spans = if d.spans.distribution.is_empty() {
            spans.child(widgets::empty_row("No spans recorded."))
        } else {
            spans.children(d.spans.distribution.iter().map(|s| {
                widgets::bar_row(
                    text(s.span_type.clone(), hue::zinc(300)),
                    s.percentage,
                    s.count.to_string(),
                    hue::emerald(),
                )
            }))
        };

        root.child(
            div()
                .p_6()
                .flex()
                .flex_col()
                .gap_6()
                .font_weight(FontWeight::NORMAL)
                .child(models)
                .child(agents)
                .child(latency)
                .child(spans)
                .child(self.render_network(cx))
                .child(div().h(px(1.))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_windows_map_to_since() {
        assert_eq!(NetWindow::default(), NetWindow::Day);
        assert_eq!(NetWindow::Day.since(), Some("24h"));
        assert_eq!(NetWindow::All.since(), None);
    }
}
