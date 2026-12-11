//! The agent network: which runs message or wait on which (spec § Agent
//! network).
//!
//! Claude Code transcripts record a cross-session message on both ends. The
//! sender's transcript holds a `SendMessage` tool call and a result with a
//! `msg_id`; the receiver's holds a `user` line whose `origin` is a `peer`
//! with the same `msg_id`. [`Network`] scans every top-level transcript in
//! full, incrementally by byte offset, on a background thread, and keeps
//! only those two records per file. Edges are resolved against the current
//! runs on every request.

use crate::claude::{config_dirs, read_registry, unique_subdirs};
use crate::jsonl::for_each_line;
use crate::model::{AgentRun, GraphAgent, GraphEdge, GraphResponse};
use crate::text::{clip, is_uuid};
use chrono::{DateTime, SecondsFormat, Utc};
use memchr::memmem;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Summaries are cut to this many characters.
const SUMMARY_MAX: usize = 120;
/// Later requests rescan files that grew at most this often.
const RESCAN_EVERY: Duration = Duration::from_secs(2);

/// A `SendMessage` call to another session.
#[derive(Debug, Clone)]
pub(crate) struct SendCall {
    /// The recipient, `uds:/…/<pid>.sock`.
    pub to: String,
    /// The call's `summary`, else its `message`, cut to 120 characters.
    pub text: String,
}

/// The `SendMessage` call in a `tool_use` block, when it targets a session.
pub(crate) fn send_call(block: &Value) -> Option<SendCall> {
    if block.get("type")?.as_str()? != "tool_use" || block.get("name")?.as_str()? != "SendMessage" {
        return None;
    }
    let input = block.get("input")?;
    let to = input.get("to")?.as_str()?;
    let session = input.get("recipient_kind").and_then(Value::as_str) == Some("session")
        || to.starts_with("uds:");
    if !session {
        return None;
    }
    let text = ["summary", "message"]
        .iter()
        .filter_map(|k| input.get(*k).and_then(Value::as_str))
        .find(|t| !t.trim().is_empty())
        .unwrap_or("");
    Some(SendCall {
        to: to.to_string(),
        text: clip(text, SUMMARY_MAX),
    })
}

/// The `msg_id` a `SendMessage` result line carries.
pub(crate) fn result_msg_id(line: &Value) -> Option<&str> {
    let r = line.get("toolUseResult")?;
    if r.get("success").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    r.get("msg_id")?.as_str().filter(|s| !s.is_empty())
}

/// The `tool_use_id`s of the `tool_result` blocks of a `user` line.
pub(crate) fn result_ids(line: &Value) -> impl Iterator<Item = &str> {
    content(line)
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
        .filter_map(|b| b.get("tool_use_id").and_then(Value::as_str))
}

