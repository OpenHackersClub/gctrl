//! App shell: windows, menus, routes, navigation and toasts.

pub mod menus;
pub mod route;
pub mod toast;
pub mod windows;
pub mod workspace;

pub use route::{AnalyticsTab, BoardView, Page, Route};
pub use workspace::{Nav, Workspace};
