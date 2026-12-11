//! Windows in most-recently-focused order, and the activation policy that
//! follows them (desktop-gpui.md § Windows and activation): closing the last
//! window keeps the app in the menu bar as an `Accessory`; opening one makes
//! it `Regular` again. [`Mru`] keeps the order.

use super::route::Route;
use super::workspace::{Workspace, new_window_view};
use gpui_kit::{
    ActivationPolicy, AnyWindowHandle, App, AsyncApp, Bounds, Entity, Global, Task,
    TitlebarOptions, WindowBounds, WindowId, WindowOptions, point, px, size,
};

/// Most recently focused first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mru<T>(Vec<T>);

impl<T> Default for Mru<T> {
    fn default() -> Self {
        Mru(Vec::new())
    }
}

impl<T: PartialEq + Clone> Mru<T> {
    pub fn add(&mut self, item: T) {
        self.touch(item);
    }

    pub fn touch(&mut self, item: T) {
        self.0.retain(|i| *i != item);
        self.0.insert(0, item);
    }

    pub fn remove(&mut self, item: &T) {
        self.0.retain(|i| i != item);
    }

    pub fn most_recent(&self) -> Option<&T> {
        self.0.first()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.iter()
    }
}

#[derive(Default)]
struct Windows {
    order: Mru<WindowId>,
    handles: Vec<(AnyWindowHandle, Entity<Workspace>)>,
}

impl Global for Windows {}

fn registry(cx: &mut App) -> &mut Windows {
    cx.default_global::<Windows>()
}

fn options(cx: &App) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("gctrl".into()),
            appears_transparent: false,
            traffic_light_position: Some(point(px(12.), px(12.))),
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1280.), px(820.)),
            cx,
        ))),
        window_min_size: Some(size(px(720.), px(480.))),
        ..Default::default()
    }
}

/// Open a window at `route`, switch to the `Regular` policy and activate.
/// The window opens asynchronously: the task resolves to its handle once it
/// is open and registered, or to `None` when it fails. Detach the task when
/// nothing needs the handle.
pub fn open(route: Route, cx: &mut App) -> Task<Option<AnyWindowHandle>> {
    cx.set_activation_policy(ActivationPolicy::Regular);
    let opened = gpui_kit::open_window(options(cx), cx, move |window, cx| {
        new_window_view(route, window, cx)
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let (handle, ws) = match opened.await {
            Ok(v) => v,
            Err(e) => {
                log::error!("open window: {e}");
                return None;
            }
        };
        cx.update(|cx| {
            let reg = registry(cx);
            reg.order.add(handle.window_id());
            reg.handles.push((handle, ws));
            cx.activate(true);
        });
        Some(handle)
    })
}

/// The most recently focused window and its workspace.
pub fn most_recent(cx: &mut App) -> Option<(AnyWindowHandle, Entity<Workspace>)> {
    let reg = registry(cx);
    let id = *reg.order.most_recent()?;
    reg.handles
        .iter()
        .find(|(h, _)| h.window_id() == id)
        .cloned()
}

pub fn touch(handle: AnyWindowHandle, cx: &mut App) {
    registry(cx).order.touch(handle.window_id());
}

/// Called from `on_window_closed`. Returns true when no window is left.
pub fn closed(id: WindowId, cx: &mut App) -> bool {
    let reg = registry(cx);
    reg.order.remove(&id);
    reg.handles.retain(|(h, _)| h.window_id() != id);
    let none_left = reg.handles.is_empty();
    if none_left {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        // The closed window's views drop at the end of this update; a second
        // later, hand their freed pages back so the menu-bar app stays small.
        cx.spawn(async |cx: &mut AsyncApp| {
            cx.background_executor().timer(RELEASE_AFTER_CLOSE).await;
            release_free_memory();
        })
        .detach();
    }
    none_left
}

const RELEASE_AFTER_CLOSE: std::time::Duration = std::time::Duration::from_secs(1);

unsafe extern "C" {
    fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
}

/// Return every malloc zone's free pages to the system.
pub fn release_free_memory() -> usize {
    // SAFETY: a null zone means all zones; a goal of 0 releases as much as possible.
    unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) }
}

/// Bring the most recent window forward, or open one at `/agents`.
pub fn show_main(cx: &mut App) {
    if let Some((handle, _)) = most_recent(cx) {
        cx.set_activation_policy(ActivationPolicy::Regular);
        cx.activate(true);
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    } else {
        open(Route::Agents, cx).detach();
    }
}

/// Show `route` in the most recently focused window, or a new one.
pub fn route_into_recent(route: Route, cx: &mut App) {
    match most_recent(cx) {
        Some((handle, ws)) => {
            cx.set_activation_policy(ActivationPolicy::Regular);
            cx.activate(true);
            let _ = handle.update(cx, |_, window, cx| {
                window.activate_window();
                ws.update(cx, |ws, cx| ws.navigate(route, window, cx));
            });
        }
        None => open(route, cx).detach(),
    }
}

pub fn count(cx: &mut App) -> usize {
    registry(cx).handles.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn most_recently_focused_is_first() {
        let mut m = Mru::default();
        m.add(1);
        m.add(2);
        assert_eq!(m.most_recent(), Some(&2));
        m.touch(1);
        assert_eq!(m.most_recent(), Some(&1));
        assert_eq!(m.iter().copied().collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn removing_the_front_falls_back_to_the_next() {
        let mut m = Mru::default();
        m.add(1);
        m.add(2);
        m.remove(&2);
        assert_eq!(m.most_recent(), Some(&1));
        m.remove(&1);
        assert!(m.is_empty());
        assert_eq!(m.most_recent(), None);
    }

    #[test]
    fn adding_twice_keeps_one_entry() {
        let mut m = Mru::default();
        m.add(1);
        m.add(1);
        assert_eq!(m.len(), 1);
    }
}