/// A line's `message.content` blocks.
pub(crate) fn content(line: &Value) -> &[Value] {
    line.get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// One message as the sender's transcript records it.
#[derive(Debug, Clone)]
pub struct Sent {
    pub msg_id: String,
    /// The sending session id.
    pub session: String,
    pub to: String,
    pub text: String,
    pub at: String,
}

/// One message as the receiver's transcript records it.
#[derive(Debug, Clone)]
pub struct Received {
    pub msg_id: String,
    /// The receiving session id.
    pub session: String,
    /// The sender's session name.
    pub name: Option<String>,
    pub text: String,
    pub at: String,
}

/// Every message seen so far.
#[derive(Debug, Clone, Default)]
pub struct Messages {
    pub sent: Vec<Sent>,
    pub received: Vec<Received>,
    /// The first full scan finished.
    pub complete: bool,
}

#[derive(Default)]
struct FileScan {
    offset: u64,
    sent: Vec<Sent>,
    received: Vec<Received>,
    /// `SendMessage` calls without a result yet, by `tool_use_id`.
    pending: HashMap<String, (SendCall, String, String)>,
}

impl FileScan {
    fn ingest(&mut self, raw: &[u8], stem: &str) {
        if memmem::find(raw, b"\"SendMessage\"").is_none()
            && memmem::find(raw, b"\"msg_id\"").is_none()
        {
            return;
        }
        let Ok(line) = serde_json::from_slice::<Value>(raw) else {
            return;
        };
        let at = line
            .get("timestamp")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let session = line
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or(stem)
            .to_ascii_lowercase();
        if let Some(o) = line.get("origin") {
            let peer = o.get("kind").and_then(Value::as_str) == Some("peer");
            if let (true, Some(id)) = (peer, o.get("msg_id").and_then(Value::as_str)) {
                self.received.push(Received {
                    msg_id: id.to_string(),
                    session: session.clone(),
                    name: o.get("name").and_then(Value::as_str).map(str::to_string),
                    text: clip(
                        o.get("body").and_then(Value::as_str).unwrap_or_default(),
                        SUMMARY_MAX,
                    ),
                    at: at.to_string(),
                });
            }
        }
        for block in content(&line) {
            if let (Some(call), Some(id)) =
                (send_call(block), block.get("id").and_then(Value::as_str))
            {
                self.pending
                    .insert(id.to_string(), (call, session.clone(), at.to_string()));
            }
        }
        let Some(msg_id) = result_msg_id(&line) else {
            return;
        };
        for id in result_ids(&line) {
            if let Some((call, session, sent_at)) = self.pending.remove(id) {
                self.sent.push(Sent {
                    msg_id: msg_id.to_string(),
                    session,
                    to: call.to,
                    text: call.text,
                    at: sent_at,
                });
            }
        }
    }
}

/// Every top-level transcript under `home`'s Claude config dirs, as
/// `(path, session id)`. Sub-agent transcripts live deeper and are skipped.
pub(crate) fn transcript_files(home: &Path) -> Vec<(PathBuf, String)> {
    let config = config_dirs(home);
    let mut out = Vec::new();
    for root in unique_subdirs(&config, "projects") {
        let Ok(projects) = std::fs::read_dir(root) else {
            continue;
        };
        for project in projects.flatten() {
            let Ok(files) = std::fs::read_dir(project.path()) else {
                continue;
            };
            for file in files.flatten() {
                let path = file.path();
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                if path.extension().and_then(|e| e.to_str()) == Some("jsonl") && is_uuid(stem) {
                    let session = stem.to_ascii_lowercase();
                    out.push((path, session));
                }
            }
        }
    }
    out.sort();
    out
}

/// The live registry as `pid → session id`.
pub(crate) fn registry_pids(home: &Path) -> HashMap<u32, String> {
    let config = config_dirs(home);
    unique_subdirs(&config, "sessions")
        .iter()
        .flat_map(|d| read_registry(d))
        .map(|e| (e.pid, e.session_id.to_ascii_lowercase()))
        .collect()
}

#[derive(Default)]
struct Shared {
    files: Mutex<HashMap<PathBuf, FileScan>>,
    scanning: AtomicBool,
    started: AtomicBool,
    complete: AtomicBool,
    last_scan: Mutex<Option<Instant>>,
}

impl Shared {
    /// Read what every transcript gained since the last scan. The file map
    /// is locked only to take or return one file's state, so readers see
    /// partial results while a long scan runs.
    fn scan(&self, home: &Path) {
        if self.scanning.swap(true, Ordering::SeqCst) {
            return;
        }
        let files = transcript_files(home);
        for (path, stem) in &files {
            let mut state = self
                .files
                .lock()
                .expect("network lock")
                .remove(path)
                .unwrap_or_default();
            let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            if len < state.offset {
                state = FileScan::default();
            }
            if len > state.offset {
                match for_each_line(path, state.offset, |_, l| state.ingest(l, stem)) {
                    Ok(end) => state.offset = end,
                    Err(e) => {
                        tracing::debug!(path = %path.display(), error = %e, "skip transcript");
                    }
                }
            }
            self.files
                .lock()
                .expect("network lock")
                .insert(path.clone(), state);
        }
        let live: BTreeSet<&PathBuf> = files.iter().map(|(p, _)| p).collect();
        self.files
            .lock()
            .expect("network lock")
            .retain(|p, _| live.contains(p));
        *self.last_scan.lock().expect("network lock") = Some(Instant::now());
        self.complete.store(true, Ordering::SeqCst);
        self.scanning.store(false, Ordering::SeqCst);
    }

    fn snapshot(&self) -> Messages {
        let files = self.files.lock().expect("network lock");
        let mut m = Messages {
            complete: self.complete.load(Ordering::SeqCst),
            ..Messages::default()
        };
        for f in files.values() {
            m.sent.extend(f.sent.iter().cloned());
            m.received.extend(f.received.iter().cloned());
        }
        m
    }
}

/// Incremental scanner of every Claude Code transcript's messages.
pub struct Network {
    home: PathBuf,
    shared: Arc<Shared>,
}

impl Network {
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            shared: Arc::default(),
        }
    }

    /// The messages known now. The first call starts the full scan on a
    /// background thread and returns what it has found so far; later calls
    /// rescan files that grew, at most once per 2 s.
    pub fn messages(&self) -> Messages {
        if !self.shared.started.swap(true, Ordering::SeqCst) {
            let shared = Arc::clone(&self.shared);
            let home = self.home.clone();
            let spawned = std::thread::Builder::new()
                .name("agents-network".into())
                .spawn(move || shared.scan(&home));
            if spawned.is_err() {
                self.shared.scan(&self.home);
            }
        } else if self.shared.complete.load(Ordering::SeqCst) {
            let due = self
                .shared
                .last_scan
                .lock()
                .expect("network lock")
                .is_none_or(|t| t.elapsed() >= RESCAN_EVERY);
            if due {
                self.shared.scan(&self.home);
            }
        }
        self.shared.snapshot()
    }

    /// The messages known now, without starting or advancing a scan.
    pub fn peek(&self) -> Messages {
        self.shared.snapshot()
    }

    /// Scan on the calling thread until every file is read (tests).
    #[cfg(test)]
    pub(crate) fn scan_now(&self) {
        self.shared.started.store(true, Ordering::SeqCst);
        self.shared.scan(&self.home);
    }
}

