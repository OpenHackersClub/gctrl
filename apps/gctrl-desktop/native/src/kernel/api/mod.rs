//! One typed function per kernel route the app calls, grouped by area. Each
//! area module holds its wire types; `tests/contract.rs` decodes recorded
//! kernel responses into them.

pub mod comm;
pub mod power;
