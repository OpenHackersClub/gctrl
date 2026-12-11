//! In-memory index of agent runs, rebuilt from the harness adapters.

use crate::adapter::{Adapter, RunRecord, ScanCtx};
use crate::antigravity::AntigravityAdapter;
use crate::captures::{read_image, NewPost, Store};
use crate::claude::ClaudeAdapter;
use crate::codex::CodexAdapter;
use crate::hermes::HermesAdapter;
use crate::kernel_maps::{valid_native_id, KernelMaps, MapUpdate, NATIVE_ID_PATTERN};
use crate::model::{
    AgentRun, GraphResponse, Harness, Hidden, ListResponse, LiveInfo, LiveStatus, MapRef, RunLinks,
    RunState, SessionMap, TaskGraph,
};
use crate::network::{build_graph, registry_pids, Directory, Network};
use crate::pi::PiAdapter;
use crate::procs;
use crate::project::Resolver;
use crate::tasks::{subagent_dir, transcript_path, valid_agent_id, TaskCache};
use chrono::{DateTime, SecondsFormat, Utc};
use gctrl_mac_comm::launch::{shell_command, LaunchRequest};
use gctrl_mac_comm::CommError;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A run with no live process and no activity for this long is stale.
pub fn stale_after() -> chrono::Duration {
    chrono::Duration::days(7)
}

/// Two launches of the same run inside this window are treated as one click.
const LAUNCH_DEBOUNCE: Duration = Duration::from_secs(5);

/// Where each harness keeps its store. Claude config dirs are discovered
/// under `home` on every refresh ([`crate::claude::config_dirs`]).
#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub codex_home: PathBuf,
    pub hermes_home: PathBuf,
    pub pi_sessions: PathBuf,
    pub antigravity_home: PathBuf,
    /// Where maps reported through `POST /api/agents/{id}/map` are kept.
    pub maps_dir: PathBuf,
    /// Where `POST /api/agents` writes first prompts for the shell to read.
    pub prompts_dir: PathBuf,
    /// Where captures posted to `POST /api/agents/captures` are kept.
    pub captures_dir: PathBuf,
}

impl Paths {
    pub fn from_home(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            codex_home: home.join(".codex"),
            hermes_home: home.join(".hermes"),
            pi_sessions: home.join(".pi").join("agent").join("sessions"),
            antigravity_home: home.join(".gemini").join("antigravity-cli"),
            maps_dir: home.join(".gctrl").join("agent-maps"),
            prompts_dir: home.join(".gctrl").join("agent-prompts"),
            captures_dir: home.join(".gctrl").join("agent-captures"),
        }
    }

    /// The current user's stores, honoring each harness's home override.
    pub fn detect() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/nonexistent"));
        let mut p = Self::from_home(&home);
        if let Some(data) = dirs::data_dir() {
            p.maps_dir = data.join("gctrl").join("agent-maps");
            p.prompts_dir = data.join("gctrl").join("agent-prompts");
            p.captures_dir = data.join("gctrl").join("agent-captures");
        }
        let env = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        if let Some(v) = env("CODEX_HOME") {
            p.codex_home = v;
        }
        if let Some(v) = env("HERMES_HOME") {
            p.hermes_home = v;
        }
        if let Some(v) = env("PI_CODING_AGENT_DIR") {
            p.pi_sessions = v.join("sessions");
        }
        if let Some(v) = env("PI_CODING_AGENT_SESSION_DIR") {
            p.pi_sessions = v;
        }
        p
    }

    /// One adapter per supported harness.
    pub fn adapters(&self) -> Vec<Box<dyn Adapter>> {
        let home = self.home.to_string_lossy().into_owned();
        vec![
            Box::new(ClaudeAdapter::new(self.home.clone())),
            Box::new(CodexAdapter::new(self.codex_home.clone())),
            Box::new(HermesAdapter::new(self.hermes_home.clone(), home.clone())),
            Box::new(PiAdapter::new(self.pi_sessions.clone())),
            Box::new(AntigravityAdapter::new(self.antigravity_home.clone(), home)),
        ]
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ListOptions {
    pub include_headless: bool,
    pub include_stale: bool,
}

struct Inner {
    adapters: Vec<Box<dyn Adapter>>,
    resolver: Resolver,
    runs: Vec<AgentRun>,
    refreshed: Option<Instant>,
}

/// Resolves the local process on the other end of a loopback connection.
pub type PeerPid = fn(SocketAddr) -> Option<u32>;

/// Who sent a request, as the process table tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// A process inside the live run with this id: the run's own process
    /// or one of its descendants.
    Run(String),
    /// A local process outside every live run, such as the desktop app or
    /// the operator's shell.
    Outside,
    /// The sending process is unknown: the server recorded no peer address,
    /// or lsof could not attribute the socket.
    Unknown,
}

pub struct AgentIndex {
    inner: Mutex<Inner>,
    reported: KernelMaps,
    prompts_dir: PathBuf,
    operations: Mutex<Operations>,
    /// Gather windows whose initial shell no run has used yet.
    fresh_windows: Mutex<std::collections::HashSet<i64>>,
    peer_pid: PeerPid,
    home: PathBuf,
    network: Network,
    task_cache: TaskCache,
    captures: Store,
}

