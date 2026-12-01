//! Schedule (`/schedule`, `/schedule/:name`, `/schedule/:name/runs/:id`):
//! the port of the SPA's `SchedulePage`. A KPI strip from
//! `GET /api/schedules/summary`, routine cards grouped by name prefix with a
//! sparkline of recent runs, and a detail drawer listing the selected
//! routine's runs. The view polls every 30 s; run now, enable and disable
//! call `kernel::api::schedule`.
//!
//! Selecting a routine or a run records `/schedule/:name` or
//! `/schedule/:name/runs/:id` as the window's route; a view built from such
//! a route opens that routine's drawer and expands that run.

pub mod logic;
#[cfg(test)]
mod tests;

use crate::kernel::api::schedule::{self as api, Health, Run, RunStatus, Schedule, Summary};
use crate::kernel::{self, KernelError, KernelResult};
use crate::shell::{Nav, toast};
use crate::ui::{self, hue};
use chrono::{DateTime, Local, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, Global, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    TestSupportExt as _, Window, div, px, relative,
};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

pub const POLL_EVERY: Duration = Duration::from_secs(30);

/// The instant the view treats as now. Tests install a fixed one; without
/// it the view reads the system clock.
#[derive(Clone, Copy)]
pub struct Clock(pub fn() -> DateTime<Utc>);

impl Global for Clock {}

fn now(cx: &App) -> DateTime<Utc> {
    cx.try_global::<Clock>().map_or_else(Utc::now, |c| (c.0)())
}

/// The last good list and summary.
struct Loaded {
    schedules: Vec<Schedule>,
    summary: Summary,
}

/// A routine's sparkline data. A routine with no entry is loading.
enum Spark {
    Loaded(Vec<Run>),
    /// The first load failed; nothing to draw.
    Failed,
}

enum Runs {
    Loading,
    Loaded(Vec<Run>),
    /// The first load failed with this message.
    Failed(String),
}

/// The selected routine's run history.
struct Drawer {
    name: String,
    runs: Runs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Action {
    RunNow,
    Toggle,
}

/// Shows a toast for the first failure of a kind, not for each poll that
/// repeats it. A success clears it.
#[derive(Default)]
struct ErrorLatch(Option<String>);

impl ErrorLatch {
    fn report(&mut self, e: &KernelError, window: &mut Window, cx: &mut App) {
        let message = e.message();
        if self.0.as_deref() != Some(message.as_str()) {
            toast::kernel_error(window, cx, e);
        }
        self.0 = Some(message);
    }

    fn clear(&mut self) {
        self.0 = None;
    }
}

pub struct ScheduleView {
    nav: Nav,
    /// The routine whose drawer is open.
    selected: Option<String>,
    /// The expanded run in the drawer.
    selected_run: Option<String>,
    data: Option<Loaded>,
    /// The last load's error while `data` is empty.
    load_error: Option<String>,
    sparks: HashMap<String, Spark>,
    drawer: Option<Drawer>,
    busy: HashSet<(Action, String)>,
    list_errors: ErrorLatch,
    spark_errors: ErrorLatch,
    drawer_errors: ErrorLatch,
    refresh_task: Option<Task<()>>,
    spark_task: Option<Task<()>>,
    drawer_task: Option<Task<()>>,
    _poll: Task<()>,
}

impl ScheduleView {
    pub fn new(
        name: Option<String>,
        run_id: Option<String>,
        nav: Nav,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                if this
                    .update_in(cx, |this, window, cx| this.refresh(window, cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(POLL_EVERY).await;
            }
        });
        Self {
            nav,
            drawer: name.clone().map(|name| Drawer {
                name,
                runs: Runs::Loading,
            }),
            selected_run: run_id.filter(|_| name.is_some()),
            selected: name,
            data: None,
            load_error: None,
            sparks: HashMap::new(),
            busy: HashSet::new(),
            list_errors: ErrorLatch::default(),
            spark_errors: ErrorLatch::default(),
            drawer_errors: ErrorLatch::default(),
            refresh_task: None,
            spark_task: None,
            drawer_task: None,
            _poll: poll,
        }
    }

