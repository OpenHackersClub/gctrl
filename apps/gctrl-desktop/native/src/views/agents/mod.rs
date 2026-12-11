//! Agents board (`/agents`): every coding-agent run on this machine (Claude
//! Code, Codex, Hermes, Pi) as project lanes × state columns. Ports the SPA's
//! `AgentsPage`, `AgentRunCard`, `LaneLinks`, `ProjectFilter`,
//! `AgentDetailPane` and `GatherDialog`. Behavior:
//! `vault/specs/architecture/apps/agent-panel.md` § Board page.
//!
//! - A click on a card opens the session-map pane at the right edge; the
//!   card's **iTerm2 ↗** button and the pane's terminal button call
//!   `agents.open`.
//! - **Select** switches to select mode, where a click toggles a card and
//!   **Gather N into a Space…** opens the gather dialog.
//! - The board polls `GET /api/agents` and the pending inbox requests every
//!   5 s, and keeps its last good data when a poll fails.
//! - **Board · Network · Tasks** switches the page between the board and the
//!   two graph views ([`graph`]); the choice persists with the hidden
//!   projects.
//! - **Search**, ⌘K, ⌘F, or typing on the board opens the session search
//!   ([`search`]).

mod board;
mod filter;
mod gather;
pub mod graph;
pub mod lanes;
pub mod list;
mod pane;
pub mod search;

#[cfg(feature = "bench")]
pub mod bench;

#[cfg(test)]
mod tests;

use crate::kernel::api::agents::{self, AgentRun, AgentRunsResponse, InboxMessage};
use crate::kernel::{self, KernelError};
use crate::shell::{Nav, toast};
use chrono::{DateTime, Utc};
use filter::ProjectFilter;
use gather::GatherDialog;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Focusable, ListAlignment,
    ListState, ParentElement as _, Render, SharedString, Task, UniformListScrollHandle, WeakEntity,
    Window, px,
};
use graph::{Graphs, Page};
use lanes::{
    GatherStage, Lane, ProjectOption, Toast, ToastKind, build_lanes, gather_error_message,
    gather_result_message, needs_you_session_ids, open_error_message, open_result_message,
    project_options,
};
use list::{Layout, ListTab, Sort};
use pane::Pane;
use search::SessionSearch;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

/// Poll interval for `/api/agents` (agent-panel.md § Board page).
pub const POLL_EVERY: Duration = Duration::from_secs(5);
/// After a Space switch, the gather waits for the transition to finish so
/// the new window opens on the target Space.
pub const SPACE_SETTLE: Duration = Duration::from_millis(600);
/// A lane with more runs than this renders its columns as `uniform_list`s.
pub const VIRTUAL_LANE_RUNS: usize = 200;
/// Hidden projects persist here, in the app's state directory. A new project
/// shows by default.
const PREFS_FILE: &str = "agents-board.json";

/// The view's stored preferences: the SPA's `gctrl.agents.hiddenProjects`
/// the page (`"board"`, `"network"` or `"tasks"`) and the board layout
/// (`"kanban"` or `"list"`).
#[derive(Debug, Default, Serialize, Deserialize)]
struct Prefs {
    #[serde(default, rename = "hiddenProjects")]
    hidden_projects: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layout: Option<String>,
}

fn prefs_path() -> Option<PathBuf> {
    if cfg!(test) {
        None
    } else {
        Some(crate::app::user_data_dir().join(PREFS_FILE))
    }
}

fn load_prefs(path: Option<&PathBuf>) -> Prefs {
    path.and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Prefs>(&b).ok())
        .unwrap_or_default()
}

/// What the board area shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardStatus {
    /// No answer yet from the kernel.
    Starting,
    /// No data, and the last request failed.
    Error(String),
    /// Data, but no lane to show.
    Empty(String),
    /// Data with this many visible lanes.
    Lanes(usize),
}

