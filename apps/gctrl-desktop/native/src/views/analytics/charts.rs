//! The Sessions tab's timeline and heatmap: two renderings of the loaded
//! session list. Neither fetches; both select a session on click.

use super::format;
use super::widgets::MONO;
use crate::kernel::api::analytics::{SessionStatus, SessionSummary};
use crate::ui::hue;
use chrono::{DateTime, Local, TimeZone as _, Timelike as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, relative, rgba,
};
use std::collections::BTreeMap;
use std::rc::Rc;

const UNKNOWN_AGENT: &str = "(unknown agent)";

fn agent_of(s: &SessionSummary) -> &str {
    if s.agent_name.is_empty() {
        UNKNOWN_AGENT
    } else {
        &s.agent_name
    }
}

// ───────────────────────── Timeline ─────────────────────────

/// One session's bar, as fractions of the time axis.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    /// Index into the session list.
    pub index: usize,
    pub left: f32,
    pub width: f32,
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lane {
    pub agent: String,
    pub bars: Vec<Bar>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    pub min_ms: i64,
    pub max_ms: i64,
    /// One lane per agent, sorted by name; bars in start order.
    pub lanes: Vec<Lane>,
    pub ticks: Vec<i64>,
}

/// Bars narrower than this fraction of the axis widen to it.
pub const MIN_BAR: f32 = 0.004;

/// Lay out `sessions` on a time axis from the first start to `now_ms` or
/// the last end, whichever is later. `None` for an empty list.
pub fn timeline(sessions: &[SessionSummary], now_ms: i64) -> Option<Timeline> {
    if sessions.is_empty() {
        return None;
    }
    let spans: Vec<(i64, i64)> = sessions
        .iter()
        .map(|s| {
            let start = format::epoch_ms(&s.started_at).unwrap_or(now_ms);
            let end = s
                .ended_at
                .as_deref()
                .and_then(format::epoch_ms)
                .unwrap_or(now_ms);
            (start, end)
        })
        .collect();
    let min_ms = spans.iter().map(|(s, _)| *s).min().unwrap_or(now_ms);
    let max_ms = spans
        .iter()
        .map(|(_, e)| *e)
        .max()
        .unwrap_or(now_ms)
        .max(now_ms);
    let span = (max_ms - min_ms).max(1) as f64;

    let mut by_agent: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, s) in sessions.iter().enumerate() {
        by_agent.entry(agent_of(s)).or_default().push(i);
    }
    let lanes = by_agent
        .into_iter()
        .map(|(agent, mut idx)| {
            idx.sort_by_key(|&i| spans[i].0);
            Lane {
                agent: agent.to_string(),
                bars: idx
                    .into_iter()
                    .map(|i| {
                        let (start, end) = spans[i];
                        Bar {
                            index: i,
                            left: ((start - min_ms) as f64 / span) as f32,
                            width: (((end - start) as f64 / span) as f32).max(MIN_BAR),
                            live: sessions[i].is_live(),
                        }
                    })
                    .collect(),
            }
        })
        .collect();
    let step = (max_ms - min_ms) as f64 / 5.0;
    let ticks = (0..6).map(|i| min_ms + (step * i as f64) as i64).collect();
    Some(Timeline {
        min_ms,
        max_ms,
        lanes,
        ticks,
    })
}

fn local(ms: i64) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(ms).single()
}

/// An axis label: `HH:MM` under a day, `MM/DD HH:MM` under a week, else
/// `MM/DD`.
pub fn tick_label(ms: i64, span_ms: i64) -> String {
    let Some(t) = local(ms) else {
        return String::new();
    };
    const DAY: i64 = 24 * 3600 * 1000;
    if span_ms < DAY {
        t.format("%H:%M").to_string()
    } else if span_ms < 7 * DAY {
        t.format("%m/%d %H:%M").to_string()
    } else {
        t.format("%m/%d").to_string()
    }
}

