//! Helpers for `#[gpui_kit::test]` view tests: a window with the app's
//! theme and a `FakeKernel` installed as the kernel.

use crate::kernel::{Kernel, fake::FakeKernel};
use gpui_kit::base::Root;
use gpui_kit::{
    App, AppContext as _, Bounds, Entity, Point, Render, TestAppContext, Window, WindowBounds,
    WindowHandle, WindowOptions, px, size,
};
use std::sync::Arc;

/// Initialize components, theme and menus' actions, and install `fake`.
pub fn init(cx: &mut TestAppContext, fake: Arc<FakeKernel>) {
    cx.update(|cx| {
        crate::ui::preinit(cx);
        gpui_kit::init(cx);
        crate::ui::init(cx);
        Kernel::install(fake, cx);
    });
}

/// Open a 1280×820 test window whose content `build` returns.
pub fn open<V: Render>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> (WindowHandle<Root>, Entity<V>) {
    cx.update(|cx| {
        let (window, content) = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(1280.), px(820.)),
                })),
                ..Default::default()
            },
            cx,
            build,
        )
        .expect("open test window");
        (window.downcast::<Root>().expect("Base Root"), content)
    })
}

/// `open` for a view built with `cx.new`.
pub fn open_view<V: Render + 'static>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut gpui_kit::Context<V>) -> V + 'static,
) -> (WindowHandle<Root>, Entity<V>) {
    open(cx, |window, cx| cx.new(|cx| build(window, cx)))
}