/// Runs and live sessions, for resolving who a message or hand-off names.
pub(crate) struct Directory<'a> {
    runs: HashMap<&'a str, &'a AgentRun>,
    all: &'a [AgentRun],
    pids: &'a HashMap<u32, String>,
}

/// Recipients that mean the operator or the run itself: hand-offs to them
/// are not edges between agents.
const OPERATOR_OR_SELF: [&str; 7] = [
    "operator",
    "me",
    "you",
    "user",
    "human",
    "self",
    "this session",
];

/// Whether a hand-off `who` names the operator or the run itself, such as
/// `me` or `claude (this session)`.
fn operator_or_self(who: &str) -> bool {
    let w = who.to_lowercase();
    OPERATOR_OR_SELF.contains(&w.as_str()) || w.contains("(this session)")
}

/// The name a hand-off `who` gives another agent: without a leading `@`,
/// a trailing ` [<ref>]` (`s-deploy [3fa9c1]`) and a trailing ` session`.
/// None when it names the operator or the run itself.
pub(crate) fn handoff_recipient(who: &str) -> Option<&str> {
    let mut w = who.trim().trim_start_matches('@').trim();
    if operator_or_self(w) {
        return None;
    }
    if let Some(open) = w.rfind(" [").filter(|_| w.ends_with(']')) {
        w = w[..open].trim_end();
    }
    if w.len() > " session".len() && w.to_ascii_lowercase().ends_with(" session") {
        w = w[..w.len() - " session".len()].trim_end();
    }
    (!w.is_empty()).then_some(w)
}

/// A name as hand-offs and messages write it: no `@`, any case.
fn same_name(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().trim_start_matches('@').to_ascii_lowercase();
    !norm(a).is_empty() && norm(a) == norm(b)
}

impl<'a> Directory<'a> {
    pub(crate) fn new(runs: &'a [AgentRun], pids: &'a HashMap<u32, String>) -> Self {
        Self {
            runs: runs.iter().map(|r| (r.id.as_str(), r)).collect(),
            all: runs,
            pids,
        }
    }