#[derive(Default)]
struct Operations {
    active: HashMap<String, Operation>,
    launches: HashMap<String, Instant>,
}

struct Operation {
    cancelled: Arc<AtomicBool>,
    queued: bool,
}

/// Own one run until its open/gather operation completes, including queued work.
pub(crate) struct RunClaim {
    index: Arc<AgentIndex>,
    id: String,
    cancelled: Arc<AtomicBool>,
}

impl RunClaim {
    pub(crate) fn queue(&self) {
        let mut operations = self.index.operations.lock().expect("operation lock");
        if let Some(operation) = operations.active.get_mut(&self.id) {
            operation.queued = true;
        }
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub(crate) fn launched(&self) {
        self.index
            .operations
            .lock()
            .expect("operation lock")
            .launches
            .insert(self.id.clone(), Instant::now());
    }
}

impl Drop for RunClaim {
    fn drop(&mut self) {
        let mut operations = self.index.operations.lock().expect("operation lock");
        if operations
            .active
            .get(&self.id)
            .is_some_and(|operation| Arc::ptr_eq(&operation.cancelled, &self.cancelled))
        {
            operations.active.remove(&self.id);
        }
    }
}

pub fn derive_state(archived: bool, live: Option<&LiveInfo>) -> RunState {
    if archived {
        return RunState::Done;
    }
    match live {
        Some(l) if l.status == LiveStatus::Busy => RunState::Running,
        Some(_) => RunState::Idle,
        None => RunState::Resumable,
    }
}

pub fn is_stale(live: bool, updated: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    !live && now - updated >= stale_after()
}

/// The map's refs and reports, plus the run's PR when the map lacks it.
pub(crate) fn run_links(r: &AgentRun) -> Option<RunLinks> {
    let mut refs = r.map.as_ref().map(|m| m.refs.clone()).unwrap_or_default();
    if let Some(pr) = &r.pr {
        if !refs.iter().any(|x| x.url == pr.url) {
            refs.push(MapRef {
                kind: "pr".into(),
                repo: pr.repository.clone().unwrap_or_default(),
                number: pr.number,
                url: pr.url.clone(),
                roles: Vec::new(),
                title: None,
                state: None,
            });
        }
    }
    let reports = r
        .map
        .as_ref()
        .map(|m| m.reports.clone())
        .unwrap_or_default();
    if refs.is_empty() && reports.is_empty() {
        return None;
    }
    let at = r
        .map
        .as_ref()
        .and_then(|m| m.updated_at.clone())
        .unwrap_or_else(|| r.updated_at.clone());
    Some(RunLinks { refs, reports, at })
}

fn rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The live run whose process is `pid` or its nearest ancestor.
pub fn owning_run(
    runs: &[AgentRun],
    procs: &HashMap<u32, procs::Proc>,
    pid: u32,
) -> Option<String> {
    let live: HashMap<u32, &str> = runs
        .iter()
        .filter_map(|r| r.live.as_ref().map(|l| (l.pid, r.id.as_str())))
        .collect();
    procs::ancestors(procs, pid)
        .into_iter()
        .find_map(|p| live.get(&p).map(|id| id.to_string()))
}

/// Fixed resume templates (spec § Open and resume). The native id comes
/// from a harness store any local process can write, so it must pass
/// [`valid_native_id`] before it becomes a resume argument: an id such as
/// `--dangerously-skip-permissions` would otherwise read as a flag.
pub fn launch_request(
    harness: Harness,
    native_id: &str,
    cwd: &str,
) -> Result<LaunchRequest, CommError> {
    if !valid_native_id(native_id) {
        return Err(CommError::Validation {
            field: "native_id",
            pattern: NATIVE_ID_PATTERN,
        });
    }
    Ok(LaunchRequest {
        cwd: cwd.to_string(),
        argv: harness.resume_argv(native_id),
        prompt_file: None,
    })
}

impl AgentIndex {
    pub fn new(paths: Paths) -> Self {
        let reported = KernelMaps::open(paths.maps_dir.clone());
        let mut index = Self::with_parts(paths.adapters(), paths.home.clone(), reported);
        index.prompts_dir = paths.prompts_dir;
        index.captures = Store::new(paths.captures_dir);
        index
    }

    /// An index over `adapters` whose reported maps live under `home`.
    pub fn with_adapters(adapters: Vec<Box<dyn Adapter>>, home: PathBuf) -> Self {
        let reported = KernelMaps::open(home.join(".gctrl").join("agent-maps"));
        Self::with_parts(adapters, home, reported)
    }

