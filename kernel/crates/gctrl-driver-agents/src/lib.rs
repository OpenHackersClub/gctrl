//! gctrl-driver-agents — kernel driver that indexes coding-agent runs on
//! this machine (Claude Code, Codex, Hermes Agent, Pi, Antigravity), reopens them, and
//! starts new ones.
//!
//! Spec: `vault/specs/architecture/apps/agent-panel.md`.
//!
//! - [`adapter`] is the per-harness contract and the shared process matcher.
//! - [`claude`], [`codex`], [`hermes`], [`pi`], [`antigravity`] are the harness adapters.
//! - [`procs`] probes the process table for liveness and ttys.
//! - [`project`] maps a cwd to a project key, worktree name and checkout.
//! - [`network`] and [`tasks`] build the agent network and one run's task
//!   graph from Claude Code transcripts and session maps.
//! - [`index`] assembles runs; [`gather`] moves runs into one terminal
//!   window; [`start`] lists the projects a new run can start in and writes
//!   its first prompt; [`routes`] serves `/api/agents/*`.
//!
//! Harness stores are read-only to this driver. Focus and launch go through
//! `gctrl-mac-comm`.

pub mod adapter;
pub mod antigravity;
pub mod captures;
pub mod claude;
pub mod codex;
pub mod gather;
pub mod handoff_table;
pub mod hermes;
pub mod index;
pub mod jsonl;
pub mod kernel_maps;
pub mod map_store;
pub mod model;
pub mod network;
pub mod pi;
pub mod procs;
pub mod project;
pub mod routes;
pub mod session_map;
pub mod sqlite_ro;
pub mod start;
pub mod tasks;
pub mod text;

pub use index::{AgentIndex, ListOptions, Paths};
pub use model::{AgentRun, Harness, ListResponse, OpenResponse, RunState};

/// Router over the current user's home directory. The index is built on a
/// background thread at kernel start, so the first `/api/agents` call does
/// not pay for the cold scan.
pub fn default_router<S: Clone + Send + Sync + 'static>() -> axum::Router<S> {
    let index = std::sync::Arc::new(AgentIndex::new(Paths::detect()));
    let warm = std::sync::Arc::clone(&index);
    std::thread::Builder::new()
        .name("agents-warmup".into())
        .spawn(move || {
            let started = std::time::Instant::now();
            let runs = warm.refresh(chrono::Utc::now());
            tracing::info!(
                runs = runs.len(),
                ms = started.elapsed().as_millis() as u64,
                "agent index warmed"
            );
        })
        .ok();
    routes::router(index)
}