    pub(crate) fn run(&self, id: &str) -> Option<&'a AgentRun> {
        self.runs.get(id).copied()
    }

    pub(crate) fn session_run(&self, session: &str) -> Option<&'a AgentRun> {
        self.run(&format!("claude:{}", session.to_ascii_lowercase()))
    }

    /// The most recently updated run named `name`.
    pub(crate) fn by_name(&self, name: &str, claude_only: bool) -> Option<&'a AgentRun> {
        self.all
            .iter()
            .filter(|r| !claude_only || r.id.starts_with("claude:"))
            .filter(|r| r.name.as_deref().is_some_and(|n| same_name(n, name)))
            .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
    }

    /// The run behind a `uds:/…/<pid>.sock` address, through the registry.
    pub(crate) fn by_socket(&self, uds: &str) -> Option<&'a AgentRun> {
        let file = Path::new(uds).file_name()?.to_str()?;
        let pid: u32 = file.strip_suffix(".sock")?.parse().ok()?;
        self.session_run(self.pids.get(&pid)?)
    }
}

/// A resolved message.
#[derive(Debug, Clone)]
pub(crate) struct Link {
    pub msg_id: String,
    pub from: String,
    pub to: String,
    pub at: String,
    pub text: String,
}

#[derive(Debug, Default)]
pub(crate) struct Resolution {
    pub links: Vec<Link>,
    pub unresolved: usize,
}

/// Pair messages by `msg_id` and resolve both ends to runs (spec § Agent
/// network, rules 1 and 2).
pub(crate) fn resolve_messages(msgs: &Messages, dir: &Directory) -> Resolution {
    let mut sent: HashMap<&str, &Sent> = HashMap::new();
    for s in &msgs.sent {
        sent.entry(&s.msg_id).or_insert(s);
    }
    let mut received: HashMap<&str, &Received> = HashMap::new();
    for r in &msgs.received {
        received.entry(&r.msg_id).or_insert(r);
    }
    // The session behind each socket, learned from messages both ends
    // recorded; a socket seen with two sessions (a reused pid) is dropped.
    let mut sockets: HashMap<&str, Option<&str>> = HashMap::new();
    for (id, s) in &sent {
        if let Some(r) = received.get(id) {
            sockets
                .entry(s.to.as_str())
                .and_modify(|known| {
                    if *known != Some(r.session.as_str()) {
                        *known = None;
                    }
                })
                .or_insert(Some(r.session.as_str()));
        }
    }
    let ids: BTreeSet<&str> = sent.keys().chain(received.keys()).copied().collect();
    let mut out = Resolution::default();
    for id in ids {
        let (s, r) = (sent.get(id), received.get(id));
        let from = match (s, r) {
            (Some(s), _) => dir.session_run(&s.session),
            (None, Some(r)) => r.name.as_deref().and_then(|n| dir.by_name(n, true)),
            (None, None) => None,
        };
        let to = match (s, r) {
            (_, Some(r)) => dir.session_run(&r.session),
            (Some(s), None) => sockets
                .get(s.to.as_str())
                .copied()
                .flatten()
                .and_then(|session| dir.session_run(session))
                .or_else(|| dir.by_socket(&s.to)),
            (None, None) => None,
        };
        let (Some(from), Some(to)) = (from, to) else {
            out.unresolved += 1;
            continue;
        };
        if from.id == to.id {
            continue;
        }
        let (at, text) = match (s, r) {
            (Some(s), _) => (s.at.clone(), s.text.clone()),
            (None, Some(r)) => (r.at.clone(), r.text.clone()),
            (None, None) => continue,
        };
        out.links.push(Link {
            msg_id: id.to_string(),
            from: from.id.clone(),
            to: to.id.clone(),
            at,
            text,
        });
    }
    out
}

struct Acc {
    count: u32,
    first_at: String,
    last_at: String,
    summary: String,
}