    pub fn with_parts(
        adapters: Vec<Box<dyn Adapter>>,
        home: PathBuf,
        reported: KernelMaps,
    ) -> Self {
        Self {
            reported,
            prompts_dir: home.join(".gctrl").join("agent-prompts"),
            inner: Mutex::new(Inner {
                adapters,
                resolver: Resolver::new(home.clone()),
                runs: Vec::new(),
                refreshed: None,
            }),
            operations: Mutex::new(Operations::default()),
            fresh_windows: Mutex::new(std::collections::HashSet::new()),
            peer_pid: procs::tcp_peer_pid,
            network: Network::new(home.clone()),
            task_cache: TaskCache::default(),
            captures: Store::new(home.join(".gctrl").join("agent-captures")),
            home,
        }
    }

    /// Replace how a connection's process is found (tests).
    pub fn with_peer_pid(mut self, peer_pid: PeerPid) -> Self {
        self.peer_pid = peer_pid;
        self
    }

    /// Where first prompts for new runs are written.
    pub fn prompts_dir(&self) -> &Path {
        &self.prompts_dir
    }

    /// Return cached runs when refreshed within `max_age`, else refresh.
    pub fn refresh_if_older(&self, max_age: Duration, now: DateTime<Utc>) -> Vec<AgentRun> {
        {
            let inner = self.inner.lock().expect("agent index lock");
            if inner.refreshed.is_some_and(|t| t.elapsed() < max_age) {
                return inner.runs.clone();
            }
        }
        self.refresh(now)
    }

    /// Rebuild every run from the adapters and the process table.
    pub fn refresh(&self, now: DateTime<Utc>) -> Vec<AgentRun> {
        let procs = procs::snapshot();
        let ctx = ScanCtx { procs: &procs, now };
        let mut guard = self.inner.lock().expect("agent index lock");
        let inner = &mut *guard;
        let mut records: Vec<RunRecord> = inner
            .adapters
            .iter_mut()
            .flat_map(|a| a.scan(&ctx))
            .collect();
        apply_reported(&mut records, &self.reported.all());
        let mut runs: Vec<AgentRun> = records
            .into_iter()
            .map(|r| build_run(&mut inner.resolver, r, now))
            .collect();
        runs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        inner.runs = runs.clone();
        inner.refreshed = Some(Instant::now());
        runs
    }

    /// Classify the process that sent a request from `peer` against `runs`.
    pub fn caller(
        &self,
        peer: Option<SocketAddr>,
        runs: &[AgentRun],
        procs: &HashMap<u32, procs::Proc>,
    ) -> Caller {
        let Some(pid) = peer.and_then(self.peer_pid) else {
            return Caller::Unknown;
        };
        match owning_run(runs, procs, pid) {
            Some(id) => Caller::Run(id),
            None => Caller::Outside,
        }
    }

    /// Apply a map update reported for run `id`; the next list reflects it.
    pub fn update_map(&self, id: &str, upd: MapUpdate) -> Result<SessionMap, String> {
        let map = self.reported.update(id, upd)?;
        self.inner.lock().expect("agent index lock").refreshed = None;
        Ok(map)
    }

    /// The agent network over `runs`. The first call starts the full
    /// transcript scan in the background and answers with the edges found
    /// so far (`complete` false).
    pub fn graph(&self, runs: &[AgentRun], now: DateTime<Utc>) -> GraphResponse {
        let msgs = self.network.messages();
        let pids = registry_pids(&self.home);
        build_graph(runs, &msgs, &pids, now)
    }

    /// The task graph of run `id` in `runs`, or None for an unknown id.
    pub fn task_graph(&self, runs: &[AgentRun], id: &str) -> Option<TaskGraph> {
        let run = runs.iter().find(|r| r.id == id)?;
        let pids = registry_pids(&self.home);
        let dir = Directory::new(runs, &pids);
        let posted = self.captures.list(id, Utc::now());
        Some(
            self.task_cache
                .graph(run, &dir, &self.network.peek(), &self.home, &posted),
        )
    }

    /// The media type and bytes of capture `capture` of run `id`, when the
    /// run's task graph lists it.
    pub fn capture_image(
        &self,
        runs: &[AgentRun],
        id: &str,
        capture: &str,
    ) -> Option<(String, Vec<u8>)> {
        let graph = self.task_graph(runs, id)?;
        graph.captures.iter().find(|c| c.id == capture)?;
        if capture.starts_with("p.") {
            return self.captures.read(id, capture);
        }
        let mut parts = capture.strip_prefix("t.")?.split('.');
        let (file, offset, n) = (parts.next()?, parts.next()?, parts.next()?);
        let main = transcript_path(&self.home, id)?;
        let path = match file {
            "main" => main,
            agent if valid_agent_id(agent) => {
                subagent_dir(&main).join(format!("agent-{agent}.jsonl"))
            }
            _ => return None,
        };
        read_image(&path, offset.parse().ok()?, n.parse().ok()?)
    }