pub struct AgentsView {
    _nav: Nav,
    focus: FocusHandle,
    window: AnyWindowHandle,
    page: Page,
    graphs: Graphs,
    layout: Layout,
    list_tab: ListTab,
    list_sort: Sort,
    /// The list row the keyboard selection is on.
    list_selected: Option<String>,
    list_scroll: UniformListScrollHandle,
    include_headless: bool,
    include_stale: bool,
    show_done: bool,
    /// Lanes the operator toggled away from their default (live ⇒ open).
    toggled_lanes: HashSet<String>,
    /// Lanes whose links line is expanded.
    links_open: HashSet<String>,
    opening: Option<String>,
    selecting: bool,
    /// Selected run ids, in selection order.
    selected: Vec<String>,
    gathering: bool,
    inspected: Option<String>,
    pane: Option<Pane>,
    data: Option<AgentRunsResponse>,
    messages: Vec<InboxMessage>,
    needs_you: HashSet<String>,
    lanes: Vec<Lane>,
    projects: Vec<ProjectOption>,
    hidden: HashSet<String>,
    error: Option<KernelError>,
    prefs: Option<PathBuf>,
    /// Minute of the last render, so relative times refresh even when a
    /// poll brings no change.
    rendered_minute: i64,
    filter: Entity<ProjectFilter>,
    gather_dialog: Option<WeakEntity<GatherDialog>>,
    search: Option<WeakEntity<SessionSearch>>,
    last_toast: Option<Toast>,
    load: Option<Task<()>>,
    /// The shown lanes as a lazily measured list: only lanes in view are
    /// laid out, so a large board paints its first frame quickly.
    lane_list: ListState,
    /// The time the current frame renders at.
    now: DateTime<Utc>,
    _poll: Task<()>,
}

impl AgentsView {
    pub fn new(nav: Nav, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let prefs = prefs_path();
        let stored = load_prefs(prefs.as_ref());
        let page = stored
            .view
            .as_deref()
            .and_then(Page::parse)
            .unwrap_or_default();
        let layout = stored
            .layout
            .as_deref()
            .and_then(Layout::parse)
            .unwrap_or_default();
        let hidden = stored.hidden_projects.into_iter().collect();
        let board = cx.weak_entity();
        let filter = cx.new(|cx| ProjectFilter::new(board, window, cx));
        let mut view = Self {
            _nav: nav,
            focus: cx.focus_handle(),
            window: window.window_handle(),
            page,
            graphs: Graphs::new(window, cx),
            layout,
            list_tab: ListTab::default(),
            list_sort: Sort::default(),
            list_selected: None,
            list_scroll: UniformListScrollHandle::new(),
            include_headless: false,
            include_stale: false,
            show_done: false,
            toggled_lanes: HashSet::new(),
            links_open: HashSet::new(),
            opening: None,
            selecting: false,
            selected: Vec::new(),
            gathering: false,
            inspected: None,
            pane: None,
            data: None,
            messages: Vec::new(),
            needs_you: HashSet::new(),
            lanes: Vec::new(),
            projects: Vec::new(),
            hidden,
            error: None,
            prefs,
            rendered_minute: 0,
            filter,
            gather_dialog: None,
            search: None,
            last_toast: None,
            load: None,
            lane_list: ListState::new(0, ListAlignment::Top, px(600.)),
            now: Utc::now(),
            _poll: Task::ready(()),
        };
        // Focus the board, so ⌘K and type-to-search reach it.
        window.focus(&view.focus, cx);
        // The first load starts with the view, so the poll's immediate first
        // tick has nothing to do.
        view.reload(false, cx);
        view.poll_graph(cx);
        let first = std::cell::Cell::new(true);
        view._poll = kernel::poll(cx, POLL_EVERY, move |this: &mut Self, cx| {
            if !first.replace(false) {
                this.reload(false, cx);
                this.poll_graph(cx);
            }
        });
        view
    }

    // ── Loading ──

    /// Fetch the runs and the pending inbox requests. A poll skips while a
    /// load is in flight (a cold index takes up to 30 s); `force` replaces
    /// it, for a filter change or after an action.
    fn reload(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.load.is_some() && !force {
            return;
        }
        let (headless, stale) = (self.include_headless, self.include_stale);
        self.load = Some(kernel::run(
            cx,
            move |k| {
                let runs = agents::list(k, headless, stale)?;
                // The inbox is optional context; its absence only empties Needs you.
                let pending = agents::pending_requests(k).unwrap_or_default();
                Ok((runs, pending))
            },
            |this, result, cx| {
                this.load = None;
                match result {
                    Ok((runs, pending)) => this.loaded(runs, pending, cx),
                    Err(e) => this.failed(e, cx),
                }
            },
        ));
    }