fn abs_label(ms: i64) -> String {
    local(ms)
        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

fn bar_color(status: &SessionStatus, live: bool) -> Hsla {
    if live {
        return hue::emerald();
    }
    match status {
        SessionStatus::Failed => hue::rose(),
        SessionStatus::Cancelled => hue::amber(),
        _ => hue::zinc(500),
    }
}

const LANE_H: f32 = 22.;
const LANE_GAP: f32 = 4.;
const LABEL_W: f32 = 140.;

/// Called with the index of the clicked session.
pub type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub fn render_timeline(
    sessions: &[SessionSummary],
    selected: Option<&str>,
    now_ms: i64,
    on_pick: OnPick,
) -> Div {
    let Some(tl) = timeline(sessions, now_ms) else {
        return div()
            .p_8()
            .text_sm()
            .font_family(MONO)
            .text_color(hue::zinc(600))
            .child("No sessions in the current window. Spawn an agent to populate this view.");
    };
    let span = (tl.max_ms - tl.min_ms).max(1);
    let lanes = tl.lanes.iter().map(|lane| {
        let bars = lane.bars.iter().map(|b| {
            let s = &sessions[b.index];
            let pick = on_pick.clone();
            let index = b.index;
            let is_selected = selected == Some(s.id.as_str());
            let tip = format!(
                "{}\n{} → {}\n{}",
                if s.agent_name.is_empty() {
                    "—"
                } else {
                    &s.agent_name
                },
                format::local_datetime(&s.started_at),
                if s.ended_at.is_some() {
                    s.ended_at
                        .as_deref()
                        .map(format::local_datetime)
                        .unwrap_or_default()
                } else {
                    "live".to_string()
                },
                format::cost(s.total_cost_usd),
            );
            div()
                .id(("timeline-bar", b.index))
                .role(Role::Button)
                .aria_label(SharedString::from(format!(
                    "Session {} on agent {}",
                    s.id, s.agent_name
                )))
                .absolute()
                .top(px(5.))
                .h(px(12.))
                .left(relative(b.left))
                .w(relative(b.width))
                .min_w(px(4.))
                .rounded_sm()
                .cursor_pointer()
                .bg(bar_color(&s.status, b.live))
                .when(is_selected, |d| d.border_1().border_color(hue::emerald()))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, window, cx| pick(index, window, cx))
        });
        div()
            .flex()
            .items_center()
            .h(px(LANE_H))
            .mb(px(LANE_GAP))
            .child(
                div()
                    .w(px(LABEL_W))
                    .flex_shrink_0()
                    .pr_2()
                    .flex()
                    .justify_end()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(11.))
                    .font_family(MONO)
                    .text_color(hue::zinc(400))
                    .child(lane.agent.clone()),
            )
            .child(div().relative().flex_1().h_full().children(bars))
    });
    let axis = div()
        .flex()
        .h(px(22.))
        .border_t_1()
        .border_color(hue::zinc(800))
        .child(div().w(px(LABEL_W)).flex_shrink_0())
        .child(
            div()
                .relative()
                .flex_1()
                .h_full()
                .children(tl.ticks.iter().enumerate().map(|(i, t)| {
                    let frac = (t - tl.min_ms) as f32 / span as f32;
                    div()
                        .absolute()
                        .top(px(4.))
                        .left(relative(frac))
                        .when(i == tl.ticks.len() - 1, |d| d.ml(px(-40.)))
                        .text_size(px(10.))
                        .font_family(MONO)
                        .text_color(hue::zinc(500))
                        .child(tick_label(*t, span))
                })),
        );
    let agents = tl.lanes.len();
    div()
        .p_4()
        .child(
            div()
                .flex()
                .justify_between()
                .mb_3()
                .text_size(px(11.))
                .font_family(MONO)
                .text_color(hue::zinc(500))
                .child(format!(
                    "{} · {}",
                    format::count(agents, "agent").to_uppercase(),
                    format::count(sessions.len(), "session").to_uppercase()
                ))
                .child(format!(
                    "{} → {}",
                    abs_label(tl.min_ms),
                    abs_label(tl.max_ms)
                )),
        )
        .child(
            div()
                .pt_1()
                .border_1()
                .border_color(hue::zinc(800))
                .bg(hue::zinc(900).opacity(0.3))
                .overflow_hidden()
                .children(lanes)
                .child(axis),
        )
        .child(legend())
}