    /// Reload the list and summary, then each routine's sparkline and the
    /// open drawer's runs.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_task = Some(kernel::run_in(
            window,
            cx,
            |k| Ok((api::list(k)?, api::summary(k)?)),
            |this, result, window, cx| {
                match result {
                    Ok((list, summary)) => {
                        this.data = Some(Loaded {
                            schedules: list.schedules,
                            summary,
                        });
                        this.load_error = None;
                        this.list_errors.clear();
                        this.load_sparklines(window, cx);
                        this.load_drawer(window, cx);
                    }
                    Err(e) => {
                        if this.data.is_none() {
                            this.load_error = Some(e.message());
                        }
                        this.list_errors.report(&e, window, cx);
                    }
                }
                cx.notify();
            },
        ));
    }

    fn load_sparklines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = &self.data else { return };
        let names: Vec<String> = data.schedules.iter().map(|s| s.name.clone()).collect();
        self.sparks.retain(|name, _| names.contains(name));
        let query = logic::sparkline_query(now(cx));
        self.spark_task = Some(kernel::run_in(
            window,
            cx,
            move |k| {
                Ok(names
                    .into_iter()
                    .map(|name| {
                        let runs = api::runs(k, &name, &query).map(|l| l.runs);
                        (name, runs)
                    })
                    .collect::<Vec<_>>())
            },
            |this, result: KernelResult<Vec<(String, KernelResult<Vec<Run>>)>>, window, cx| {
                let Ok(results) = result else { return };
                let mut first_error = None;
                for (name, runs) in results {
                    match runs {
                        Ok(runs) => {
                            this.sparks.insert(name, Spark::Loaded(runs));
                        }
                        Err(e) => {
                            this.sparks.entry(name).or_insert(Spark::Failed);
                            first_error.get_or_insert(e);
                        }
                    }
                }
                match first_error {
                    Some(e) => this.spark_errors.report(&e, window, cx),
                    None => this.spark_errors.clear(),
                }
                cx.notify();
            },
        ));
    }

    /// Load the selected routine's runs, keeping the last good list on
    /// failure.
    fn load_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.selected.clone() else {
            self.drawer = None;
            self.drawer_task = None;
            return;
        };
        if self.drawer.as_ref().is_none_or(|d| d.name != name) {
            self.drawer = Some(Drawer {
                name: name.clone(),
                runs: Runs::Loading,
            });
        }
        let query = logic::drawer_query();
        let for_name = name.clone();
        self.drawer_task = Some(kernel::run_in(
            window,
            cx,
            move |k| api::runs(k, &for_name, &query).map(|l| l.runs),
            move |this, result, window, cx| {
                let Some(drawer) = this.drawer.as_mut().filter(|d| d.name == name) else {
                    return;
                };
                match result {
                    Ok(runs) => {
                        drawer.runs = Runs::Loaded(runs);
                        this.drawer_errors.clear();
                    }
                    Err(e) => {
                        if !matches!(drawer.runs, Runs::Loaded(_)) {
                            drawer.runs = Runs::Failed(e.message());
                        }
                        this.drawer_errors.report(&e, window, cx);
                    }
                }
                cx.notify();
            },
        ));
    }

    /// Open `name`'s drawer, or close the drawer with `None`.
    fn select(&mut self, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = name;
        self.selected_run = None;
        let path = match &self.selected {
            Some(name) => format!("/schedule/{name}"),
            None => "/schedule".into(),
        };
        self.nav.set_route(&path, window, cx);
        self.load_drawer(window, cx);
        cx.notify();
    }

    /// Expand run `id`, or collapse it when it is already expanded.
    fn toggle_run(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.selected.clone() else {
            return;
        };
        let path = if self.selected_run.as_deref() == Some(id.as_str()) {
            self.selected_run = None;
            format!("/schedule/{name}")
        } else {
            let path = format!("/schedule/{name}/runs/{id}");
            self.selected_run = Some(id);
            path
        };
        self.nav.set_route(&path, window, cx);
        cx.notify();
    }

    fn run_now(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy.insert((Action::RunNow, name.clone())) {
            return;
        }
        cx.notify();
        let for_call = name.clone();
        kernel::run_in(
            window,
            cx,
            move |k| api::run_now(k, &for_call),
            move |this, result, window, cx| {
                this.busy.remove(&(Action::RunNow, name));
                match result {
                    Ok(r) => {
                        if r.fired {
                            toast::success(window, cx, format!("Ran {}", r.name));
                        } else {
                            let why = r.error.unwrap_or_else(|| "did not fire".into());
                            toast::error(window, cx, format!("{}: {why}", r.name));
                        }
                        this.refresh(window, cx);
                    }
                    Err(e) => toast::kernel_error(window, cx, &e),
                }
                cx.notify();
            },
        )
        .detach();
    }

    /// Disable an enabled routine, enable a disabled one.
    fn toggle(&mut self, name: String, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy.insert((Action::Toggle, name.clone())) {
            return;
        }
        cx.notify();
        let for_call = name.clone();
        kernel::run_in(
            window,
            cx,
            move |k| {
                if enabled {
                    api::disable(k, &for_call)
                } else {
                    api::enable(k, &for_call)
                }
            },
            move |this, result, window, cx| {
                this.busy.remove(&(Action::Toggle, name));
                match result {
                    Ok(()) => this.refresh(window, cx),
                    Err(e) => toast::kernel_error(window, cx, &e),
                }
                cx.notify();
            },
        )
        .detach();
    }
}