    fn loaded(
        &mut self,
        runs: AgentRunsResponse,
        pending: Vec<InboxMessage>,
        cx: &mut Context<Self>,
    ) {
        let recovered = self.error.take().is_some();
        let changed = self.data.as_ref().is_none_or(|d| {
            d.runs != runs.runs || d.hidden != runs.hidden || d.gather_queue != runs.gather_queue
        }) || self.messages != pending;
        self.data = Some(runs);
        self.messages = pending;
        if changed {
            self.rebuild(Utc::now());
        }
        self.refresh_pane(cx);
        self.ensure_task_selection(cx);
        if changed || recovered || minute(Utc::now()) != self.rendered_minute {
            cx.notify();
        }
    }

    fn failed(&mut self, e: KernelError, cx: &mut Context<Self>) {
        // One toast per outage; the toolbar keeps saying the data is stale.
        if self.error.is_none() {
            self.toast_detached(Toast::error(e.message()), cx);
        }
        self.error = Some(e);
        cx.notify();
    }

    /// Recompute Needs you, lanes and project options from the last data.
    fn rebuild(&mut self, now: DateTime<Utc>) {
        let runs = self.data.as_ref().map_or(&[][..], |d| &d.runs[..]);
        self.needs_you = needs_you_session_ids(&self.messages, now);
        self.lanes = build_lanes(runs, &self.needs_you);
        self.projects = project_options(&self.lanes);
    }

    pub fn status(&self) -> BoardStatus {
        let unreachable = self
            .error
            .as_ref()
            .map(|e| format!("Cannot reach /api/agents: {}", e.message()));
        if self.data.is_none() {
            return unreachable.map_or(BoardStatus::Starting, BoardStatus::Error);
        }
        let shown = self.visible_lanes().count();
        if shown > 0 {
            BoardStatus::Lanes(shown)
        } else if let Some(text) = unreachable {
            BoardStatus::Empty(text)
        } else if !self.hidden.is_empty() && !self.lanes.is_empty() {
            BoardStatus::Empty(
                "Every project with runs is hidden — open Projects to show some.".into(),
            )
        } else {
            BoardStatus::Empty("No runs match the filters.".into())
        }
    }

    fn visible_lanes(&self) -> impl Iterator<Item = &Lane> {
        self.lanes
            .iter()
            .filter(|l| !self.hidden.contains(&l.project_key))
    }

    /// Column counts over the shown projects.
    fn totals(&self) -> lanes::Counts {
        let mut t = [0; 5];
        for lane in self.visible_lanes() {
            for (i, n) in lane.counts.iter().enumerate() {
                t[i] += n;
            }
        }
        t
    }

    /// A run from the list, else the pane's own copy: a run the search
    /// found among the stale and headless runs the board does not list.
    fn run(&self, id: &str) -> Option<&AgentRun> {
        self.data
            .as_ref()
            .and_then(|d| d.runs.iter().find(|r| r.id == id))
            .or_else(|| {
                self.pane
                    .as_ref()
                    .filter(|p| p.run_id == id)
                    .and_then(|p| p.run.as_ref())
            })
    }

    fn lane_expanded(&self, lane: &Lane) -> bool {
        lane.live != self.toggled_lanes.contains(&lane.project_key)
    }

    // ── Filters ──

    pub fn set_include_headless(&mut self, on: bool, cx: &mut Context<Self>) {
        self.include_headless = on;
        self.reload(true, cx);
        cx.notify();
    }

    pub fn set_include_stale(&mut self, on: bool, cx: &mut Context<Self>) {
        self.include_stale = on;
        self.reload(true, cx);
        cx.notify();
    }

    /// Replace the hidden projects and store them.
    pub fn set_hidden(&mut self, hidden: HashSet<String>, cx: &mut Context<Self>) {
        self.hidden = hidden;
        self.save_prefs();
        cx.notify();
    }

