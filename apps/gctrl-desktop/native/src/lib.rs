//! gctrl Desktop on GPUI. Architecture:
//! `vault/specs/architecture/apps/gctrl-desktop-gpui.md`; implementation:
//! `vault/specs/implementation/apps/desktop-gpui.md`.
//!
//! - [`kernel`]: the HTTP client, SSE reader and sidecar supervisor.
//! - [`shell`]: windows, menus, routes, navigation, toasts.
//! - [`platform`]: status item, `gctrl://` scheme, Login Item, vault,
//!   power fallback, updater.
//! - [`views`]: one view per route.
//! - [`ui`]: theme and shared building blocks.

pub mod app;
pub mod kernel;
pub mod platform;
pub mod shell;
pub mod ui;
pub mod views;

#[cfg(test)]
pub mod testing;