// ───────────────────────── rendering ─────────────────────────

fn mono(cx: &App) -> SharedString {
    cx.theme().mono_font_family.clone()
}

fn health_color(health: Option<Health>) -> Hsla {
    match health {
        Some(Health::Green) => hue::emerald(),
        Some(Health::Amber) => hue::amber(),
        Some(Health::Red) => hue::rose(),
        Some(Health::Pending) | None => hue::zinc(400),
        Some(Health::Paused) => hue::zinc(500),
    }
}

fn health_badge(health: Option<Health>) -> impl IntoElement {
    let text = health.map_or("unknown", Health::as_str).to_uppercase();
    ui::pill(text, health_color(health)).flex_shrink_0()
}

fn run_color(status: RunStatus) -> Hsla {
    match status {
        RunStatus::Success => hue::emerald(),
        RunStatus::Interrupted => hue::zinc(400),
        _ => hue::rose(),
    }
}

/// The uppercase caption above a KPI value.
fn caption(text: &str) -> impl IntoElement {
    div()
        .text_size(px(11.))
        .text_color(hue::zinc(500))
        .child(text.to_uppercase())
}

fn faint(text: impl Into<SharedString>) -> gpui_kit::Div {
    div()
        .text_size(px(11.))
        .text_color(hue::zinc(500).opacity(0.7))
        .child(text.into())
}

fn card() -> gpui_kit::Div {
    div()
        .p_4()
        .rounded(px(6.))
        .border_1()
        .border_color(hue::zinc(800))
        .bg(hue::zinc(900).opacity(0.6))
}