    /// Store the hidden projects, the page and the layout.
    fn save_prefs(&self) {
        let Some(path) = &self.prefs else { return };
        let mut hidden_projects: Vec<String> = self.hidden.iter().cloned().collect();
        hidden_projects.sort();
        let prefs = Prefs {
            hidden_projects,
            view: Some(self.page.key().to_string()),
            layout: Some(self.layout.key().to_string()),
        };
        let write = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| {
                std::fs::write(path, serde_json::to_vec_pretty(&prefs).unwrap_or_default())
            });
        if let Err(e) = write {
            log::warn!("agents board: could not store preferences: {e}");
        }
    }

    fn toggle_lane(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.toggled_lanes.remove(key) {
            self.toggled_lanes.insert(key.to_string());
        }
        cx.notify();
    }

    fn toggle_links(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.links_open.remove(key) {
            self.links_open.insert(key.to_string());
        }
        cx.notify();
    }

    // ── Open ──

    /// `POST /api/agents/{id}/open`, then a toast with the result.
    pub fn open_run(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.opening = Some(id.to_string());
        let call_id = id.to_string();
        kernel::run_in(
            window,
            cx,
            move |k| agents::open(k, &call_id),
            |this, result, window, cx| {
                match result {
                    Ok(r) => {
                        this.toast(open_result_message(&r), window, cx);
                        this.reload(true, cx);
                    }
                    Err(e) => this.toast(Toast::error(open_error_message(&e)), window, cx),
                }
                this.opening = None;
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    // ── Session-map pane ──

    /// Show `id` in the pane, or close the pane when it already shows it.
    pub fn inspect(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspected.as_deref() == Some(id) {
            self.close_pane(cx);
            return;
        }
        self.show(id, window, cx);
    }

    /// Show `id` in the pane; a pane that already shows it stays open.
    pub fn show(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspected.as_deref() == Some(id) {
            return;
        }
        self.inspected = Some(id.to_string());
        // A new pane resets the map and approval state of the last run.
        self.pane = Some(Pane::new(id.to_string()));
        self.fetch_pane(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Show `run` in the pane, without closing it when it already shows it.
    pub fn show_run(&mut self, run: AgentRun, window: &mut Window, cx: &mut Context<Self>) {
        self.show(&run.id, window, cx);
        if let Some(p) = self.pane.as_mut() {
            p.run = Some(run);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn close_pane(&mut self, cx: &mut Context<Self>) {
        self.inspected = None;
        self.pane = None;
        cx.notify();
    }

    /// Re-read the shown run's map on every list poll.
    fn refresh_pane(&mut self, cx: &mut Context<Self>) {
        if self.pane.as_ref().is_some_and(|p| p.load.is_none()) {
            self.fetch_pane(cx);
        }
    }

    fn fetch_pane(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.pane.as_ref().map(|p| p.run_id.clone()) else {
            return;
        };
        let call_id = id.clone();
        let task = kernel::run(
            cx,
            move |k| agents::get(k, &call_id),
            move |this, result, cx| {
                if let Some(p) = this.pane.as_mut().filter(|p| p.run_id == id) {
                    p.load = None;
                    match result {
                        Ok(mut run) => {
                            p.map = run.map.take();
                            p.run = Some(run);
                            p.error = None;
                        }
                        Err(e) => p.error = Some(e.message()),
                    }
                    cx.notify();
                }
            },
        );
        if let Some(p) = self.pane.as_mut() {
            p.load = Some(task);
        }
    }

    // ── Select and gather ──

    pub fn set_selecting(&mut self, on: bool, cx: &mut Context<Self>) {
        self.selecting = on;
        if !on {
            self.selected.clear();
        }
        cx.notify();
    }

    pub fn toggle_selected(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.selected.iter().position(|s| s == id) {
            Some(i) => {
                self.selected.remove(i);
            }
            None => self.selected.push(id.to_string()),
        }
        cx.notify();
    }

    /// Selected runs in list order, as the SPA passes them to the dialog.
    fn selected_runs(&self) -> Vec<AgentRun> {
        self.data
            .as_ref()
            .map(|d| {
                d.runs
                    .iter()
                    .filter(|r| self.selected.contains(&r.id))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Open the gather dialog for the selected runs.
    pub fn open_gather(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            return;
        }
        let runs = self.selected_runs();
        let n = runs.len();
        let title: SharedString = format!(
            "Gather {n} {} into one window",
            if n == 1 { "run" } else { "runs" }
        )
        .into();
        let board = cx.weak_entity();
        let dialog = cx.new(|cx| GatherDialog::new(board, runs, cx));
        self.gather_dialog = Some(dialog.downgrade());
        window.open_dialog(cx, move |d, _, _| {
            d.title(title.clone()).w(px(448.)).child(dialog.clone())
        });
    }

    /// Switch to `space` (None stays on the current Space), then gather the
    /// selected runs.
    pub fn gather(
        &mut self,
        space: Option<i64>,
        close_old: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.gathering {
            return;
        }
        self.gathering = true;
        cx.notify();
        let Some(space) = space else {
            self.start_gather(close_old, window, cx);
            return;
        };
        kernel::run_in(
            window,
            cx,
            move |k| agents::switch_space(k, space),
            move |this, result, window, cx| match result {
                Err(e) => {
                    this.gathering = false;
                    this.toast(
                        Toast::error(gather_error_message(&e, GatherStage::Switch)),
                        window,
                        cx,
                    );
                    cx.notify();
                }
                Ok(()) => {
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(SPACE_SETTLE).await;
                        this.update_in(cx, |this, window, cx| {
                            this.start_gather(close_old, window, cx)
                        })
                        .ok();
                    })
                    .detach();
                }
            },
        )
        .detach();
    }

    fn start_gather(&mut self, close_old: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selected.clone();
        kernel::run_in(
            window,
            cx,
            move |k| agents::gather(k, &ids, close_old),
            |this, result, window, cx| {
                this.gathering = false;
                match result {
                    Ok(r) => {
                        this.toast(gather_result_message(&r), window, cx);
                        this.selecting = false;
                        this.selected.clear();
                        window.close_dialog(cx);
                        this.gather_dialog = None;
                        this.reload(true, cx);
                    }
                    Err(e) => this.toast(
                        Toast::error(gather_error_message(&e, GatherStage::Gather)),
                        window,
                        cx,
                    ),
                }
                cx.notify();
            },
        )
        .detach();
    }

    // ── Search ──

    /// Open the session search, with `typed` as the query. The board's runs
    /// show at once; the stale and headless ones follow from the kernel.
    pub fn open_search(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let runs = self
            .data
            .as_ref()
            .map(|d| d.runs.clone())
            .unwrap_or_default();
        let complete = self.include_headless && self.include_stale;
        let needs_you = self.needs_you.clone();
        let board = cx.weak_entity();
        let search =
            cx.new(|cx| SessionSearch::new(board, runs, needs_you, complete, typed, window, cx));
        self.search = Some(search.downgrade());
        let content = search.clone();
        window.open_dialog(cx, move |d, _, _| {
            // Enter belongs to the search field: the dialog's OK stays open,
            // and the search closes the dialog itself.
            d.w(px(680.))
                .margin_top(px(72.))
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(content.clone())
        });
        search.update(cx, |s, cx| s.focus(window, cx));
    }

    // ── Toasts ──

    fn toast(&mut self, t: Toast, window: &mut Window, cx: &mut App) {
        match t.kind {
            ToastKind::Success => toast::success(window, cx, t.message.clone()),
            ToastKind::Error => toast::error(window, cx, t.message.clone()),
        }
        self.last_toast = Some(t);
    }

    /// A toast from a callback that holds no window (the poll).
    fn toast_detached(&mut self, t: Toast, cx: &mut App) {
        let shown = t.clone();
        self.window
            .update(cx, |_, window, cx| match shown.kind {
                ToastKind::Success => toast::success(window, cx, shown.message),
                ToastKind::Error => toast::error(window, cx, shown.message),
            })
            .ok();
        self.last_toast = Some(t);
    }
}

fn minute(t: DateTime<Utc>) -> i64 {
    t.timestamp() / 60
}

impl Focusable for AgentsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AgentsView {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        let now = Utc::now();
        self.rendered_minute = minute(now);
        self.now = now;
        // Lane heights follow every state change that renders this view.
        let lanes = self.visible_lanes().count();
        if lanes != self.lane_list.item_count() {
            self.lane_list.reset(lanes);
        } else {
            self.lane_list.remeasure_items(0..lanes);
        }
        self.flush_dropped_images(window);
        #[cfg(feature = "bench")]
        bench::on_render(self, window, cx);
        self.render_page(now, window, cx)
    }
}
