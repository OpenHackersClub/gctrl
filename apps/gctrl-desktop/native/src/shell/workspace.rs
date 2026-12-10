//! One window: the sidebar and the page for its route. Every window holds
//! one route (desktop-gpui.md § Routes).

use super::menus::{GoAgents, GoAnalytics, GoBoard, GoNewAgent, GoSchedule, GoSettings};
use super::route::{Page, Route};
use super::windows;
use crate::ui::hue;
use crate::views;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon, Selectable as _};
use gpui_kit::{
    AnyView, App, AppContext as _, Context, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Subscription, WeakEntity, Window, div,
    px,
};

/// What a page uses to move its window to another route.
#[derive(Clone)]
pub struct Nav(WeakEntity<Workspace>);

impl Nav {
    /// Show `path` in this window.
    pub fn go(&self, path: &str, window: &mut Window, cx: &mut App) {
        if let Some(ws) = self.0.upgrade() {
            let route = Route::parse(path);
            ws.update(cx, |ws, cx| ws.navigate(route, window, cx));
        }
    }

    /// Record `path` as the window's route without rebuilding the page, for
    /// a page that changed its own sub-route (a tab, a selected row).
    pub fn set_route(&self, path: &str, window: &mut Window, cx: &mut App) {
        if let Some(ws) = self.0.upgrade() {
            let route = Route::parse(path);
            ws.update(cx, |ws, cx| ws.record(route, window, cx));
        }
    }

    /// Open `path` in a new window.
    pub fn open_window(&self, path: &str, cx: &mut App) {
        windows::open(Route::parse(path), cx).detach();
    }

    /// A handle that goes nowhere, for tests that render a page alone.
    pub fn detached() -> Self {
        Nav(WeakEntity::new_invalid())
    }
}

pub struct Workspace {
    route: Route,
    page: AnyView,
    focus: FocusHandle,
    _activation: Subscription,
}

const NAV: [(Page, &str, IconName, &str); 6] = [
    (Page::Board, "/", IconName::Kanban, "Board"),
    (
        Page::Analytics,
        "/analytics",
        IconName::ChartColumn,
        "Analytics",
    ),
    (Page::Agents, "/agents", IconName::Bot, "Agents"),
    (
        Page::NewAgent,
        "/agents/new",
        IconName::SquarePen,
        "New agent",
    ),
    (
        Page::Schedule,
        "/schedule",
        IconName::CalendarClock,
        "Schedule",
    ),
    (
        Page::Settings,
        "/settings/macos-spaces",
        IconName::Settings,
        "Settings",
    ),
];

impl Workspace {
    pub fn new(route: Route, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let nav = Nav(cx.weak_entity());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // After the workspace takes focus, so a page that focuses itself
        // (the agents board) keeps it.
        let page = views::build(&route, nav, window, cx);
        window.set_window_title(&format!("gctrl — {}", route.title()));
        let activation = cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                windows::touch(window.window_handle(), cx);
            }
        });
        Self {
            route,
            page,
            focus,
            _activation: activation,
        }
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    pub fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if route == self.route {
            return;
        }
        let nav = Nav(cx.weak_entity());
        self.page = views::build(&route, nav, window, cx);
        self.record(route, window, cx);
    }

    fn record(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        window.set_window_title(&format!("gctrl — {}", route.title()));
        self.route = route;
        cx.notify();
    }

    fn go(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::parse(path), window, cx);
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.route.page();
        let mut col = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .py_4()
            .w(px(56.))
            .h_full()
            .flex_shrink_0()
            .bg(hue::zinc(950))
            .border_r_1()
            .border_color(hue::zinc(800));
        for (page, path, icon, label) in NAV {
            let active = page == current;
            col = col.child(
                Button::new(label)
                    .ghost()
                    .icon(Icon::new(icon).text_color(if active {
                        hue::emerald()
                    } else {
                        hue::zinc(500)
                    }))
                    .selected(active)
                    .tooltip(label)
                    .on_click(cx.listener(move |ws, _, window, cx| ws.go(path, window, cx))),
            );
        }
        col
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(|ws, _: &GoBoard, w, cx| ws.go("/", w, cx)))
            .on_action(cx.listener(|ws, _: &GoAgents, w, cx| ws.go("/agents", w, cx)))
            .on_action(cx.listener(|ws, _: &GoNewAgent, w, cx| ws.go("/agents/new", w, cx)))
            .on_action(cx.listener(|ws, _: &GoAnalytics, w, cx| ws.go("/analytics", w, cx)))
            .on_action(cx.listener(|ws, _: &GoSchedule, w, cx| ws.go("/schedule", w, cx)))
            .on_action(
                cx.listener(|ws, _: &GoSettings, w, cx| ws.go("/settings/macos-spaces", w, cx)),
            )
            .flex()
            .size_full()
            .bg(hue::zinc(950))
            .text_color(hue::zinc(200))
            .child(self.sidebar(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.page.clone()),
            )
    }
}

/// Open a window showing `route`.
pub fn new_window_view(
    route: Route,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::Entity<Workspace> {
    cx.new(|cx| Workspace::new(route, window, cx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::fake::FakeKernel;
    use crate::testing;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use std::sync::Arc;

    #[gpui_kit::test]
    fn sidebar_buttons_switch_the_route(cx: &mut TestAppContext) {
        testing::init(cx, Arc::new(FakeKernel::new()));
        let (window, ws) =
            testing::open_view(cx, |window, cx| Workspace::new(Route::Agents, window, cx));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            ws.update(cx, |ws, cx| ws.go("/schedule", window, cx));
        })
        .unwrap();
        cx.update(|cx| {
            assert_eq!(
                ws.read(cx).route(),
                &Route::Schedule {
                    name: None,
                    run_id: None
                }
            );
        });
    }
}
