//! One typed function per kernel route the app calls, grouped by area. Each
//! area module holds its wire types; `tests/contract.rs` decodes recorded
//! kernel responses into them.

pub mod agents;
pub mod analytics;
pub mod board;
pub mod comm;
pub mod macos;
pub mod power;
pub mod schedule;
pub mod start;