#[derive(Default)]
struct Edges(HashMap<(String, String, &'static str), Acc>);

impl Edges {
    fn add(&mut self, from: &str, to: &str, kind: &'static str, at: &str, text: &str) {
        let key = (from.to_string(), to.to_string(), kind);
        let acc = self.0.entry(key).or_insert_with(|| Acc {
            count: 0,
            first_at: at.to_string(),
            last_at: at.to_string(),
            summary: String::new(),
        });
        acc.count += 1;
        if at < acc.first_at.as_str() {
            acc.first_at = at.to_string();
        }
        if at >= acc.last_at.as_str() || acc.summary.is_empty() {
            acc.last_at = at.to_string();
            acc.summary = clip(text, SUMMARY_MAX);
        }
    }
}

/// Assemble the network from `runs` and the scanned `msgs` (spec § Agent
/// network, rules 3 and 4).
pub(crate) fn build_graph(
    runs: &[AgentRun],
    msgs: &Messages,
    pids: &HashMap<u32, String>,
    now: DateTime<Utc>,
) -> GraphResponse {
    let dir = Directory::new(runs, pids);
    let resolved = resolve_messages(msgs, &dir);
    let mut edges = Edges::default();
    for l in &resolved.links {
        edges.add(&l.from, &l.to, "message", &l.at, &l.text);
    }

    let mut agents: Vec<GraphAgent> = Vec::new();
    for run in runs {
        let Some(map) = &run.map else { continue };
        let at = map.updated_at.as_deref().unwrap_or(&run.updated_at);
        for h in &map.handoffs {
            let Some(who) = handoff_recipient(&h.who) else {
                continue;
            };
            let to = match dir.by_name(who, false) {
                Some(t) if t.id == run.id => continue,
                Some(t) => t.id.clone(),
                None => {
                    let id = format!("who:{}", who.to_ascii_lowercase());
                    if !agents.iter().any(|a| a.id == id) {
                        agents.push(GraphAgent {
                            id: id.clone(),
                            label: who.to_string(),
                        });
                    }
                    id
                }
            };
            edges.add(&run.id, &to, "handoff", at, &h.action);
        }
    }

    let mut out: Vec<GraphEdge> = edges
        .0
        .into_iter()
        .map(|((from, to, kind), a)| GraphEdge {
            from,
            to,
            kind: kind.to_string(),
            count: a.count,
            first_at: a.first_at,
            last_at: a.last_at,
            summary: a.summary,
        })
        .collect();
    out.sort_by(|a, b| {
        b.last_at
            .cmp(&a.last_at)
            .then_with(|| (&a.from, &a.to, &a.kind).cmp(&(&b.from, &b.to, &b.kind)))
    });

    let ends: BTreeSet<&str> = out
        .iter()
        .flat_map(|e| [e.from.as_str(), e.to.as_str()])
        .collect();
    let listed = runs
        .iter()
        .filter(|r| ends.contains(r.id.as_str()))
        .map(|r| AgentRun {
            map: None,
            links: crate::index::run_links(r),
            ..r.clone()
        })
        .collect();
    agents.retain(|a| ends.contains(a.id.as_str()));
    GraphResponse {
        generated_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
        complete: msgs.complete,
        runs: listed,
        agents,
        edges: out,
        unresolved: resolved.unresolved,
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use crate::model::{AgentRun, Harness, MapHandoff, RunState, SessionMap};

    pub fn run(id: &str, name: &str, updated_at: &str) -> AgentRun {
        AgentRun {
            id: id.into(),
            harness: if id.starts_with("codex:") {
                Harness::Codex
            } else {
                Harness::ClaudeCode
            },
            native_id: id.split_once(':').map(|x| x.1).unwrap_or(id).into(),
            title: format!("title {name}"),
            name: (!name.is_empty()).then(|| name.into()),
            project_key: "p".into(),
            cwd: "/w".into(),
            cwd_exists: false,
            worktree: None,
            checkout: None,
            git_branch: None,
            goal: None,
            progress: None,
            map: None,
            links: None,
            last_prompt: None,
            pr: None,
            cost_usd: None,
            tokens: None,
            model: None,
            started_at: updated_at.into(),
            updated_at: updated_at.into(),
            headless: false,
            archived: false,
            stale: false,
            live: None,
            state: RunState::Idle,
            resume_command: None,
        }
    }

    pub fn handoff(who: &str, action: &str) -> MapHandoff {
        MapHandoff {
            who: who.into(),
            kind: "task".into(),
            action: action.into(),
            why: None,
            n: None,
            pinned: false,
        }
    }

    pub fn map_with(handoffs: Vec<MapHandoff>) -> SessionMap {
        SessionMap {
            source: "kernel".into(),
            handoffs,
            ..SessionMap::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    const A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
    const B: &str = "bbbbbbbb-0000-4000-8000-000000000002";
    const C: &str = "cccccccc-0000-4000-8000-000000000003";

    fn send_line(sid: &str, tool_id: &str, to: &str, summary: &str, at: &str) -> String {
        serde_json::json!({
            "type": "assistant", "sessionId": sid, "timestamp": at,
            "message": {"content": [{"type": "tool_use", "name": "SendMessage", "id": tool_id,
                "input": {"to": to, "summary": summary, "message": "long body", "recipient_kind": "session"}}]}
        })
        .to_string()
    }

    fn result_line(sid: &str, tool_id: &str, msg_id: &str, at: &str) -> String {
        serde_json::json!({
            "type": "user", "sessionId": sid, "timestamp": at,
            "message": {"content": [{"type": "tool_result", "tool_use_id": tool_id}]},
            "toolUseResult": {"success": true, "msg_id": msg_id, "message": "long body"}
        })
        .to_string()
    }

    fn peer_line(sid: &str, msg_id: &str, name: &str, body: &str, at: &str) -> String {
        serde_json::json!({
            "type": "user", "sessionId": sid, "timestamp": at,
            "origin": {"kind": "peer", "from": "uds:/tmp/cc-socks/9.sock", "verifiedPeerPid": 9,
                "msg_id": msg_id, "name": name, "body": body},
            "message": {"content": "Another Claude session sent a message: x"}
        })
        .to_string()
    }

    fn write(home: &Path, sid: &str, lines: &[String]) {
        let dir = home.join(".claude/projects/-w");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{sid}.jsonl")), lines.join("\n") + "\n").unwrap();
    }

    fn runs() -> Vec<AgentRun> {
        vec![
            run(&format!("claude:{A}"), "alpha", "2026-12-10T08:00:00.000Z"),
            run(&format!("claude:{B}"), "beta", "2026-12-10T08:30:00.000Z"),
            run(&format!("claude:{C}"), "beta", "2026-12-09T08:30:00.000Z"),
        ]
    }

    fn scan(home: &Path) -> Messages {
        let n = Network::new(home.to_path_buf());
        n.scan_now();
        n.peek()
    }

    #[test]
    fn pairs_a_message_across_two_transcripts() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            A,
            &[
                send_line(
                    A,
                    "t1",
                    "uds:/tmp/cc-socks/77.sock",
                    "Hold publishing",
                    "2026-12-10T08:00:00.000Z",
                ),
                result_line(A, "t1", "m1", "2026-12-10T08:00:01.000Z"),
            ],
        );
        write(
            tmp.path(),
            B,
            &[peer_line(
                B,
                "m1",
                "alpha",
                "long body",
                "2026-12-10T08:00:02.000Z",
            )],
        );
        let msgs = scan(tmp.path());
        assert!(msgs.complete);
        let runs = runs();
        let g = build_graph(&runs, &msgs, &HashMap::new(), Utc::now());
        assert_eq!(g.unresolved, 0);
        assert_eq!(g.edges.len(), 1);
        let e = &g.edges[0];
        assert_eq!(
            (e.from.as_str(), e.to.as_str()),
            (
                format!("claude:{A}").as_str(),
                format!("claude:{B}").as_str()
            )
        );
        assert_eq!(e.kind, "message");
        assert_eq!(e.summary, "Hold publishing");
        assert_eq!(g.runs.len(), 2);
    }

    #[test]
    fn sender_only_resolves_through_a_socket_another_message_paired() {
        let tmp = tempfile::tempdir().unwrap();
        let sock = "uds:/tmp/cc-socks/77.sock";
        write(
            tmp.path(),
            A,
            &[
                send_line(A, "t1", sock, "First", "2026-12-10T08:00:00.000Z"),
                result_line(A, "t1", "m1", "2026-12-10T08:00:01.000Z"),
                send_line(A, "t2", sock, "Second", "2026-12-10T08:05:00.000Z"),
                result_line(A, "t2", "m2", "2026-12-10T08:05:01.000Z"),
            ],
        );
        write(
            tmp.path(),
            B,
            &[peer_line(
                B,
                "m1",
                "alpha",
                "First",
                "2026-12-10T08:00:02.000Z",
            )],
        );
        let g = build_graph(&runs(), &scan(tmp.path()), &HashMap::new(), Utc::now());
        assert_eq!(g.unresolved, 0);
        assert_eq!(g.edges.len(), 1);
        assert_eq!(g.edges[0].to, format!("claude:{B}"));
        assert_eq!(g.edges[0].count, 2);
    }

    #[test]
    fn a_socket_seen_with_two_sessions_resolves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let sock = "uds:/tmp/cc-socks/77.sock";
        write(
            tmp.path(),
            A,
            &[
                send_line(A, "t1", sock, "To beta", "2026-12-10T08:00:00.000Z"),
                result_line(A, "t1", "m1", "2026-12-10T08:00:01.000Z"),
                send_line(A, "t2", sock, "To gamma", "2026-12-10T09:00:00.000Z"),
                result_line(A, "t2", "m2", "2026-12-10T09:00:01.000Z"),
                send_line(A, "t3", sock, "Lost", "2026-12-10T10:00:00.000Z"),
                result_line(A, "t3", "m3", "2026-12-10T10:00:01.000Z"),
            ],
        );
        write(
            tmp.path(),
            B,
            &[peer_line(
                B,
                "m1",
                "alpha",
                "To beta",
                "2026-12-10T08:00:02.000Z",
            )],
        );
        write(
            tmp.path(),
            C,
            &[peer_line(
                C,
                "m2",
                "alpha",
                "To gamma",
                "2026-12-10T09:00:02.000Z",
            )],
        );
        let g = build_graph(&runs(), &scan(tmp.path()), &HashMap::new(), Utc::now());
        assert_eq!(g.unresolved, 1);
        assert_eq!(g.edges.len(), 2);
    }

    #[test]
    fn sender_only_resolves_through_the_live_registry() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            A,
            &[
                send_line(
                    A,
                    "t1",
                    "uds:/tmp/cc-socks/77.sock",
                    "Ping",
                    "2026-12-10T08:00:00.000Z",
                ),
                result_line(A, "t1", "m1", "2026-12-10T08:00:01.000Z"),
            ],
        );
        let sessions = tmp.path().join(".claude/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            sessions.join("77.json"),
            serde_json::json!({"pid": 77, "sessionId": B}).to_string(),
        )
        .unwrap();
        let pids = registry_pids(tmp.path());
        let runs = runs();
        let g = build_graph(&runs, &scan(tmp.path()), &pids, Utc::now());
        assert_eq!(g.edges.len(), 1);
        assert_eq!(g.edges[0].to, format!("claude:{B}"));

        let none = build_graph(&runs, &scan(tmp.path()), &HashMap::new(), Utc::now());
        assert!(none.edges.is_empty());
        assert_eq!(none.unresolved, 1);
    }

    #[test]
    fn receiver_only_resolves_the_newest_run_with_the_sender_name() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            A,
            &[peer_line(
                A,
                "m9",
                "beta",
                "Reply with body",
                "2026-12-10T09:00:00.000Z",
            )],
        );
        let runs = runs();
        let g = build_graph(&runs, &scan(tmp.path()), &HashMap::new(), Utc::now());
        assert_eq!(g.edges.len(), 1);
        assert_eq!(g.edges[0].from, format!("claude:{B}"), "B is newer than C");
        assert_eq!(g.edges[0].to, format!("claude:{A}"));
        assert_eq!(g.edges[0].summary, "Reply with body");

        let lonely = vec![runs[0].clone()];
        let g = build_graph(&lonely, &scan(tmp.path()), &HashMap::new(), Utc::now());
        assert_eq!((g.edges.len(), g.unresolved), (0, 1));
    }

    #[test]
    fn aggregates_edges_and_cuts_the_summary() {
        let tmp = tempfile::tempdir().unwrap();
        let long = "x".repeat(300);
        write(
            tmp.path(),
            A,
            &[
                send_line(
                    A,
                    "t1",
                    "uds:/tmp/cc-socks/77.sock",
                    "first",
                    "2026-12-10T08:00:00.000Z",
                ),
                result_line(A, "t1", "m1", "2026-12-10T08:00:01.000Z"),
                send_line(
                    A,
                    "t2",
                    "uds:/tmp/cc-socks/77.sock",
                    &long,
                    "2026-12-10T09:00:00.000Z",
                ),
                result_line(A, "t2", "m2", "2026-12-10T09:00:01.000Z"),
            ],
        );
        write(
            tmp.path(),
            B,
            &[
                peer_line(B, "m1", "alpha", "b", "2026-12-10T08:00:02.000Z"),
                peer_line(B, "m2", "alpha", "b", "2026-12-10T09:00:02.000Z"),
            ],
        );
        let runs = runs();
        let g = build_graph(&runs, &scan(tmp.path()), &HashMap::new(), Utc::now());
        let e = &g.edges[0];
        assert_eq!(e.count, 2);
        assert_eq!(e.first_at, "2026-12-10T08:00:00.000Z");
        assert_eq!(e.last_at, "2026-12-10T09:00:00.000Z");
        assert_eq!(e.summary.chars().count(), 120);
        assert!(e.summary.ends_with('…'));
    }

    #[test]
    fn a_send_without_a_result_is_not_a_message() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            A,
            &[send_line(
                A,
                "t1",
                "uds:/tmp/cc-socks/77.sock",
                "lost",
                "2026-12-10T08:00:00.000Z",
            )],
        );
        let msgs = scan(tmp.path());
        assert!(msgs.sent.is_empty());
    }

    #[test]
    fn operator_and_self_references_are_not_agents() {
        for who in [
            "Operator",
            "me",
            "You",
            "claude (this session)",
            "this session",
        ] {
            assert!(operator_or_self(who), "{who}");
        }
        for who in ["codex", "s-deploy", "release owner"] {
            assert!(!operator_or_self(who), "{who}");
        }
    }

    #[test]
    fn handoff_recipients_drop_the_ref_and_session_suffixes() {
        assert_eq!(handoff_recipient("@s-deploy [3fa9c1]"), Some("s-deploy"));
        assert_eq!(handoff_recipient("api session"), Some("api"));
        assert_eq!(handoff_recipient("Session"), Some("Session"));
        assert_eq!(
            handoff_recipient("codex (chain-sha384)"),
            Some("codex (chain-sha384)")
        );
        assert_eq!(handoff_recipient("claude (this session)"), None);
        assert_eq!(handoff_recipient("  "), None);
    }

    #[test]
    fn handoffs_resolve_to_runs_then_agents_and_skip_the_operator() {
        let mut runs = runs();
        runs[0].map = Some(map_with(vec![
            handoff("operator", "Approve"),
            handoff("@Beta", "Review the migration"),
            handoff("codex", "Implement it"),
            handoff("Codex", "Implement more"),
        ]));
        let g = build_graph(&runs, &Messages::default(), &HashMap::new(), Utc::now());
        assert_eq!(g.edges.len(), 2);
        let to_beta = g
            .edges
            .iter()
            .find(|e| e.to == format!("claude:{B}"))
            .unwrap();
        assert_eq!(to_beta.kind, "handoff");
        assert_eq!(to_beta.summary, "Review the migration");
        let to_codex = g.edges.iter().find(|e| e.to == "who:codex").unwrap();
        assert_eq!(to_codex.count, 2);
        assert_eq!(
            g.agents,
            vec![GraphAgent {
                id: "who:codex".into(),
                label: "codex".into()
            }]
        );
        assert!(g.runs.iter().all(|r| r.map.is_none()));
    }

    #[test]
    fn rescans_only_what_a_file_gained() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            A,
            &[peer_line(
                A,
                "m1",
                "beta",
                "one",
                "2026-12-10T08:00:00.000Z",
            )],
        );
        let n = Network::new(tmp.path().to_path_buf());
        n.scan_now();
        assert_eq!(n.peek().received.len(), 1);
        let path = tmp.path().join(format!(".claude/projects/-w/{A}.jsonl"));
        let mut body = std::fs::read_to_string(&path).unwrap();
        body.push_str(&peer_line(
            A,
            "m2",
            "beta",
            "two",
            "2026-12-10T08:01:00.000Z",
        ));
        body.push('\n');
        std::fs::write(&path, body).unwrap();
        n.scan_now();
        assert_eq!(n.peek().received.len(), 2);
    }
}