fn legend() -> Div {
    let item = |color: Hsla, label: &'static str| {
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(div().size(px(10.)).rounded_sm().bg(color))
            .child(label)
    };
    div()
        .flex()
        .gap_4()
        .mt_2()
        .text_size(px(10.))
        .font_family(MONO)
        .text_color(hue::zinc(500))
        .child(item(hue::emerald(), "LIVE"))
        .child(item(hue::zinc(500), "COMPLETED"))
        .child(item(hue::rose(), "FAILED"))
        .child(item(hue::amber(), "CANCELLED"))
}

// ───────────────────────── Heatmap ─────────────────────────

/// What a heatmap cell measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HeatMode {
    #[default]
    Count,
    Cost,
}

impl HeatMode {
    pub const OPTIONS: [(HeatMode, &'static str); 2] =
        [(HeatMode::Count, "count"), (HeatMode::Cost, "cost")];

    pub fn label(self) -> &'static str {
        match self {
            HeatMode::Count => "count",
            HeatMode::Cost => "cost",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    pub value: f64,
    /// Indexes into the session list, in list order.
    pub sessions: Vec<usize>,
}

/// Agent × hour-of-day buckets.
#[derive(Debug, Clone, PartialEq)]
pub struct Heatmap {
    /// Sorted agent names; rows of the grid.
    pub agents: Vec<String>,
    /// `(agent row, hour)` → cell.
    pub cells: BTreeMap<(usize, u32), Cell>,
    pub max: f64,
}

impl Heatmap {
    pub fn cell(&self, agent: usize, hour: u32) -> Option<&Cell> {
        self.cells.get(&(agent, hour))
    }
}

/// Bucket sessions by agent and start hour; a cell's value is its session
/// count or summed cost. `hour_of` maps a start time to its hour; sessions
/// whose time does not parse are skipped.
pub fn heatmap(
    sessions: &[SessionSummary],
    mode: HeatMode,
    hour_of: impl Fn(&str) -> Option<u32>,
) -> Heatmap {
    let mut agents: Vec<String> = sessions.iter().map(|s| agent_of(s).to_string()).collect();
    agents.sort();
    agents.dedup();
    let mut cells: BTreeMap<(usize, u32), Cell> = BTreeMap::new();
    for (i, s) in sessions.iter().enumerate() {
        let Some(hour) = hour_of(&s.started_at) else {
            continue;
        };
        let row = agents
            .binary_search_by(|a| a.as_str().cmp(agent_of(s)))
            .unwrap_or(0);
        let cell = cells.entry((row, hour)).or_default();
        cell.value += match mode {
            HeatMode::Count => 1.0,
            HeatMode::Cost => s.total_cost_usd,
        };
        cell.sessions.push(i);
    }
    let max = cells.values().map(|c| c.value).fold(0.0, f64::max);
    Heatmap { agents, cells, max }
}

/// The local hour a timestamp falls in.
pub fn local_hour(iso: &str) -> Option<u32> {
    crate::ui::time::parse(iso).map(|t| t.with_timezone(&Local).hour())
}

/// One of five intensity steps for a non-empty cell.
pub fn bucket(value: f64, max: f64) -> usize {
    if max <= 0.0 {
        return 0;
    }
    ((value / max * 5.0).floor() as usize).min(4)
}

const STEPS: [u32; 5] = [0x10b98133, 0x10b98166, 0x10b98199, 0x10b981cc, 0x10b981ff];
const CELL: f32 = 28.;

fn cell_value(mode: HeatMode, v: f64) -> String {
    match mode {
        HeatMode::Count => {
            let n = v as u64;
            format!("{n} session{}", if n == 1 { "" } else { "s" })
        }
        HeatMode::Cost => format::cost(v),
    }
}

pub fn render_heatmap(
    sessions: &[SessionSummary],
    selected: Option<&str>,
    mode: HeatMode,
    mode_picker: impl IntoElement,
    on_pick: OnPick,
) -> Div {
    if sessions.is_empty() {
        return div()
            .p_8()
            .text_sm()
            .font_family(MONO)
            .text_color(hue::zinc(500))
            .child("No sessions in the current window.");
    }
    let map = heatmap(sessions, mode, local_hour);
    let hours = div()
        .flex()
        .gap(px(2.))
        .child(div().w(px(160.)).flex_shrink_0())
        .children((0..24).map(|h| {
            div()
                .w(px(CELL))
                .flex()
                .justify_center()
                .text_size(px(10.))
                .font_family(MONO)
                .text_color(hue::zinc(500))
                .child(h.to_string())
        }));
    let rows = map.agents.iter().enumerate().map(|(row, agent)| {
        let cells = (0..24u32).map(|h| {
            let base = div().size(px(CELL)).flex_shrink_0();
            let Some(cell) = map.cell(row, h) else {
                return base.bg(hue::zinc(900)).into_any_element();
            };
            let first = cell.sessions[0];
            let is_selected = cell
                .sessions
                .iter()
                .any(|&i| selected == Some(sessions[i].id.as_str()));
            let tip = format!("{agent} @ {h}:00 — {}", cell_value(mode, cell.value));
            let pick = on_pick.clone();
            base.id(("heat-cell", row * 24 + h as usize))
                .role(Role::Button)
                .aria_label(SharedString::from(tip.clone()))
                .bg(rgba(STEPS[bucket(cell.value, map.max)]))
                .cursor_pointer()
                .when(is_selected, |d| d.border_1().border_color(hue::emerald()))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, window, cx| pick(first, window, cx))
                .into_any_element()
        });
        div()
            .flex()
            .gap(px(2.))
            .child(
                div()
                    .w(px(160.))
                    .flex_shrink_0()
                    .pr_3()
                    .flex()
                    .items_center()
                    .justify_end()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(11.))
                    .font_family(MONO)
                    .text_color(hue::zinc(500))
                    .child(agent.clone()),
            )
            .children(cells)
    });
    let scale = (map.max > 0.0).then(|| {
        let (lo, hi) = match mode {
            HeatMode::Count => ("0".to_string(), format!("{}", map.max as u64)),
            HeatMode::Cost => ("$0".to_string(), format::cost(map.max)),
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .mt_2()
            .text_size(px(10.))
            .font_family(MONO)
            .text_color(hue::zinc(500))
            .child(lo)
            .child(
                div().flex().children(
                    STEPS
                        .iter()
                        .map(|c| div().w(px(24.)).h(px(8.)).bg(rgba(*c))),
                ),
            )
            .child(hi)
    });
    div()
        .p_4()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .mb_3()
                .child(
                    div()
                        .text_size(px(11.))
                        .font_family(MONO)
                        .text_color(hue::zinc(500))
                        .child(format!(
                            "{} · 24 HOURS · INTENSITY = {}",
                            format::count(map.agents.len(), "agent").to_uppercase(),
                            mode.label().to_uppercase()
                        )),
                )
                .child(mode_picker),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .p_3()
                .border_1()
                .border_color(hue::zinc(800))
                .bg(hue::zinc(900).opacity(0.3))
                .child(hours)
                .children(rows),
        )
        .children(scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, agent: &str, start: &str, end: Option<&str>, cost: f64) -> SessionSummary {
        let mut s = SessionSummary::placeholder(id, agent, start);
        s.ended_at = end.map(str::to_string);
        if end.is_some() {
            s.status = SessionStatus::Completed;
        }
        s.total_cost_usd = cost;
        s
    }

    fn ms(iso: &str) -> i64 {
        format::epoch_ms(iso).unwrap()
    }

    #[test]
    fn timeline_lanes_by_agent_with_bars_in_start_order() {
        let sessions = vec![
            session(
                "b2",
                "beta",
                "2026-12-01T10:30:00Z",
                Some("2026-12-01T11:00:00Z"),
                0.0,
            ),
            session(
                "a1",
                "alpha",
                "2026-12-01T10:00:00Z",
                Some("2026-12-01T10:30:00Z"),
                0.0,
            ),
            session("b1", "beta", "2026-12-01T10:00:00Z", None, 0.0),
            session(
                "u1",
                "",
                "2026-12-01T11:00:00Z",
                Some("2026-12-01T11:00:00Z"),
                0.0,
            ),
        ];
        let now = ms("2026-12-01T12:00:00Z");
        let tl = timeline(&sessions, now).unwrap();
        assert_eq!(tl.min_ms, ms("2026-12-01T10:00:00Z"));
        assert_eq!(tl.max_ms, now);
        let names: Vec<_> = tl.lanes.iter().map(|l| l.agent.as_str()).collect();
        assert_eq!(names, ["(unknown agent)", "alpha", "beta"]);
        let beta = &tl.lanes[2];
        assert_eq!(
            beta.bars.iter().map(|b| b.index).collect::<Vec<_>>(),
            [2, 0]
        );
        // The live session runs to now: the whole two-hour axis.
        assert_eq!(beta.bars[0].left, 0.0);
        assert_eq!(beta.bars[0].width, 1.0);
        assert!(beta.bars[0].live);
        assert_eq!(beta.bars[1].left, 0.25);
        // A zero-length session still gets a visible bar.
        assert_eq!(tl.lanes[0].bars[0].width, MIN_BAR);
        assert_eq!(tl.ticks.len(), 6);
        assert_eq!(tl.ticks[5], now);
        assert!(timeline(&[], now).is_none());
    }

    #[test]
    fn heatmap_counts_and_sums_cost_per_agent_hour() {
        let sessions = vec![
            session("1", "alpha", "2026-12-01T09:10:00Z", None, 0.5),
            session("2", "alpha", "2026-12-01T09:50:00Z", None, 0.25),
            session("3", "beta", "2026-12-01T13:00:00Z", None, 2.0),
            session("4", "alpha", "bad time", None, 9.0),
        ];
        let utc_hour = |iso: &str| crate::ui::time::parse(iso).map(|t| t.hour());
        let counts = heatmap(&sessions, HeatMode::Count, utc_hour);
        assert_eq!(counts.agents, ["alpha", "beta"]);
        assert_eq!(counts.cell(0, 9).unwrap().value, 2.0);
        assert_eq!(counts.cell(0, 9).unwrap().sessions, [0, 1]);
        assert_eq!(counts.cell(1, 13).unwrap().value, 1.0);
        assert_eq!(counts.max, 2.0);
        assert!(counts.cell(0, 10).is_none());

        let costs = heatmap(&sessions, HeatMode::Cost, utc_hour);
        assert_eq!(costs.cell(0, 9).unwrap().value, 0.75);
        assert_eq!(costs.max, 2.0);
    }

    #[test]
    fn intensity_buckets() {
        assert_eq!(bucket(0.1, 1.0), 0);
        assert_eq!(bucket(0.5, 1.0), 2);
        assert_eq!(bucket(1.0, 1.0), 4);
        assert_eq!(bucket(1.0, 0.0), 0);
    }

    #[test]
    fn tick_labels_follow_the_span() {
        let t = ms("2026-12-01T10:00:00Z");
        assert_eq!(tick_label(t, 3_600_000).len(), 5);
        assert_eq!(tick_label(t, 2 * 24 * 3_600_000).len(), 11);
        assert_eq!(tick_label(t, 30 * 24 * 3_600_000).len(), 5);
    }
}
