//! `GET /api/agents/projects` and `POST /api/agents`: start a run in a
//! project with a first prompt (agent-panel.md § Start a run).

use crate::kernel::{KernelClient, KernelExt, KernelResult, Request};
use serde::{Deserialize, Serialize};

pub const PROJECTS_PATH: &str = "/api/agents/projects";
pub const START_PATH: &str = "/api/agents";

/// The longest first prompt the kernel accepts, in bytes after trimming.
pub const MAX_PROMPT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Harness {
    ClaudeCode,
    Codex,
    Hermes,
    Pi,
}

impl Harness {
    pub fn label(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "Claude Code",
            Harness::Codex => "Codex",
            Harness::Hermes => "Hermes Agent",
            Harness::Pi => "Pi",
        }
    }

    /// The short mark the agents board shows on a card.
    pub fn mark(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "CC",
            Harness::Codex => "CX",
            Harness::Hermes => "HM",
            Harness::Pi => "PI",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartProject {
    pub key: String,
    /// The project's main Git checkout; the new run's working directory.
    pub dir: String,
    pub updated_at: String,
    pub runs: usize,
    pub live: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartOptions {
    pub projects: Vec<StartProject>,
    pub harnesses: Vec<Harness>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StartRequest {
    pub project: String,
    pub harness: Harness,
    pub prompt: String,
}

/// The kernel's open/launch result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartResult {
    pub action: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
}

pub fn projects(k: &dyn KernelClient) -> KernelResult<StartOptions> {
    k.get(PROJECTS_PATH)
}

pub fn start(k: &dyn KernelClient, req: &StartRequest) -> KernelResult<StartResult> {
    k.call(Request::post(START_PATH, req))
}
