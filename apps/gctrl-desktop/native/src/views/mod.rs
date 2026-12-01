//! One view per route (gctrl-desktop-gpui.md § Views). Each module ports the
//! SPA page named in desktop-gpui.md § Views and keeps its kernel calls in
//! `kernel::api::<area>`.

pub mod agents;
pub mod analytics;
pub mod gantt;
pub mod issues;
pub mod new_agent;
pub mod schedule;
pub mod settings;

use crate::shell::{BoardView, Nav, Route};
use gpui_kit::{AnyView, App, AppContext as _, Window};

pub fn build(route: &Route, nav: Nav, window: &mut Window, cx: &mut App) -> AnyView {
    match route.clone() {
        Route::Board {
            project,
            view: BoardView::Kanban,
        } => cx
            .new(|cx| issues::IssueBoard::new(project, nav, window, cx))
            .into(),
        Route::Board {
            project,
            view: BoardView::Gantt,
        } => cx
            .new(|cx| gantt::GanttView::new(project, nav, window, cx))
            .into(),
        Route::Agents => cx.new(|cx| agents::AgentsView::new(nav, window, cx)).into(),
        Route::NewAgent => cx
            .new(|cx| new_agent::NewAgentView::new(nav, window, cx))
            .into(),
        Route::Analytics { tab, session_id } => cx
            .new(|cx| analytics::AnalyticsView::new(tab, session_id, nav, window, cx))
            .into(),
        Route::Schedule { name, run_id } => cx
            .new(|cx| schedule::ScheduleView::new(name, run_id, nav, window, cx))
            .into(),
        Route::Settings => cx
            .new(|cx| settings::SettingsView::new(nav, window, cx))
            .into(),
    }
}
