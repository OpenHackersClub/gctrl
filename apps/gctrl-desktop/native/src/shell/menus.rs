//! Application and dock menus, and their key bindings. `File → New Window`
//! (`⌘N`) opens a window at the current route; `⌘1`–`⌘6` switch pages.

use super::{route::Route, windows};
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{App, KeyBinding, Menu, MenuItem, OsAction};

gpui_kit::actions!(
    gctrl,
    [
        Quit,
        NewWindow,
        CloseWindow,
        Minimize,
        GoBoard,
        GoAgents,
        GoNewAgent,
        GoAnalytics,
        GoSchedule,
        GoSettings,
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-n", NewWindow, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-1", GoBoard, Some("Workspace")),
        KeyBinding::new("cmd-2", GoAnalytics, Some("Workspace")),
        KeyBinding::new("cmd-3", GoAgents, Some("Workspace")),
        KeyBinding::new("cmd-4", GoNewAgent, Some("Workspace")),
        KeyBinding::new("cmd-5", GoSchedule, Some("Workspace")),
        KeyBinding::new("cmd-6", GoSettings, Some("Workspace")),
    ]);

    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &NewWindow, cx| {
        let route = windows::most_recent(cx)
            .map(|(_, ws)| ws.read(cx).route().clone())
            .unwrap_or(Route::Agents);
        windows::open(route, cx).detach();
    });
    cx.on_action(|_: &CloseWindow, cx| {
        if let Some(w) = cx.active_window() {
            let _ = w.update(cx, |_, window, _| window.remove_window());
        }
    });
    cx.on_action(|_: &Minimize, cx| {
        if let Some(w) = cx.active_window() {
            let _ = w.update(cx, |_, window, _| window.minimize_window());
        }
    });

    cx.set_menus([
        Menu {
            name: "gctrl".into(),
            items: vec![MenuItem::action("Quit gctrl", Quit)],
            disabled: false,
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Window", NewWindow),
                MenuItem::separator(),
                MenuItem::action("Close Window", CloseWindow),
            ],
            disabled: false,
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Board", GoBoard),
                MenuItem::action("Analytics", GoAnalytics),
                MenuItem::action("Agents", GoAgents),
                MenuItem::action("New Agent", GoNewAgent),
                MenuItem::action("Schedule", GoSchedule),
                MenuItem::action("Settings", GoSettings),
            ],
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![MenuItem::action("Minimize", Minimize)],
            disabled: false,
        },
    ]);
    cx.set_dock_menu(vec![MenuItem::action("New Window", NewWindow)]);
}