fn kpi_strip(summary: &Summary) -> impl IntoElement {
    let by = &summary.by_health;
    let runs = &summary.runs_last_24h;
    let health_total = logic::health_total(by);
    let runs_total = logic::runs_total(runs);
    let pct = logic::success_pct(runs);

    let count = |n: i64, label: &str, color: Hsla| {
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .child(n.to_string()),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(hue::zinc(500))
                    .child(label.to_uppercase()),
            )
    };

    let routines = card()
        .flex_1()
        .child(caption("Routines"))
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hue::zinc(100))
                .child(summary.total.to_string()),
        )
        .child(faint(format!("{} paused", by.paused)));

    let health = div()
        .id("schedule-kpi-health")
        .flex_1()
        .child(
            card()
                .size_full()
                .child(caption("Health"))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap_3()
                        .mt_1()
                        .child(count(by.green, "green", hue::emerald()))
                        .child(count(by.amber, "amber", hue::amber()))
                        .child(count(by.red, "red", hue::rose()))
                        .child(count(by.pending, "pending", hue::zinc(400)))
                        .child(count(by.paused, "paused", hue::zinc(400))),
                )
                .when(health_total == 0, |d| {
                    d.child(faint("no routines registered"))
                }),
        )
        .test_support();

    let fires = div()
        .id("schedule-kpi-runs")
        .flex_1()
        .child(
            card()
                .size_full()
                .child(caption("Runs (24h)"))
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hue::zinc(100))
                        .child(runs_total.to_string()),
                )
                .when(runs_total > 0, |d| {
                    d.child(
                        div()
                            .mt_2()
                            .h(px(6.))
                            .flex()
                            .overflow_hidden()
                            .border_1()
                            .border_color(hue::zinc(800))
                            .bg(hue::zinc(900))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(pct / 100.0))
                                    .bg(hue::emerald().opacity(0.5)),
                            )
                            .child(div().h_full().flex_1().bg(hue::rose().opacity(0.5))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            .mt_1()
                            .text_size(px(10.))
                            .text_color(hue::zinc(500))
                            .child(
                                div()
                                    .text_color(hue::emerald())
                                    .child(runs.success.to_string()),
                            )
                            .child("/")
                            .child(
                                div()
                                    .when(runs.failure > 0, |d| d.text_color(hue::rose()))
                                    .child(runs.failure.to_string()),
                            ),
                    )
                })
                .when(runs_total == 0, |d| {
                    d.child(faint("no fires in the last 24h"))
                }),
        )
        .test_support();

    div()
        .id("schedule-kpi")
        .flex()
        .gap_4()
        .p_6()
        .border_b_1()
        .border_color(hue::zinc(800))
        .child(routines)
        .child(health)
        .child(fires)
        .test_support()
}

fn sparkline(spark: Option<&Spark>, now: DateTime<Utc>) -> AnyElement {
    let note = |id: &'static str, text: &'static str| {
        div()
            .id(id)
            .h(px(12.))
            .flex()
            .items_center()
            .text_size(px(10.))
            .text_color(hue::zinc(500).opacity(0.4))
            .child(text)
            .test_support()
            .into_any_element()
    };
    let runs = match spark {
        None => return note("sparkline-loading", "loading…"),
        Some(Spark::Failed) => return note("sparkline-empty", "no fires yet"),
        Some(Spark::Loaded(runs)) => logic::sparkline_window(runs, now),
    };
    if runs.is_empty() {
        return note("sparkline-empty", "no fires yet");
    }
    div()
        .id("sparkline")
        .h(px(12.))
        .flex()
        .items_center()
        .gap(px(2.))
        .children(runs.into_iter().map(|r| {
            div()
                .w(px(6.))
                .h(px(12.))
                .rounded(px(1.))
                .bg(run_color(r.status).opacity(0.7))
        }))
        .test_support()
        .into_any_element()
}