    /// Store a capture posted for run `id`. Returns the stored capture's id,
    /// the graph node it belongs to, and whether it is new.
    pub fn post_capture(
        &self,
        runs: &[AgentRun],
        id: &str,
        post: NewPost<'_>,
    ) -> std::io::Result<(String, String, bool)> {
        let now = Utc::now();
        self.captures.prune_all(now);
        let current = runs
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.progress.as_ref())
            .and_then(|p| p.current_step.clone());
        let post = NewPost {
            step: post.step.or(current.as_deref()),
            ..post
        };
        let (entry, created) = self.captures.add(id, post, now)?;
        let node = self
            .task_graph(runs, id)
            .and_then(|g| g.captures.into_iter().find(|c| c.id == entry.id))
            .map_or_else(|| "goal".to_string(), |c| c.node);
        Ok((entry.id, node, created))
    }

    /// Apply the default filters and count what they hide.
    pub fn list(runs: &[AgentRun], opts: ListOptions, now: DateTime<Utc>) -> ListResponse {
        let mut hidden = Hidden::default();
        let mut out = Vec::new();
        for r in runs {
            if r.headless && !opts.include_headless {
                hidden.headless += 1;
            } else if r.stale && !opts.include_stale {
                hidden.stale += 1;
            } else {
                // The list carries goal, progress and links; the full map
                // comes with `GET /api/agents/{id}`.
                out.push(AgentRun {
                    map: None,
                    links: run_links(r),
                    ..r.clone()
                });
            }
        }
        ListResponse {
            generated_at: rfc3339(now),
            runs: out,
            hidden,
            gather_queue: Vec::new(),
        }
    }

