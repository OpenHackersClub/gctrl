//! Wire types decode recorded kernel responses (desktop-gpui.md § Testing,
//! Contract). Fixtures live in `tests/fixtures/<area>/`; they are trimmed and
//! anonymized recordings from a kernel built at the same commit.

#[path = "contract/agents.rs"]
mod agents;
#[path = "contract/analytics.rs"]
mod analytics;
#[path = "contract/board.rs"]
mod board;
#[path = "contract/macos.rs"]
mod macos;
#[path = "contract/schedule.rs"]
mod schedule;
#[path = "contract/start.rs"]
mod start;
#[path = "contract/support.rs"]
mod support;
