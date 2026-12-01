//! `/api/schedules/*`: routines, runs, run now, enable and disable. The
//! kernel computes each routine's `health` and the summary counts; the app
//! never recomputes them.

use crate::kernel::{KernelClient, KernelExt, KernelResult, Request, encode};
use serde::{Deserialize, Serialize};

pub const PATH: &str = "/api/schedules";

/// Kernel-derived routine health.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    Green,
    Amber,
    Red,
    Pending,
    Paused,
}

impl Health {
    pub fn as_str(self) -> &'static str {
        match self {
            Health::Green => "green",
            Health::Amber => "amber",
            Health::Red => "red",
            Health::Pending => "pending",
            Health::Paused => "paused",
        }
    }
}

/// One routine from `GET /api/schedules`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    pub cron: String,
    /// `http` or `exec`.
    #[serde(default = "default_target_kind")]
    pub target_kind: String,
    #[serde(default)]
    pub target_url: String,
    #[serde(default)]
    pub target_method: String,
    #[serde(default)]
    pub body_json: Option<serde_json::Value>,
    #[serde(default)]
    pub headers_json: Option<serde_json::Value>,
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env_keys: Option<Vec<String>>,
    pub timeout_secs: i64,
    pub enabled: bool,
    pub next_run_at: Option<String>,
    pub last_run_at: Option<String>,
    pub last_status: Option<i64>,
    pub last_response: Option<String>,
    pub last_error: Option<String>,
    pub run_count: i64,
    pub failure_count: i64,
    #[serde(default)]
    pub app_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// Absent on rows from an older daemon.
    #[serde(default)]
    pub health: Option<Health>,
}

fn default_target_kind() -> String {
    "http".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduleList {
    pub schedules: Vec<Schedule>,
}

/// `GET /api/schedules/summary`: the KPI strip's counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub total: i64,
    pub by_health: HealthCounts,
    pub runs_last_24h: RunCounts,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthCounts {
    pub green: i64,
    pub amber: i64,
    pub red: i64,
    pub pending: i64,
    pub paused: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCounts {
    pub success: i64,
    pub failure: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Success,
    Failure,
    TimedOut,
    Refused,
    Interrupted,
    /// A status this build does not know; shown like a failure.
    #[serde(other)]
    Other,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Success => "success",
            RunStatus::Failure => "failure",
            RunStatus::TimedOut => "timed_out",
            RunStatus::Refused => "refused",
            RunStatus::Interrupted => "interrupted",
            RunStatus::Other => "unknown",
        }
    }
}

/// One fire of a routine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub schedule_id: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub status: RunStatus,
    /// `cron` or `manual`.
    pub fire_kind: String,
    pub exit_code: Option<i64>,
    pub http_status: Option<i64>,
    pub response_preview: Option<String>,
    pub error_preview: Option<String>,
    pub duration_ms: Option<i64>,
    pub created_at: String,
}

/// `GET /api/schedules/{id_or_name}/runs`, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunList {
    pub schedule_id: String,
    pub schedule_name: String,
    pub runs: Vec<Run>,
}

/// `POST /api/schedules/{id_or_name}/run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunNowResult {
    pub id: String,
    pub name: String,
    pub fired: bool,
    pub status: Option<i64>,
    pub error: Option<String>,
}

/// Filters for a routine's run history. `since` is an RFC 3339 lower bound
/// on `started_at`; the kernel caps `limit` at 500.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunsQuery {
    pub since: Option<String>,
    pub status: Option<String>,
    pub limit: Option<u32>,
}

pub fn list(k: &dyn KernelClient) -> KernelResult<ScheduleList> {
    k.get(PATH)
}

pub fn summary(k: &dyn KernelClient) -> KernelResult<Summary> {
    k.get(&format!("{PATH}/summary"))
}

/// The path `runs` requests, with query parameters in the SPA's order.
pub fn runs_path(name: &str, q: &RunsQuery) -> String {
    let mut params = Vec::new();
    if let Some(since) = &q.since {
        params.push(format!("since={}", encode(since)));
    }
    if let Some(status) = &q.status {
        params.push(format!("status={}", encode(status)));
    }
    if let Some(limit) = q.limit {
        params.push(format!("limit={limit}"));
    }
    let base = format!("{PATH}/{}/runs", encode(name));
    if params.is_empty() {
        base
    } else {
        format!("{base}?{}", params.join("&"))
    }
}

pub fn runs(k: &dyn KernelClient, name: &str, q: &RunsQuery) -> KernelResult<RunList> {
    k.get(&runs_path(name, q))
}

pub fn run_now_path(name: &str) -> String {
    format!("{PATH}/{}/run", encode(name))
}

pub fn enable_path(name: &str) -> String {
    format!("{PATH}/{}/enable", encode(name))
}

pub fn disable_path(name: &str) -> String {
    format!("{PATH}/{}/disable", encode(name))
}

pub fn run_now(k: &dyn KernelClient, name: &str) -> KernelResult<RunNowResult> {
    k.call(Request::post(run_now_path(name), ()))
}

pub fn enable(k: &dyn KernelClient, name: &str) -> KernelResult<()> {
    k.call(Request::post(enable_path(name), ()))
}

pub fn disable(k: &dyn KernelClient, name: &str) -> KernelResult<()> {
    k.call(Request::post(disable_path(name), ()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_path_encodes_name_and_query_like_the_spa() {
        let q = RunsQuery {
            since: Some("2026-11-01T12:00:00.000Z".into()),
            status: None,
            limit: Some(30),
        };
        assert_eq!(
            runs_path("audit.codebase", &q),
            "/api/schedules/audit.codebase/runs?since=2026-11-01T12%3A00%3A00.000Z&limit=30"
        );
        assert_eq!(
            runs_path("a b", &RunsQuery::default()),
            "/api/schedules/a%20b/runs"
        );
        let q = RunsQuery {
            status: Some("failure".into()),
            limit: Some(50),
            ..Default::default()
        };
        assert_eq!(
            runs_path("x", &q),
            "/api/schedules/x/runs?status=failure&limit=50"
        );
    }

    #[test]
    fn unknown_run_status_decodes_as_other() {
        let s: RunStatus = serde_json::from_str("\"exploded\"").unwrap();
        assert_eq!(s, RunStatus::Other);
        let s: RunStatus = serde_json::from_str("\"timed_out\"").unwrap();
        assert_eq!(s, RunStatus::TimedOut);
    }
}
