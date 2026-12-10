//! The agents page's two graph views: **Network** (which runs message or
//! hand off to which) and **Tasks** (one run's goal, steps, tasks,
//! sub-agents, peers, hand-offs and refs). Behavior:
//! `vault/specs/architecture/apps/agent-panel.md` § Board page item 10,
//! § Agent network and § Task graph.
//!
//! - Each view polls its route every 5 s while it is shown; the board's own
//!   poll of `/api/agents` keeps running underneath.
//! - Layouts are cached per graph shape, so node positions hold across
//!   polls until a node or edge appears or goes.
//! - Nodes are absolutely positioned divs in a content area sized to the
//!   layout; edges are painted on a canvas behind them ([`edges`]).

mod captures;
mod edges;
mod geometry;
pub mod layout;
pub mod model;
mod network;
mod tasks;

use super::AgentsView;
use crate::kernel;
use crate::kernel::api::agents::{self, GraphResponse, TasksResponse};
use captures::CaptureState;
pub use captures::THUMB_MAX_H;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderImage, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, div, px,
};
use layout::Layout;
pub use model::Range;
use std::sync::Arc;

/// What the agents page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Board,
    Network,
    Tasks,
}

impl Page {
    pub const ALL: [Page; 3] = [Page::Board, Page::Network, Page::Tasks];

    pub fn label(self) -> &'static str {
        match self {
            Page::Board => "Board",
            Page::Network => "Network",
            Page::Tasks => "Tasks",
        }
    }

    /// The value stored in the prefs file.
    pub fn key(self) -> &'static str {
        match self {
            Page::Board => "board",
            Page::Network => "network",
            Page::Tasks => "tasks",
        }
    }

    pub fn parse(key: &str) -> Option<Page> {
        Page::ALL.into_iter().find(|p| p.key() == key)
    }
}

/// A layout with the shape key it was computed for.
struct Cached {
    shape: Vec<String>,
    layout: Layout,
}

/// Data, errors and layouts of both graph views.
pub struct Graphs {
    pub range: Range,
    net: Option<GraphResponse>,
    net_error: Option<String>,
    net_load: Option<Task<()>>,
    net_layout: Option<Cached>,
    /// The run the Tasks view shows.
    pub selected: Option<String>,
    tasks: Option<TasksResponse>,
    tasks_error: Option<String>,
    tasks_load: Option<Task<()>>,
    tasks_layout: Option<Cached>,
    /// Fetched captures, the strip filter and the viewer of the selected run.
    captures: CaptureState,
    /// Decoded images queued for release from GPUI's sprite atlas.
    to_drop: Vec<Arc<RenderImage>>,
    /// The Tasks view's run filter.
    pub filter: Entity<InputState>,
    _filter_changed: Subscription,
}

impl Graphs {
    pub fn new(window: &mut Window, cx: &mut Context<AgentsView>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter runs"));
        let sub = cx.subscribe(&filter, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            range: Range::default(),
            net: None,
            net_error: None,
            net_load: None,
            net_layout: None,
            selected: None,
            tasks: None,
            tasks_error: None,
            tasks_load: None,
            tasks_layout: None,
            captures: CaptureState::new(),
            to_drop: Vec::new(),
            filter,
            _filter_changed: sub,
        }
    }

    /// Whether the network has loaded data.
    pub fn network_loaded(&self) -> bool {
        self.net.is_some()
    }

    /// The last network load's error, until a load succeeds.
    pub fn network_error(&self) -> Option<&str> {
        self.net_error.as_deref()
    }

    /// The last task graph load's error, until a load succeeds.
    pub fn tasks_error(&self) -> Option<&str> {
        self.tasks_error.as_deref()
    }

    /// Captures fetched, loading or failed for the selected run.
    pub fn cached_captures(&self) -> usize {
        self.captures.cached()
    }

    /// The node the capture strip is limited to.
    pub fn capture_node(&self) -> Option<&str> {
        self.captures.node.as_deref()
    }

    /// The capture the viewer shows.
    pub fn viewing(&self) -> Option<&str> {
        self.captures.viewer.as_deref()
    }

    /// Images waiting to be released from the sprite atlas.
    pub fn queued_drops(&self) -> usize {
        self.to_drop.len()
    }

    /// Full-size capture decodes held.
    pub fn full_captures(&self) -> usize {
        self.captures.full_held()
    }

    /// Pixel height of capture `id`'s thumbnail, once decoded.
    pub fn thumbnail_height(&self, id: &str) -> Option<i32> {
        self.captures.thumbnail_height(id)
    }

    /// Whether the shown run's task graph has loaded.
    pub fn tasks_loaded(&self) -> bool {
        self.tasks.is_some()
    }
}

/// `slot`'s layout when it was computed for `shape`, else the layout
/// `make` returns, which `slot` then keeps.
fn cached(slot: &mut Option<Cached>, shape: Vec<String>, make: impl FnOnce() -> Layout) -> Layout {
    if let Some(c) = slot.as_ref().filter(|c| c.shape == shape) {
        return c.layout.clone();
    }
    let layout = make();
    *slot = Some(Cached {
        shape,
        layout: layout.clone(),
    });
    layout
}

/// The scrollable content area: `children` sit at absolute positions inside
/// a box of the layout's size, which scrolls in both directions.
fn scroll_area(
    id: &'static str,
    layout: &Layout,
    layers: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    div()
        .id(id)
        .size_full()
        .overflow_scroll()
        .child(
            div()
                .relative()
                .flex_none()
                .w(px(layout.width))
                .h(px(layout.height))
                .children(layers),
        )
        .into_any_element()
}