impl ScheduleView {
    fn routine_card(&self, s: &Schedule, now: DateTime<Utc>, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selected.as_deref() == Some(s.name.as_str());
        let running = self.busy.contains(&(Action::RunNow, s.name.clone()));
        let toggling = self.busy.contains(&(Action::Toggle, s.name.clone()));
        let name = s.name.clone();
        let enabled = s.enabled;
        let mono = mono(cx);

        let select = {
            let name = name.clone();
            cx.listener(move |this, _, window, cx| this.select(Some(name.clone()), window, cx))
        };
        let run_now = {
            let name = name.clone();
            cx.listener(move |this, _, window, cx| this.run_now(name.clone(), window, cx))
        };
        let toggle = {
            let name = name.clone();
            cx.listener(move |this, _, window, cx| this.toggle(name.clone(), enabled, window, cx))
        };

        let toggle_button = Button::new("toggle")
            .label(if enabled { "disable" } else { "enable" })
            .small()
            .outline()
            .loading(toggling)
            .disabled(toggling)
            .on_click(toggle);
        let toggle_button = if enabled {
            toggle_button
        } else {
            toggle_button.warning()
        };

        div()
            .id(SharedString::from(name))
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded(px(6.))
            .border_1()
            .cursor_pointer()
            .when(selected, |d| {
                d.border_color(hue::emerald().opacity(0.4))
                    .bg(hue::emerald().opacity(0.05))
            })
            .when(!selected, |d| {
                d.border_color(hue::zinc(800))
                    .bg(hue::zinc(900).opacity(0.6))
                    .hover(|s| s.border_color(hue::zinc(700)))
            })
            .on_click(select)
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_family(mono.clone())
                                    .text_color(hue::zinc(100))
                                    .truncate()
                                    .child(s.name.clone()),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .text_size(px(11.))
                                    .font_family(mono.clone())
                                    .text_color(hue::zinc(500))
                                    .child(s.cron.clone()),
                            ),
                    )
                    .child(health_badge(s.health)),
            )
            .child(sparkline(self.sparks.get(&s.name), now))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_size(px(11.))
                    .font_family(mono)
                    .text_color(hue::zinc(500))
                    .child(format!(
                        "last: {}",
                        logic::relative_or_dash(s.last_run_at.as_deref(), now)
                    ))
                    .child(div().text_color(hue::zinc(700)).child("·"))
                    .child(format!(
                        "next: {}",
                        logic::relative_or_dash(s.next_run_at.as_deref(), now)
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .pt_1()
                    .child(
                        Button::new("run-now")
                            .label("run now")
                            .small()
                            .outline()
                            .success()
                            .loading(running)
                            .disabled(running)
                            .on_click(run_now),
                    )
                    .child(toggle_button),
            )
            .test_support()
            .into_any_element()
    }

    fn status_grid(
        &self,
        data: &Loaded,
        now: DateTime<Utc>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if data.schedules.is_empty() {
            return div()
                .id("schedule-empty")
                .p_8()
                .text_sm()
                .text_color(hue::zinc(500))
                .child("No routines registered yet.")
                .child(div().mt_2().text_xs().text_color(hue::zinc(600)).child(
                    "The daemon plants _internal.scheduler_runs_gc on startup \
                             automatically. User routines come from POST /api/schedules.",
                ))
                .test_support()
                .into_any_element();
        }
        let wide = window.viewport_size().width >= px(1024.);
        let mut grid = div().id("schedule-grid").flex().flex_col().gap_6().p_4();
        for (prefix, rows) in logic::group_by_prefix(&data.schedules) {
            let mut cards = div().grid().grid_cols(if wide { 2 } else { 1 }).gap_3();
            for s in rows {
                cards = cards.child(self.routine_card(s, now, cx));
            }
            grid = grid.child(
                div()
                    .child(
                        div()
                            .px_2()
                            .mb_2()
                            .text_size(px(10.))
                            .text_color(hue::zinc(500).opacity(0.7))
                            .child(prefix.to_uppercase()),
                    )
                    .child(cards),
            );
        }
        grid.test_support().into_any_element()
    }

    fn drawer(&self, s: &Schedule, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = mono(cx);
        let row = |label: &str, value: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(hue::zinc(600))
                        .child(label.to_uppercase()),
                )
                .child(value)
        };
        let text = |t: String| {
            div()
                .text_color(hue::zinc(200))
                .font_family(mono.clone())
                .truncate()
                .max_w(px(280.))
                .child(t)
                .into_any_element()
        };

        let body: AnyElement = match self.drawer.as_ref().map(|d| &d.runs) {
            Some(Runs::Loaded(runs)) if runs.is_empty() => div()
                .id("schedule-drawer-empty-runs")
                .p_4()
                .text_xs()
                .text_color(hue::zinc(500))
                .child("No fire history yet.")
                .test_support()
                .into_any_element(),
            Some(Runs::Loaded(runs)) => div()
                .id("schedule-runs-list")
                .flex()
                .flex_col()
                .children(runs.iter().map(|r| self.run_row(r, cx)))
                .test_support()
                .into_any_element(),
            Some(Runs::Failed(message)) => div()
                .id("schedule-drawer-error")
                .p_4()
                .text_xs()
                .text_color(hue::rose())
                .child(format!("Failed to load runs: {message}"))
                .test_support()
                .into_any_element(),
            Some(Runs::Loading) | None => div()
                .p_4()
                .text_xs()
                .text_color(hue::zinc(500))
                .child("Loading run history…")
                .into_any_element(),
        };

        div()
            .id("schedule-drawer")
            .w(px(480.))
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
                    .h(px(40.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .border_b_1()
                    .border_color(hue::zinc(800))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_family(mono.clone())
                            .text_color(hue::zinc(400))
                            .truncate()
                            .child(s.name.to_uppercase()),
                    )
                    .child(
                        Button::new("schedule-drawer-close")
                            .ghost()
                            .xsmall()
                            .icon(IconName::X)
                            .tooltip("Close")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.select(None, window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .border_b_1()
                    .border_color(hue::zinc(800))
                    .child(row("Cron", text(s.cron.clone())))
                    .child(row("Target", text(s.target_kind.to_uppercase())))
                    .child(row("Health", health_badge(s.health).into_any_element()))
                    .child(row(
                        "Run / fail",
                        text(format!("{} / {}", s.run_count, s.failure_count)),
                    )),
            )
            .child(
                div()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(hue::zinc(800))
                    .text_size(px(10.))
                    .text_color(hue::zinc(500))
                    .child("RUNS"),
            )
            .child(
                div()
                    .id("schedule-drawer-runs")
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .overflow_y_scrollbar(),
            )
            .test_support()
    }

    fn run_row(&self, r: &Run, cx: &mut Context<Self>) -> AnyElement {
        let expanded = self.selected_run.as_deref() == Some(r.id.as_str());
        let color = run_color(r.status);
        let id = r.id.clone();
        div()
            .id(SharedString::from(r.id.clone()))
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(hue::zinc(800))
            .cursor_pointer()
            .on_click(
                cx.listener(move |this, _, window, cx| this.toggle_run(id.clone(), window, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_xs()
                    .child(ui::pill(r.status.as_str().to_uppercase(), color))
                    .child(
                        div()
                            .text_color(hue::zinc(500))
                            .child(logic::format_stamp(&r.started_at, &Local)),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .text_color(hue::zinc(500))
                            .child(logic::format_duration(r.duration_ms)),
                    ),
            )
            .when_some(logic::run_detail(r).filter(|_| expanded), |d, detail| {
                d.child(
                    div()
                        .id("schedule-run-detail")
                        .mt_2()
                        .px_3()
                        .py_2()
                        .border_1()
                        .border_color(hue::zinc(800))
                        .bg(hue::zinc(950).opacity(0.4))
                        .text_size(px(11.))
                        .font_family(mono(cx))
                        .text_color(hue::zinc(300))
                        .whitespace_normal()
                        .child(detail.to_string())
                        .test_support(),
                )
            })
            .test_support()
            .into_any_element()
    }
}

impl Render for ScheduleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .flex()
            .flex_col()
            .size_full()
            .child(ui::page_header("Schedule", div()));
        let Some(data) = &self.data else {
            let state = match &self.load_error {
                Some(message) => div()
                    .id("schedule-error")
                    .child(ui::error_state(
                        format!("Failed to load schedules: {message}"),
                        cx.listener(|this, _, window, cx| this.refresh(window, cx)),
                    ))
                    .test_support()
                    .into_any_element(),
                None => div()
                    .id("schedule-starting")
                    .child(ui::kernel_starting())
                    .test_support()
                    .into_any_element(),
            };
            return page.child(state);
        };
        let now = now(cx);
        let selected = self
            .selected
            .as_deref()
            .and_then(|name| data.schedules.iter().find(|s| s.name == name));
        page.child(kpi_strip(&data.summary)).child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("schedule-scroll")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(self.status_grid(data, now, window, cx))
                        .overflow_y_scrollbar(),
                )
                .when_some(selected, |d, s| d.child(self.drawer(s, cx))),
        )
    }
}
