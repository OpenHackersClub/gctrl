//! The app's only path to kernel state: HTTP JSON and SSE on loopback.
//! Invariant 1 of gctrl-desktop-gpui.md: no DuckDB or SQLite access, no
//! kernel crates.

pub mod api;
pub mod auth;
pub mod client;
pub mod fake;
pub mod sidecar;
pub mod sse;

pub use client::{
    HttpKernel, KernelClient, KernelError, KernelExt, KernelResult, Method, Request, encode,
};

use gpui_kit::{App, AsyncApp, Context, Global, Task, Window};
use std::sync::Arc;
use std::time::Duration;

/// The kernel every view talks to. Tests replace it with a `FakeKernel`.
#[derive(Clone)]
pub struct Kernel(pub Arc<dyn KernelClient>);

impl Global for Kernel {}

impl Kernel {
    pub fn install(client: Arc<dyn KernelClient>, cx: &mut App) {
        cx.set_global(Kernel(client));
    }
}

pub fn client(cx: &App) -> Arc<dyn KernelClient> {
    cx.global::<Kernel>().0.clone()
}

/// Run `call` on the background executor and hand its result to `done` on
/// the foreground executor. Dropping the returned task cancels delivery.
pub fn run<E, R>(
    cx: &mut Context<E>,
    call: impl FnOnce(&dyn KernelClient) -> KernelResult<R> + Send + 'static,
    done: impl FnOnce(&mut E, KernelResult<R>, &mut Context<E>) + 'static,
) -> Task<()>
where
    E: 'static,
    R: Send + 'static,
{
    let k = client(cx);
    let bg = cx.background_executor().spawn(async move { call(&*k) });
    cx.spawn(async move |this, cx: &mut AsyncApp| {
        let result = bg.await;
        this.update(cx, |this, cx| done(this, result, cx)).ok();
    })
}

/// [`run`] with the window, for results that open dialogs or toasts.
pub fn run_in<E, R>(
    window: &Window,
    cx: &mut Context<E>,
    call: impl FnOnce(&dyn KernelClient) -> KernelResult<R> + Send + 'static,
    done: impl FnOnce(&mut E, KernelResult<R>, &mut Window, &mut Context<E>) + 'static,
) -> Task<()>
where
    E: 'static,
    R: Send + 'static,
{
    let k = client(cx);
    let bg = cx.background_executor().spawn(async move { call(&*k) });
    cx.spawn_in(window, async move |this, cx| {
        let result = bg.await;
        this.update_in(cx, |this, window, cx| done(this, result, window, cx))
            .ok();
    })
}

/// Call `tick` now and every `every` until the entity is released. The view
/// owns the task, so polling stops when no window shows the view.
pub fn poll<E: 'static>(
    cx: &mut Context<E>,
    every: Duration,
    tick: impl Fn(&mut E, &mut Context<E>) + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx: &mut AsyncApp| {
        loop {
            if this.update(cx, |this, cx| tick(this, cx)).is_err() {
                break;
            }
            cx.background_executor().timer(every).await;
        }
    })
}