    /// Claim a run before any terminal operation. Open and gather share this
    /// claim and the debounce after a launch attempt.
    pub(crate) fn claim_run(self: &Arc<Self>, id: &str) -> Option<RunClaim> {
        let mut operations = self.operations.lock().expect("operation lock");
        operations
            .launches
            .retain(|_, t| t.elapsed() < LAUNCH_DEBOUNCE);
        if operations.active.contains_key(id) || operations.launches.contains_key(id) {
            return None;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        operations.active.insert(
            id.to_string(),
            Operation {
                cancelled: Arc::clone(&cancelled),
                queued: false,
            },
        );
        Some(RunClaim {
            index: Arc::clone(self),
            id: id.to_string(),
            cancelled,
        })
    }

    /// Runs a gather is waiting on.
    pub fn gather_queue(&self) -> Vec<String> {
        self.operations
            .lock()
            .expect("operation lock")
            .active
            .iter()
            .filter(|(_, operation)| {
                operation.queued && !operation.cancelled.load(Ordering::SeqCst)
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub fn dequeue_gather(&self, id: &str) {
        if let Some(operation) = self
            .operations
            .lock()
            .expect("operation lock")
            .active
            .get(id)
        {
            if operation.queued {
                operation.cancelled.store(true, Ordering::SeqCst);
            }
        }
    }

    /// Record that `window_id` opened with an unused shell.
    pub fn mark_fresh_window(&self, window_id: i64) {
        self.fresh_windows
            .lock()
            .expect("window lock")
            .insert(window_id);
    }

    /// True once for a window that still has its unused initial shell.
    pub fn take_fresh_window(&self, window_id: i64) -> bool {
        self.fresh_windows
            .lock()
            .expect("window lock")
            .remove(&window_id)
    }
}

/// A map reported to the kernel replaces the harness's own when it is newer.
/// A Codex `/goal` stays on the reported map as its pinned goal, and the
/// goal's status wins when it changed last.
fn apply_reported(records: &mut [RunRecord], reported: &HashMap<String, SessionMap>) {
    for r in records.iter_mut() {
        let id = format!("{}:{}", r.harness.prefix(), r.identity);
        let Some(m) = reported.get(&id) else { continue };
        let merged = match r.map.as_ref() {
            Some(goal) if goal.source == crate::codex::GOAL_SOURCE => with_goal(m, goal),
            Some(cur) if cur.updated_at > m.updated_at => continue,
            _ => m.clone(),
        };
        if merged.goal.is_some() {
            r.goal = merged.goal.clone();
        }
        r.progress = Some(merged.progress());
        if r.name.is_none() {
            r.name = merged.name.clone();
        }
        r.map = Some(merged);
    }
}

fn with_goal(reported: &SessionMap, goal: &SessionMap) -> SessionMap {
    let mut m = reported.clone();
    m.goal = goal.goal.clone();
    m.goal_pinned = true;
    if goal.updated_at > reported.updated_at {
        m.status = goal.status.clone();
        m.summary = goal.summary.clone();
    }
    m
}

fn build_run(resolver: &mut Resolver, r: RunRecord, now: DateTime<Utc>) -> AgentRun {
    let resolved = resolver.resolve(&r.cwd, r.origin.as_deref());
    let cwd_exists = Path::new(&r.cwd).is_dir();
    let resume_command = cwd_exists
        .then(|| launch_request(r.harness, &r.native_id, &r.cwd).ok())
        .flatten()
        .and_then(|req| shell_command(&req).ok());
    let state = derive_state(r.archived, r.live.as_ref());
    AgentRun {
        id: format!("{}:{}", r.harness.prefix(), r.identity),
        harness: r.harness,
        native_id: r.native_id,
        title: r.title,
        name: r.name,
        project_key: resolved.key,
        cwd: r.cwd,
        cwd_exists,
        worktree: resolved.worktree,
        checkout: resolved.checkout,
        git_branch: r.git_branch,
        goal: r.goal,
        progress: r.progress,
        map: r.map,
        links: None,
        last_prompt: r.last_prompt,
        pr: r.pr,
        cost_usd: r.cost_usd,
        tokens: r.tokens,
        model: r.model,
        started_at: rfc3339(r.started),
        updated_at: rfc3339(r.updated),
        headless: r.headless,
        archived: r.archived,
        stale: is_stale(r.live.is_some(), r.updated, now),
        live: r.live,
        state,
        resume_command,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{match_processes, Candidate};
    use crate::claude::{claude_live, LiveEntry};
    use crate::procs::Proc;
    use chrono::TimeZone;
    use rusqlite::Connection;

    const CLAUDE_SID: &str = "26e3373e-8358-416b-83f3-355a59325193";
    const OLD_SID: &str = "aaaaaaaa-8358-416b-83f3-355a59325193";
    const SDK_SID: &str = "bbbbbbbb-8358-416b-83f3-355a59325193";
    const LIVE_ONLY_SID: &str = "cccccccc-8358-416b-83f3-355a59325193";
    const CODEX_ID: &str = "01a04c15-4628-7913-bd1d-21ed78284c55";
    const PI_ID: &str = "019a0b7c-1d2e-7f30-8a41-5b6c7d8e9f01";

    fn proc(pid: u32, lstart: &str, tty: Option<&str>, command: &str) -> Proc {
        Proc {
            pid,
            ppid: 1,
            lstart: lstart.into(),
            tty: tty.map(str::to_string),
            command: command.into(),
        }
    }

    #[test]
    fn state_derivation() {
        let busy = LiveInfo {
            pid: 1,
            tty: None,
            status: LiveStatus::Busy,
        };
        let idle = LiveInfo {
            pid: 1,
            tty: None,
            status: LiveStatus::Idle,
        };
        assert_eq!(derive_state(false, Some(&busy)), RunState::Running);
        assert_eq!(derive_state(false, Some(&idle)), RunState::Idle);
        assert_eq!(derive_state(false, None), RunState::Resumable);
        assert_eq!(derive_state(true, Some(&busy)), RunState::Done);
    }

    #[test]
    fn staleness() {
        let now = Utc.with_ymd_and_hms(2026, 11, 28, 0, 0, 0).unwrap();
        let eight_days = now - chrono::Duration::days(8);
        let two_days = now - chrono::Duration::days(2);
        assert!(is_stale(false, eight_days, now));
        assert!(!is_stale(true, eight_days, now));
        assert!(!is_stale(false, two_days, now));
    }

    #[test]
    fn claude_liveness_rejects_reused_pid() {
        let registry = vec![
            LiveEntry {
                pid: 10,
                session_id: CLAUDE_SID.to_uppercase(),
                cwd: None,
                status: Some("busy".into()),
                proc_start: Some("Fri Nov 27 10:30:03 2026".into()),
                kind: None,
                name: None,
            },
            LiveEntry {
                pid: 11,
                session_id: OLD_SID.into(),
                cwd: None,
                status: Some("idle".into()),
                proc_start: Some("Mon Nov 16 08:00:00 2026".into()),
                kind: None,
                name: None,
            },
        ];
        let procs: HashMap<u32, Proc> = [
            proc(
                10,
                "Fri Nov 27 10:30:03 2026",
                Some("/dev/ttys003"),
                "node something",
            ),
            // pid 11 now belongs to an unrelated process started after a reboot.
            proc(
                11,
                "Sat Nov 28 09:00:00 2026",
                None,
                "/usr/sbin/mDNSResponder",
            ),
        ]
        .into_iter()
        .map(|p| (p.pid, p))
        .collect();
        let live = claude_live(&registry, &procs);
        assert_eq!(live.len(), 1);
        let l = &live[CLAUDE_SID];
        assert_eq!(l.status, LiveStatus::Busy);
        assert_eq!(l.tty.as_deref(), Some("/dev/ttys003"));
    }

    #[test]
    fn claude_liveness_requires_known_start_time_even_for_another_claude() {
        let mut entry = LiveEntry {
            pid: 11,
            session_id: OLD_SID.into(),
            cwd: None,
            status: Some("idle".into()),
            proc_start: Some("Mon Nov 16 08:00:00 2026".into()),
            kind: None,
            name: None,
        };
        let process = proc(
            11,
            "Sat Nov 28 09:00:00 2026",
            Some("/dev/ttys003"),
            "claude --resume another",
        );
        let procs = [(11, process)].into_iter().collect();
        assert!(claude_live(&[entry.clone()], &procs).is_empty());

        entry.proc_start = None;
        assert_eq!(claude_live(&[entry], &procs).len(), 1);
    }

    fn thread<'a>(id: &'a str, cwd: &'a str, updated: i64, source: &str) -> Candidate<'a> {
        Candidate {
            alias: id,
            run: id,
            cwd,
            updated_ms: updated,
            interactive: source != "exec",
        }
    }

    #[test]
    fn codex_liveness_by_argv_then_cwd() {
        let threads = vec![
            thread(CODEX_ID, "/w/api", 100, "cli"),
            thread("22222222-2222-2222-2222-222222222222", "/w/web", 50, "cli"),
            thread("33333333-3333-3333-3333-333333333333", "/w/web", 90, "cli"),
            thread("44444444-4444-4444-4444-444444444444", "/w/web", 99, "exec"),
        ];
        let procs: HashMap<u32, Proc> = [
            proc(
                100,
                "x x x x x",
                Some("/dev/ttys001"),
                &format!("/b/codex --no-daemon resume {CODEX_ID}"),
            ),
            proc(200, "x x x x x", Some("/dev/ttys002"), "/b/codex"),
            // Helper spawned by pid 200 on the same tty.
            proc(
                201,
                "x x x x x",
                Some("/dev/ttys002"),
                "/b/codex app-server",
            ),
            proc(
                300,
                "x x x x x",
                None,
                "/Applications/Codex.app/Contents/MacOS/codex",
            ),
        ]
        .into_iter()
        .map(|p| (p.pid, p))
        .collect();
        let cwds: HashMap<u32, String> = [(200, "/w/web".to_string()), (201, "/w/web".to_string())]
            .into_iter()
            .collect();
        let live = match_processes(&threads, &procs, procs::is_codex_cli, |_| cwds);
        assert_eq!(live.get(CODEX_ID), Some(&100));
        assert_eq!(live.get("33333333-3333-3333-3333-333333333333"), Some(&200));
        assert_eq!(live.len(), 2);
    }

    #[test]
    fn launch_templates() {
        let c = launch_request(Harness::ClaudeCode, CLAUDE_SID, "/w/api").unwrap();
        assert_eq!(c.argv, vec!["claude", "--resume", CLAUDE_SID]);
        let x = launch_request(Harness::Codex, CODEX_ID, "/w/api").unwrap();
        assert_eq!(
            x.argv,
            vec!["codex", "resume", "-c", "tui.resume_cwd=current", CODEX_ID]
        );
        let h = launch_request(Harness::Hermes, "20260420_134853_5501ee", "/w/api").unwrap();
        assert_eq!(h.argv, vec!["hermes", "--resume", "20260420_134853_5501ee"]);
        let p = launch_request(Harness::Pi, CODEX_ID, "/w/api").unwrap();
        assert_eq!(p.argv, vec!["pi", "--session", CODEX_ID]);
        let a = launch_request(Harness::Antigravity, CLAUDE_SID, "/w/api").unwrap();
        assert_eq!(a.argv, vec!["agy", "--conversation", CLAUDE_SID]);
        for harness in Harness::ALL {
            assert!(shell_command(&launch_request(harness, CLAUDE_SID, "/w/api").unwrap()).is_ok());
        }
    }

    #[test]
    fn a_native_id_that_reads_as_a_flag_never_reaches_the_resume_argv() {
        for id in ["--dangerously-skip-permissions", "-c", ".x", "", "a b"] {
            for harness in Harness::ALL {
                let err = launch_request(harness, id, "/w/api").unwrap_err();
                assert!(
                    matches!(
                        err,
                        CommError::Validation {
                            field: "native_id",
                            ..
                        }
                    ),
                    "{id:?}"
                );
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let mut resolver = Resolver::new(tmp.path().to_path_buf());
        let rec = RunRecord::new(
            Harness::ClaudeCode,
            "--dangerously-skip-permissions".into(),
            tmp.path().to_string_lossy().into_owned(),
            Utc::now(),
        );
        assert_eq!(
            build_run(&mut resolver, rec, Utc::now()).resume_command,
            None
        );
    }

    fn transcript(cwd: &str, ts: &str, entry: &str) -> String {
        format!(
            "{}\n{}\n",
            format_args!(
                r#"{{"type":"user","cwd":"{cwd}","gitBranch":"main","entrypoint":"{entry}","timestamp":"{ts}","message":{{"content":"ship it"}}}}"#
            ),
            r#"{"type":"custom-title","customTitle":"ship-it"}"#
        )
    }

    #[test]
    fn refresh_builds_runs_from_a_fake_home() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let repo = home.join("src").join("api");
        std::fs::create_dir_all(&repo).unwrap();
        let repo_s = repo.to_str().unwrap();

        let proj = home.join(".claude/projects/-src-api");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(
            proj.join(format!("{CLAUDE_SID}.jsonl")),
            transcript(repo_s, "2026-11-27T10:00:00.000Z", "cli"),
        )
        .unwrap();
        std::fs::write(
            proj.join(format!("{OLD_SID}.jsonl")),
            transcript(repo_s, "2026-10-01T10:00:00.000Z", "cli"),
        )
        .unwrap();
        std::fs::write(
            proj.join(format!("{SDK_SID}.jsonl")),
            transcript(repo_s, "2026-11-27T10:00:00.000Z", "sdk-cli"),
        )
        .unwrap();

        // The test process itself stands in for a live Claude session.
        let me = std::process::id();
        let procs = procs::snapshot();
        let my_start = procs.get(&me).map(|p| p.lstart.clone()).unwrap_or_default();
        let sessions = home.join(".claude/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        for (sid, status) in [(CLAUDE_SID, "busy"), (LIVE_ONLY_SID, "idle")] {
            let pid_file = sessions.join(format!("{}-{me}.json", &sid[..8]));
            std::fs::write(
                pid_file,
                serde_json::json!({
                    "pid": me, "sessionId": sid, "cwd": repo_s,
                    "status": status, "procStart": my_start, "name": "s-new"
                })
                .to_string(),
            )
            .unwrap();
        }

        let codex_home = home.join(".codex");
        std::fs::create_dir_all(&codex_home).unwrap();
        let c = Connection::open(codex_home.join("state_5.sqlite")).unwrap();
        c.execute_batch(&format!(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT NOT NULL,
               created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, source TEXT NOT NULL,
               cwd TEXT NOT NULL, title TEXT NOT NULL, tokens_used INTEGER NOT NULL DEFAULT 0,
               archived INTEGER NOT NULL DEFAULT 0, git_branch TEXT, git_origin_url TEXT,
               name TEXT, thread_source TEXT);
             INSERT INTO threads VALUES ('{CODEX_ID}', '/nonexistent/r.jsonl', 1795000000,
               1795800000, 'cli', '/gone/billing', 'Fix billing', 1200, 1, 'main',
               'https://github.com/acme/billing.git', 'Fix billing', 'user');"
        ))
        .unwrap();
        drop(c);

        let hermes_home = home.join(".hermes");
        std::fs::create_dir_all(&hermes_home).unwrap();
        let h = Connection::open(hermes_home.join("state.db")).unwrap();
        h.execute_batch(&format!(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, source TEXT NOT NULL, started_at REAL NOT NULL,
               ended_at REAL, end_reason TEXT, parent_session_id TEXT, title TEXT, cwd TEXT);
             CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT,
               tool_calls TEXT, timestamp REAL);
             INSERT INTO sessions VALUES ('20261127_100000_abcdef', 'tui', 1795780800, NULL, NULL, NULL,
               NULL, '{repo_s}');
             INSERT INTO messages VALUES (1, '20261127_100000_abcdef', 'user', 'triage the inbox', NULL,
               1795780801);"
        ))
        .unwrap();
        drop(h);

        let pi_dir = home.join(".pi/agent/sessions/--src-api--");
        std::fs::create_dir_all(&pi_dir).unwrap();
        std::fs::write(
            pi_dir.join(format!("2026-11-27T10-00-00-000Z_{PI_ID}.jsonl")),
            format!(
                "{}\n{}\n",
                format_args!(r#"{{"type":"session","version":3,"id":"{PI_ID}","timestamp":"2026-11-27T10:00:00.000Z","cwd":"{repo_s}"}}"#),
                r#"{"type":"message","id":"a1","parentId":null,"timestamp":"2026-11-27T10:00:01.000Z","message":{"role":"user","content":"tidy the parser"}}"#
            ),
        )
        .unwrap();

        let now = Utc.with_ymd_and_hms(2026, 11, 28, 0, 0, 0).unwrap();
        let idx = AgentIndex::new(Paths::from_home(home));
        let runs = idx.refresh(now);
        let by_id: HashMap<&str, &AgentRun> = runs.iter().map(|r| (r.id.as_str(), r)).collect();

        let live = by_id[format!("claude:{CLAUDE_SID}").as_str()];
        assert_eq!(live.title, "ship-it");
        assert_eq!(live.project_key, "api");
        assert!(live.cwd_exists);
        if !my_start.is_empty() {
            assert_eq!(live.state, RunState::Running);
        }
        let command = live.resume_command.as_deref().unwrap();
        assert!(command.starts_with(&format!("cd '{repo_s}' && ")));
        assert!(command.ends_with(&format!(" && claude --resume {CLAUDE_SID}")));

        let old = by_id[format!("claude:{OLD_SID}").as_str()];
        assert!(old.stale);
        assert_eq!(old.state, RunState::Resumable);

        assert!(by_id[format!("claude:{SDK_SID}").as_str()].headless);

        if !my_start.is_empty() {
            let new = by_id[format!("claude:{LIVE_ONLY_SID}").as_str()];
            assert_eq!(new.title, "s-new");
            assert_eq!(new.state, RunState::Idle);
        }

        let codex = by_id[format!("codex:{CODEX_ID}").as_str()];
        assert_eq!(codex.project_key, "billing");
        assert_eq!(codex.state, RunState::Done);
        assert!(!codex.cwd_exists);
        assert_eq!(codex.resume_command, None);
        assert_eq!(codex.tokens, Some(1200));

        let hermes = by_id["hermes:20261127_100000_abcdef"];
        assert_eq!(hermes.title, "triage the inbox");
        assert_eq!(hermes.project_key, "api");
        let command = hermes.resume_command.as_deref().unwrap();
        assert!(command.starts_with(&format!("cd '{repo_s}' && ")));
        assert!(command.ends_with(" && hermes --resume 20261127_100000_abcdef"));

        let pi = by_id[format!("pi:{PI_ID}").as_str()];
        assert_eq!(pi.title, "tidy the parser");
        assert_eq!(pi.state, RunState::Resumable);

        let default_view = AgentIndex::list(&runs, ListOptions::default(), now);
        assert_eq!(
            default_view.hidden,
            Hidden {
                headless: 1,
                stale: 1
            }
        );
        assert!(default_view.runs.iter().all(|r| !r.headless && !r.stale));
        let all = AgentIndex::list(
            &runs,
            ListOptions {
                include_headless: true,
                include_stale: true,
            },
            now,
        );
        assert_eq!(all.runs.len(), runs.len());
    }

    #[test]
    fn reported_maps_follow_the_stable_compression_identity() {
        let mut rec = RunRecord::new(Harness::Hermes, "leaf".into(), "/w".into(), Utc::now());
        rec.identity = "root".into();
        let reported = SessionMap {
            source: "kernel".into(),
            goal: Some("Finish the compressed conversation".into()),
            ..SessionMap::default()
        };
        apply_reported(
            std::slice::from_mut(&mut rec),
            &HashMap::from([("hermes:root".into(), reported.clone())]),
        );
        let run = build_run(&mut Resolver::new("/nonexistent".into()), rec, Utc::now());
        assert_eq!(run.id, "hermes:root");
        assert_eq!(run.native_id, "leaf");
        assert_eq!(run.map, Some(reported));
    }

    #[test]
    fn newer_native_goals_replace_reported_status_and_summary() {
        use crate::codex::ThreadGoal;
        let reported = SessionMap {
            status: Some("done".into()),
            summary: Some("Old completion".into()),
            updated_at: Some(rfc3339(crate::adapter::from_ms(1_000))),
            ..SessionMap::default()
        };
        for status in ["paused", "budget_limited", "usage_limited"] {
            let goal = ThreadGoal {
                objective: "Finish the fix".into(),
                status: status.into(),
                updated_at_ms: 2_000,
            }
            .to_map();
            let merged = with_goal(&reported, &goal);
            assert_eq!(merged.status, goal.status, "{status}");
            assert_eq!(merged.summary, goal.summary, "{status}");
        }
    }

    #[test]
    fn a_codex_goal_stays_pinned_on_a_reported_map() {
        use crate::codex::ThreadGoal;
        use crate::model::MapStep;
        let at = |ms| rfc3339(crate::adapter::from_ms(ms));
        let goal = ThreadGoal {
            objective: "Ship the billing fix".into(),
            status: "complete".into(),
            updated_at_ms: 2_000,
        };
        let mut rec = RunRecord::new(Harness::Codex, "t1".into(), "/w".into(), Utc::now());
        rec.map = Some(goal.to_map());
        let reported = SessionMap {
            source: "kernel".into(),
            goal: Some("something else".into()),
            status: Some("active".into()),
            steps: vec![MapStep {
                text: "patch".into(),
                status: "in_progress".into(),
            }],
            updated_at: Some(at(1_000)),
            ..SessionMap::default()
        };
        let all = HashMap::from([("codex:t1".to_string(), reported)]);
        apply_reported(std::slice::from_mut(&mut rec), &all);
        let m = rec.map.as_ref().unwrap();
        assert_eq!(m.goal.as_deref(), Some("Ship the billing fix"));
        assert!(m.goal_pinned);
        assert_eq!(m.status.as_deref(), Some("done"), "the goal changed last");
        assert_eq!(m.steps.len(), 1);
        assert_eq!(rec.goal.as_deref(), Some("Ship the billing fix"));
    }

    #[test]
    fn launch_debounce() {
        let idx = Arc::new(AgentIndex::new(Paths::from_home(Path::new("/nonexistent"))));
        let claim = idx.claim_run("claude:x").unwrap();
        assert!(idx.claim_run("claude:x").is_none());
        claim.launched();
        drop(claim);
        assert!(idx.claim_run("claude:x").is_none());
        assert!(idx.claim_run("codex:y").is_some());
    }

    #[test]
    fn cancelled_queue_keeps_ownership_until_worker_exits() {
        let index = Arc::new(AgentIndex::with_adapters(Vec::new(), "/nonexistent".into()));
        let claim = index.claim_run("claude:x").unwrap();
        claim.queue();
        index.dequeue_gather("claude:x");
        assert!(claim.cancelled());
        assert!(index.gather_queue().is_empty());
        assert!(index.claim_run("claude:x").is_none());
        drop(claim);
        assert!(index.claim_run("claude:x").is_some());
    }

    #[test]
    fn failed_operation_releases_ownership_without_debouncing_retry() {
        let index = Arc::new(AgentIndex::with_adapters(Vec::new(), "/nonexistent".into()));
        drop(index.claim_run("claude:x").unwrap());
        assert!(index.claim_run("claude:x").is_some());
    }
}