impl AgentsView {
    // ── Loading ──

    /// Fetch the shown graph view's data; the page poll calls it every 5 s.
    /// The board shows nothing from either route, so nothing loads there.
    pub(super) fn poll_graph(&mut self, cx: &mut Context<Self>) {
        match self.page {
            Page::Board => {}
            Page::Network => self.load_network(false, cx),
            Page::Tasks => self.load_tasks(false, cx),
        }
    }

    /// `GET /api/agents/graph`. A poll skips while a request is in flight;
    /// `force` replaces it.
    pub(super) fn load_network(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.graphs.net_load.is_some() && !force {
            return;
        }
        self.graphs.net_load = Some(kernel::run(
            cx,
            agents::graph,
            |this: &mut Self, result, cx| {
                this.graphs.net_load = None;
                match result {
                    Ok(resp) => {
                        this.graphs.net = Some(resp);
                        this.graphs.net_error = None;
                    }
                    Err(e) => this.graphs.net_error = Some(e.message()),
                }
                cx.notify();
            },
        ));
    }

    /// `GET /api/agents/{id}/tasks` for the selected run.
    pub(super) fn load_tasks(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(id) = self.graphs.selected.clone() else {
            return;
        };
        if self.graphs.tasks_load.is_some() && !force {
            return;
        }
        let call_id = id.clone();
        self.graphs.tasks_load = Some(kernel::run(
            cx,
            move |k| agents::tasks(k, &call_id),
            move |this: &mut Self, result, cx| {
                // A selection that moved on owns the state now.
                if this.graphs.selected.as_deref() != Some(id.as_str()) {
                    return;
                }
                this.graphs.tasks_load = None;
                match result {
                    Ok(resp) => {
                        this.graphs.tasks = Some(resp);
                        this.graphs.tasks_error = None;
                    }
                    // The last good graph stays until the selection changes.
                    Err(e) => this.graphs.tasks_error = Some(e.message()),
                }
                cx.notify();
            },
        ));
    }

    // ── Page and selection ──

    /// Switch the page, store the choice and load the new page's data.
    pub fn set_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        if self.page == Page::Tasks {
            // Full-size decodes live only while the viewer is on screen.
            self.graphs.captures.viewer = None;
            self.release_full_images();
        }
        self.page = page;
        self.save_prefs();
        match page {
            Page::Board => {}
            Page::Network => self.load_network(true, cx),
            Page::Tasks => {
                if self.graphs.selected.is_some() {
                    self.load_tasks(true, cx);
                } else {
                    // Selecting the first run loads its graph.
                    self.ensure_task_selection(cx);
                }
                // The list's ↑ and ↓ read the filter input's key events.
                let filter = self.graphs.filter.clone();
                filter.update(cx, |input, cx| input.focus(window, cx));
            }
        }
        cx.notify();
    }

    pub fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        self.graphs.range = range;
        cx.notify();
    }

    /// Select `id` and drop the last run's graph. False when `id` was
    /// already selected.
    fn set_selected(&mut self, id: &str) -> bool {
        if self.graphs.selected.as_deref() == Some(id) {
            return false;
        }
        self.graphs.selected = Some(id.to_string());
        self.graphs.tasks = None;
        self.graphs.tasks_error = None;
        self.graphs.tasks_layout = None;
        // Another run's captures replace the cache.
        self.release_captures();
        self.graphs.captures = CaptureState::new();
        true
    }

    /// The Tasks view shows `id`'s task graph.
    pub fn select_task_run(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.set_selected(id) {
            self.load_tasks(true, cx);
            cx.notify();
        }
    }

    /// The pane's **Task graph** button: the Tasks view on `id`.
    pub fn show_task_graph(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Tasks {
            self.select_task_run(id, cx);
        } else {
            // The page switch loads the graph.
            self.set_selected(id);
            self.set_page(Page::Tasks, window, cx);
        }
    }

    /// The Tasks view selects its first run until one is chosen.
    pub(super) fn ensure_task_selection(&mut self, cx: &mut Context<Self>) {
        if self.page != Page::Tasks || self.graphs.selected.is_some() {
            return;
        }
        let first = self.data.as_ref().and_then(|d| {
            model::task_runs(&d.runs, &self.graphs.filter.read(cx).value())
                .first()
                .map(|r| r.id.clone())
        });
        if let Some(id) = first {
            self.select_task_run(&id, cx);
        }
    }

    /// Key handler of the Tasks view's filter: ↑ and ↓ move the selection.
    pub(super) fn on_task_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let step = match key {
            "down" => 1,
            "up" => -1,
            _ => return false,
        };
        let next = self.data.as_ref().and_then(|d| {
            let shown = model::task_runs(&d.runs, &self.graphs.filter.read(cx).value());
            let ids: Vec<&str> = shown.iter().map(|r| r.id.as_str()).collect();
            model::move_selection(&ids, self.graphs.selected.as_deref(), step)
        });
        if let Some(id) = next {
            self.select_task_run(&id, cx);
        }
        true
    }

    /// The page body of a graph view.
    pub(super) fn render_graph_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        match self.page {
            Page::Tasks => self.render_tasks(cx),
            _ => self.render_network(cx),
        }
    }
}
