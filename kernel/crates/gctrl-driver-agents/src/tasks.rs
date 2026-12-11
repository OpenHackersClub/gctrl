//! One run's task graph (spec § Task graph): goal, steps, tasks, sub-agents,
//! peers, hand-offs and GitHub refs.
//!
//! Goal, steps, hand-offs and refs come from the run's session map, so every
//! harness has them. For Claude Code the transcript adds tasks, sub-agents
//! and messages sent, and times each step. [`TaskCache`] parses a transcript
//! once and then only the lines appended since.

use crate::captures::{CaptureScan, CodexScan, FileCand, Roots, MAX_CAPTURES, NAME_MAX};
use crate::jsonl::for_each_line;
use crate::model::{AgentRun, Capture, MapStep, TaskEdge, TaskGraph, TaskNode, Truncated};
use crate::network::{
    content, resolve_messages, result_ids, result_msg_id, send_call, transcript_files, Directory,
    Messages,
};
use crate::text::clip;
use memchr::memmem;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Most tasks, and most sub-agents, a graph keeps: the newest.
const KEEP: usize = 200;
/// Most transcripts whose parse state stays cached.
const CACHE_MAX: usize = 32;

/// A transcript line is parsed only when it holds one of these.
const MARKERS: [&[u8]; 8] = [
    b"\"TaskCreate\"",
    b"\"TaskUpdate\"",
    b"\"name\":\"Agent\"",
    b"\"agentId\"",
    b"\"SendMessage\"",
    b"session-map__update",
    b"\"msg_id\"",
    b"\"task\":{",
];

#[derive(Debug, Clone, Default)]
struct TaskRec {
    id: String,
    subject: String,
    description: String,
    status: Option<String>,
    blocked_by: Vec<String>,
    step: Option<String>,
    deleted: bool,
}

#[derive(Debug, Clone, Default)]
struct SubRec {
    tool_use_id: String,
    description: String,
    agent_type: String,
    at: Option<String>,
    step: Option<String>,
    agent_id: Option<String>,
    status: Option<String>,
    duration_ms: Option<u64>,
    tokens: Option<u64>,
}

#[derive(Debug, Clone, Default)]
struct SendRec {
    msg_id: String,
    to: String,
    step: Option<String>,
}

/// What a transcript says about one run's work, folded line by line.
#[derive(Debug, Default)]
pub struct TaskState {
    offset: u64,
    tasks: Vec<TaskRec>,
    task_ix: HashMap<String, usize>,
    pending_create: HashMap<String, Option<String>>,
    subs: Vec<SubRec>,
    sub_ix: HashMap<String, usize>,
    pending_send: HashMap<String, (String, Option<String>)>,
    sends: Vec<SendRec>,
    /// The step in progress after the latest session-map update.
    current_step: Option<String>,
    /// Step text → (first `in_progress`, first `completed`).
    step_times: HashMap<String, (Option<String>, Option<String>)>,
    /// Every step text a session-map update listed, by first appearance.
    plan_order: Vec<String>,
    /// Step text → the last status an update gave it.
    last_status: HashMap<String, String>,
    /// Images in the main transcript.
    caps: CaptureScan,
    /// Images in each sub-agent transcript, by agentId.
    sub_caps: HashMap<String, CaptureScan>,
}

fn id_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn norm(text: &str) -> String {
    clip(text, 200)
}

impl TaskState {
    fn task(&mut self, id: &str) -> &mut TaskRec {
        let ix = match self.task_ix.get(id) {
            Some(i) => *i,
            None => {
                self.tasks.push(TaskRec {
                    id: id.to_string(),
                    step: self.current_step.clone(),
                    ..TaskRec::default()
                });
                self.task_ix.insert(id.to_string(), self.tasks.len() - 1);
                self.tasks.len() - 1
            }
        };
        &mut self.tasks[ix]
    }

    fn ingest(&mut self, offset: u64, raw: &[u8]) {
        let captures = self.caps.wants(raw);
        if !captures && !MARKERS.iter().any(|m| memmem::find(raw, m).is_some()) {
            return;
        }
        let Ok(line) = serde_json::from_slice::<Value>(raw) else {
            return;
        };
        let at = line
            .get("timestamp")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty());
        for block in content(&line) {
            if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                self.tool_use(block, at);
            }
        }
        self.tool_results(&line);
        let step = self.current_step.clone();
        self.caps.ingest("main", offset, &line, step.as_deref());
    }

    fn tool_use(&mut self, block: &Value, at: Option<&str>) {
        let name = block.get("name").and_then(Value::as_str).unwrap_or("");
        let id = block.get("id").and_then(Value::as_str).unwrap_or("");
        let input = block.get("input").unwrap_or(&Value::Null);
        if name.ends_with("session-map__update") {
            self.map_update(input, at);
        } else if name == "TaskCreate" {
            self.pending_create
                .insert(id.to_string(), self.current_step.clone());
        } else if name == "TaskUpdate" {
            self.task_update(input);
        } else if name == "Agent" {
            self.sub_ix.insert(id.to_string(), self.subs.len());
            let text = |k: &str| {
                input
                    .get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            self.subs.push(SubRec {
                tool_use_id: id.to_string(),
                description: text("description"),
                agent_type: text("subagent_type"),
                at: at.map(str::to_string),
                step: self.current_step.clone(),
                ..SubRec::default()
            });
        } else if let Some(call) = send_call(block) {
            self.pending_send
                .insert(id.to_string(), (call.to, self.current_step.clone()));
        }
    }

    fn map_update(&mut self, input: &Value, at: Option<&str>) {
        let Some(steps) = input.get("steps").and_then(Value::as_array) else {
            return;
        };
        self.current_step = None;
        for s in steps {
            let text = s.get("text").and_then(Value::as_str).unwrap_or_default();
            let status = s.get("status").and_then(Value::as_str).unwrap_or_default();
            let key = norm(text);
            if !self.plan_order.contains(&key) {
                self.plan_order.push(key.clone());
            }
            self.last_status.insert(key.clone(), status.to_string());
            let times = self.step_times.entry(key.clone()).or_default();
            let stamp = at.map(str::to_string);
            match status {
                "in_progress" => {
                    if times.0.is_none() {
                        times.0 = stamp;
                    }
                    self.current_step.get_or_insert(key);
                }
                "completed" if times.1.is_none() => times.1 = stamp,
                _ => {}
            }
        }
        // With no step in progress, work goes to the next one due, as the
        // board's `progress.current_step` reads it.
        if self.current_step.is_none() {
            self.current_step = steps
                .iter()
                .find(|s| s.get("status").and_then(Value::as_str) == Some("pending"))
                .and_then(|s| s.get("text").and_then(Value::as_str))
                .map(norm);
        }
    }

    fn task_update(&mut self, input: &Value) {
        let Some(id) = input.get("taskId").and_then(id_text) else {
            return;
        };
        if let Some(status) = input.get("status").and_then(Value::as_str) {
            let t = self.task(&id);
            t.status = Some(status.to_string());
            t.deleted = status == "deleted";
        }
        let ids = |k: &str| -> Vec<String> {
            input
                .get(k)
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(id_text).collect())
                .unwrap_or_default()
        };
        for blocker in ids("addBlockedBy") {
            let t = self.task(&id);
            if !t.blocked_by.contains(&blocker) {
                t.blocked_by.push(blocker);
            }
        }
        for blocked in ids("addBlocks") {
            let t = self.task(&blocked);
            if !t.blocked_by.contains(&id) {
                t.blocked_by.push(id.clone());
            }
        }
    }

    fn tool_results(&mut self, line: &Value) {
        let result = line.get("toolUseResult").unwrap_or(&Value::Null);
        for tool_id in result_ids(line) {
            if let Some(step) = self.pending_create.remove(tool_id) {
                if let Some(task) = result.get("task") {
                    let Some(id) = task.get("id").and_then(id_text) else {
                        continue;
                    };
                    let text = |k: &str| {
                        task.get(k)
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    };
                    let rec = self.task(&id);
                    rec.subject = text("subject");
                    rec.description = text("description");
                    rec.step = step;
                }
            } else if let Some(i) = self.sub_ix.get(tool_id).copied() {
                let sub = &mut self.subs[i];
                sub.agent_id = result.get("agentId").and_then(id_text);
                sub.status = result
                    .get("status")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                sub.duration_ms = result.get("totalDurationMs").and_then(Value::as_u64);
                sub.tokens = result.get("totalTokens").and_then(Value::as_u64);
            } else if let Some((to, step)) = self.pending_send.remove(tool_id) {
                if let Some(msg_id) = result_msg_id(line) {
                    self.sends.push(SendRec {
                        msg_id: msg_id.to_string(),
                        to,
                        step,
                    });
                }
            }
        }
    }

    /// Fold the lines `path` gained since the last parse.
    fn refresh(&mut self, path: &Path) -> std::io::Result<()> {
        let len = std::fs::metadata(path)?.len();
        if len < self.offset {
            *self = Self::default();
        }
        if len > self.offset {
            let mut offset = self.offset;
            offset = for_each_line(path, offset, |o, l| self.ingest(o, l))?;
            self.offset = offset;
        }
        Ok(())
    }

    /// Fold the lines the sub-agent transcripts of `agents` gained, for
    /// their images. Files are read on up to eight threads: a long session
    /// has dozens of them.
    fn refresh_subs(&mut self, dir: &Path, agents: Vec<String>) {
        let mut work: Vec<(String, CaptureScan)> = agents
            .into_iter()
            .map(|a| {
                let scan = self.sub_caps.remove(&a).unwrap_or_default();
                (a, scan)
            })
            .collect();
        let per = work.len().div_ceil(8).max(1);
        std::thread::scope(|scope| {
            for chunk in work.chunks_mut(per) {
                scope.spawn(move || {
                    for (agent, scan) in chunk {
                        refresh_sub(dir, agent, scan);
                    }
                });
            }
        });
        self.sub_caps.extend(work);
    }
}

fn refresh_sub(dir: &Path, agent: &str, scan: &mut CaptureScan) {
    let path = dir.join(format!("agent-{agent}.jsonl"));
    let Ok(meta) = std::fs::metadata(&path) else {
        return;
    };
    if meta.len() < scan.offset {
        *scan = CaptureScan::default();
    }
    if meta.len() > scan.offset {
        let from = scan.offset;
        match for_each_line(&path, from, |o, l| scan.ingest_bytes(agent, o, l, None)) {
            Ok(end) => scan.offset = end,
            Err(e) => tracing::debug!(path = %path.display(), error = %e, "skip sub-agent"),
        }
    }
}

/// An agentId that is safe as part of a file name.
pub(crate) fn valid_agent_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The top-level transcript of Claude run `run_id`.
pub(crate) fn transcript_path(home: &Path, run_id: &str) -> Option<PathBuf> {
    let sid = run_id.strip_prefix("claude:")?;
    transcript_files(home)
        .into_iter()
        .find(|(_, s)| s == sid)
        .map(|(p, _)| p)
}

/// The directory of a transcript's sub-agent transcripts.
pub(crate) fn subagent_dir(transcript: &Path) -> PathBuf {
    transcript.with_extension("").join("subagents")
}

/// Parse states of the transcripts and rollouts asked about, by path.
#[derive(Default)]
pub struct TaskCache {
    states: Mutex<HashMap<PathBuf, Arc<Mutex<TaskState>>>>,
    rollouts: Mutex<HashMap<PathBuf, Arc<Mutex<CodexScan>>>>,
}

impl TaskCache {
    fn state(&self, path: &Path) -> Arc<Mutex<TaskState>> {
        let mut states = self.states.lock().expect("task cache lock");
        if states.len() >= CACHE_MAX && !states.contains_key(path) {
            states.clear();
        }
        Arc::clone(states.entry(path.to_path_buf()).or_default())
    }

    fn rollout(&self, path: &Path) -> Arc<Mutex<CodexScan>> {
        let mut rollouts = self.rollouts.lock().expect("rollout cache lock");
        if rollouts.len() >= CACHE_MAX && !rollouts.contains_key(path) {
            rollouts.clear();
        }
        Arc::clone(rollouts.entry(path.to_path_buf()).or_default())
    }

    /// The task graph of `run`. `msgs` resolves messages whose recipient
    /// the live registry no longer names.
    pub(crate) fn graph(
        &self,
        run: &AgentRun,
        dir: &Directory,
        msgs: &Messages,
        homes: (&Path, &Path),
    ) -> TaskGraph {
        let (home, codex_home) = homes;
        if let Some(path) = crate::codex::rollout_path(codex_home, run) {
            let cell = self.rollout(&path);
            let mut scan = cell.lock().expect("rollout scan lock");
            if let Err(e) = refresh_rollout(&path, &mut scan) {
                tracing::debug!(error = %e, "skip rollout");
            }
            let src = Sources {
                home,
                codex: Some(&scan),
            };
            return build(run, dir, msgs, &TaskState::default(), &src);
        }
        let src = Sources { home, codex: None };
        match transcript_path(home, &run.id) {
            Some(path) => {
                let cell = self.state(&path);
                let mut state = cell.lock().expect("task state lock");
                if let Err(e) = state.refresh(&path) {
                    tracing::debug!(path = %path.display(), error = %e, "skip transcript");
                }
                let agents: Vec<String> = newest(&state.subs)
                    .0
                    .iter()
                    .filter_map(|s| s.agent_id.clone())
                    .filter(|a| valid_agent_id(a))
                    .collect();
                state.refresh_subs(&subagent_dir(&path), agents);
                build(run, dir, msgs, &state, &src)
            }
            None => build(run, dir, msgs, &TaskState::default(), &src),
        }
    }
}

/// Fold the lines a rollout gained since the last parse.
fn refresh_rollout(path: &Path, scan: &mut CodexScan) -> std::io::Result<()> {
    let len = std::fs::metadata(path)?.len();
    if len < scan.offset {
        *scan = CodexScan::default();
    }
    if len > scan.offset {
        scan.offset = for_each_line(path, scan.offset, |o, l| scan.ingest_bytes(o, l, None))?;
    }
    Ok(())
}

fn node(id: String, kind: &str, label: String) -> TaskNode {
    TaskNode {
        id,
        kind: kind.into(),
        label,
        status: None,
        detail: None,
        at: None,
        done_at: None,
        run: None,
        url: None,
    }
}

fn edge(from: &str, to: &str, kind: &str) -> TaskEdge {
    TaskEdge {
        from: from.into(),
        to: to.into(),
        kind: kind.into(),
    }
}

fn newest<T>(all: &[T]) -> (&[T], usize) {
    let skip = all.len().saturating_sub(KEEP);
    (&all[skip..], skip)
}

fn sub_detail(s: &SubRec) -> Option<String> {
    let mut parts = Vec::new();
    if !s.agent_type.is_empty() {
        parts.push(s.agent_type.clone());
    }
    if let Some(ms) = s.duration_ms {
        parts.push(format!("{} s", (ms + 500) / 1000));
    }
    if let Some(t) = s.tokens {
        parts.push(if t >= 1000 {
            format!("{}k tok", (t + 500) / 1000)
        } else {
            format!("{t} tok")
        });
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn transcript_capture(f: &crate::captures::Found, node: String) -> Capture {
    Capture {
        id: f.id(),
        node,
        source: "transcript".into(),
        label: f.label.clone(),
        caption: None,
        media_type: f.media_type.clone(),
        at: f.at.clone(),
    }
}

/// What a graph build reads besides the transcript's parse state.
struct Sources<'a> {
    home: &'a Path,
    codex: Option<&'a CodexScan>,
}

fn build(
    run: &AgentRun,
    dir: &Directory,
    msgs: &Messages,
    st: &TaskState,
    src: &Sources<'_>,
) -> TaskGraph {
    let map = run.map.as_ref();
    let steps: &[MapStep] = map.map_or(&[], |m| m.steps.as_slice());
    let mut nodes = Vec::new();
    let mut edges = Vec::new();

    let mut goal = node(
        "goal".into(),
        "goal",
        run.goal.clone().unwrap_or_else(|| run.title.clone()),
    );
    goal.status = map.and_then(|m| m.status.clone());
    nodes.push(goal);

    let live: Vec<&TaskRec> = st.tasks.iter().filter(|t| !t.deleted).collect();
    let (kept, skipped) = newest(&live);
    let (subs, sub_skipped) = newest(&st.subs);

    let resolved = resolve_messages(msgs, dir);
    let mut peers: Vec<(String, usize, Option<String>)> = Vec::new();
    for send in &st.sends {
        let target = dir.by_socket(&send.to).map(|r| r.id.clone()).or_else(|| {
            resolved
                .links
                .iter()
                .find(|l| l.msg_id == send.msg_id)
                .map(|l| l.to.clone())
        });
        let Some(target) = target.filter(|t| *t != run.id && dir.run(t).is_some()) else {
            continue;
        };
        match peers.iter_mut().find(|p| p.0 == target) {
            Some(p) => p.1 += 1,
            None => peers.push((target, 1, send.step.clone())),
        }
    }

    // Steps: every text an update listed, by first appearance, when the
    // current map lists it or work hangs from it; then map-only steps.
    let used: HashSet<&String> = kept
        .iter()
        .filter(|t| t.blocked_by.is_empty())
        .filter_map(|t| t.step.as_ref())
        .chain(subs.iter().filter_map(|s| s.step.as_ref()))
        .chain(peers.iter().filter_map(|p| p.2.as_ref()))
        .collect();
    let current: HashMap<String, &MapStep> = steps.iter().map(|s| (norm(&s.text), s)).collect();
    let mut order: Vec<&String> = st
        .plan_order
        .iter()
        .filter(|t| current.contains_key(*t) || used.contains(t))
        .collect();
    let map_only: Vec<String> = steps
        .iter()
        .map(|s| norm(&s.text))
        .filter(|k| !st.plan_order.contains(k))
        .collect();
    order.extend(map_only.iter());
    let mut step_ids: HashMap<&String, String> = HashMap::new();
    for (i, key) in order.iter().enumerate() {
        let id = format!("step:{}", i + 1);
        let mut n = node(id.clone(), "step", key.to_string());
        match current.get(*key) {
            Some(s) => {
                n.label = s.text.clone();
                n.status = Some(s.status.clone());
            }
            None => {
                n.status = st.last_status.get(*key).cloned();
                n.detail = Some("earlier plan".into());
            }
        }
        if let Some((at, done)) = st.step_times.get(*key) {
            n.at = at.clone();
            n.done_at = done.clone();
        }
        edges.push(edge("goal", &id, "step"));
        if i > 0 {
            edges.push(edge(&format!("step:{i}"), &id, "next"));
        }
        nodes.push(n);
        step_ids.insert(*key, id);
    }

    // The node a transcript call hangs from: its step, else the goal.
    let anchor = |step: &Option<String>| -> String {
        step.as_ref()
            .and_then(|t| step_ids.get(t))
            .cloned()
            .unwrap_or_else(|| "goal".into())
    };

    let kept_ids: Vec<&str> = kept.iter().map(|t| t.id.as_str()).collect();
    for t in kept {
        let id = format!("task:{}", t.id);
        let label = if t.subject.is_empty() {
            format!("Task {}", t.id)
        } else {
            t.subject.clone()
        };
        let mut n = node(id.clone(), "task", label);
        n.status = Some(t.status.clone().unwrap_or_else(|| "pending".into()));
        n.detail = (!t.description.is_empty()).then(|| clip(&t.description, 120));
        nodes.push(n);
        let blockers: Vec<&String> = t
            .blocked_by
            .iter()
            .filter(|b| kept_ids.contains(&b.as_str()))
            .collect();
        for b in &blockers {
            edges.push(edge(&format!("task:{b}"), &id, "blocks"));
        }
        if t.blocked_by.is_empty() {
            edges.push(edge(&anchor(&t.step), &id, "task"));
        }
    }

    for s in subs {
        let id = format!("agent:{}", s.agent_id.as_deref().unwrap_or(&s.tool_use_id));
        let label = if s.description.is_empty() {
            s.agent_type.clone()
        } else {
            s.description.clone()
        };
        let mut n = node(id.clone(), "subagent", label);
        n.status = Some(match (&s.status, run.live.is_some()) {
            (Some(st), _) => st.clone(),
            (None, true) => "running".into(),
            (None, false) => "unknown".into(),
        });
        n.detail = sub_detail(s);
        n.at = s.at.clone();
        edges.push(edge(&anchor(&s.step), &id, "spawned"));
        nodes.push(n);
    }

    for (target, count, step) in peers {
        let Some(peer) = dir.run(&target) else {
            continue;
        };
        let id = format!("peer:{target}");
        let mut n = node(
            id.clone(),
            "peer",
            peer.name.clone().unwrap_or_else(|| peer.title.clone()),
        );
        n.detail = Some(format!(
            "{count} message{}",
            if count == 1 { "" } else { "s" }
        ));
        n.run = Some(target);
        edges.push(edge(&anchor(&step), &id, "message"));
        nodes.push(n);
    }

    for (i, h) in map
        .map_or(&[][..], |m| m.handoffs.as_slice())
        .iter()
        .enumerate()
    {
        let id = format!("handoff:{}", h.n.map_or(i + 1, |n| n as usize));
        let label = match h.n {
            Some(n) => format!("\\{n} {} — {}", h.who, h.action),
            None => format!("{} — {}", h.who, h.action),
        };
        let mut n = node(id.clone(), "handoff", label);
        n.status = Some(h.kind.clone());
        n.run = crate::network::handoff_recipient(&h.who)
            .and_then(|who| dir.by_name(who, false))
            .filter(|r| r.id != run.id)
            .map(|r| r.id.clone());
        edges.push(edge("goal", &id, "handoff"));
        nodes.push(n);
    }
    for r in map.map_or(&[][..], |m| m.refs.as_slice()) {
        let id = format!("ref:{}", r.url);
        let mut n = node(id.clone(), "ref", format!("{}#{}", r.repo, r.number));
        n.status = r.state.clone();
        n.url = Some(r.url.clone());
        edges.push(edge("goal", &id, "ref"));
        nodes.push(n);
    }
    for r in map.map_or(&[][..], |m| m.reports.as_slice()) {
        let id = format!("ref:{}", r.url.as_deref().unwrap_or(&r.slug));
        let mut n = node(id.clone(), "ref", r.slug.clone());
        n.status = Some(if r.done { "done" } else { "open" }.into());
        n.url = r.url.clone();
        edges.push(edge("goal", &id, "ref"));
        nodes.push(n);
    }

    let mut all: Vec<(Capture, u64)> = Vec::new();
    let mut cands: Vec<(&FileCand, String)> =
        st.caps.files.iter().map(|c| (c, anchor(&c.step))).collect();
    for f in &st.caps.found {
        all.push((transcript_capture(f, anchor(&f.step)), f.offset));
    }
    for s in subs {
        let Some(agent) = s.agent_id.as_deref() else {
            continue;
        };
        let node = format!("agent:{agent}");
        let Some(scan) = st.sub_caps.get(agent) else {
            continue;
        };
        for f in &scan.found {
            all.push((transcript_capture(f, node.clone()), f.offset));
        }
        cands.extend(scan.files.iter().map(|c| (c, node.clone())));
    }
    // A path named by several calls is one capture: the first call whose
    // window holds the file's modification time.
    let mut files: HashMap<String, PathBuf> = HashMap::new();
    if !cands.is_empty() {
        cands.sort_by(|a, b| {
            (a.0.start, &a.0.file, a.0.offset, a.0.n)
                .cmp(&(b.0.start, &b.0.file, b.0.offset, b.0.n))
        });
        let roots = Roots::new(src.home, &run.cwd, &run.native_id);
        let mut seen: HashSet<PathBuf> = HashSet::new();
        for (c, node) in cands {
            let Some((canon, media)) = roots.verify(c) else {
                continue;
            };
            if !seen.insert(canon.clone()) {
                continue;
            }
            let label = canon
                .file_name()
                .map_or_else(|| "image".into(), |f| clip(&f.to_string_lossy(), NAME_MAX));
            files.insert(c.id(), canon);
            all.push((
                Capture {
                    id: c.id(),
                    node,
                    source: "file".into(),
                    label,
                    caption: None,
                    media_type: media.into(),
                    at: c.at.clone(),
                },
                c.offset,
            ));
        }
    }
    let current = run.progress.as_ref().and_then(|p| p.current_step.clone());
    for f in src.codex.map_or(&[][..], |c| c.found.as_slice()) {
        let step = f.step.clone().or_else(|| current.clone()).map(|t| norm(&t));
        all.push((
            Capture {
                id: f.id(),
                node: anchor(&step),
                source: "codex".into(),
                label: f.label.clone(),
                caption: None,
                media_type: f.media_type.clone(),
                at: f.at.clone(),
            },
            f.offset,
        ));
    }
    all.sort_by(|a, b| b.0.at.cmp(&a.0.at).then(b.1.cmp(&a.1)));
    let cap_skipped = all.len().saturating_sub(MAX_CAPTURES);
    let captures: Vec<Capture> = all.into_iter().take(MAX_CAPTURES).map(|c| c.0).collect();

    TaskGraph {
        id: run.id.clone(),
        complete: true,
        nodes,
        edges,
        captures,
        files,
        truncated: Truncated {
            tasks: skipped,
            subagents: sub_skipped,
            captures: cap_skipped,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MapRef, MapReport};
    use crate::network::fixtures::*;
    use crate::network::{registry_pids, Network};

    const A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
    const B: &str = "bbbbbbbb-0000-4000-8000-000000000002";

    fn tool_use(at: &str, name: &str, id: &str, input: Value) -> String {
        serde_json::json!({
            "type": "assistant", "sessionId": A, "timestamp": at,
            "message": {"content": [{"type": "tool_use", "name": name, "id": id, "input": input}]}
        })
        .to_string()
    }

    fn result(at: &str, id: &str, res: Value) -> String {
        serde_json::json!({
            "type": "user", "sessionId": A, "timestamp": at,
            "message": {"content": [{"type": "tool_result", "tool_use_id": id}]},
            "toolUseResult": res
        })
        .to_string()
    }

    fn steps(status: [&str; 2]) -> Value {
        serde_json::json!({"steps": [
            {"text": "Map the view", "status": status[0]},
            {"text": "Write it", "status": status[1]}]})
    }

    fn transcript() -> Vec<String> {
        vec![
            tool_use(
                "2026-12-10T08:00:00.000Z",
                "mcp__session-map__update",
                "u1",
                steps(["in_progress", "pending"]),
            ),
            tool_use(
                "2026-12-10T08:01:00.000Z",
                "TaskCreate",
                "c1",
                serde_json::json!({"subject": "Write spec"}),
            ),
            result(
                "2026-12-10T08:01:01.000Z",
                "c1",
                serde_json::json!({"task": {"id": "1", "subject": "Write spec", "description": "specs/x.md"}}),
            ),
            tool_use(
                "2026-12-10T08:02:00.000Z",
                "TaskCreate",
                "c2",
                serde_json::json!({"subject": "Review"}),
            ),
            result(
                "2026-12-10T08:02:01.000Z",
                "c2",
                serde_json::json!({"task": {"id": "2", "subject": "Review", "description": "d"}}),
            ),
            tool_use(
                "2026-12-10T08:03:00.000Z",
                "TaskUpdate",
                "x1",
                serde_json::json!({"taskId": "2", "addBlockedBy": ["1"], "status": "in_progress"}),
            ),
            tool_use(
                "2026-12-10T08:04:00.000Z",
                "TaskUpdate",
                "x2",
                serde_json::json!({"taskId": "1", "status": "completed"}),
            ),
            tool_use(
                "2026-12-10T08:05:00.000Z",
                "Agent",
                "a1",
                serde_json::json!({"description": "Read npm docs", "subagent_type": "web-fetch", "prompt": "p"}),
            ),
            result(
                "2026-12-10T08:06:00.000Z",
                "a1",
                serde_json::json!({"status": "completed", "agentId": "a2ec5ae57a2975759", "agentType": "web-fetch", "totalDurationMs": 42_000, "totalTokens": 31_000}),
            ),
            tool_use(
                "2026-12-10T08:07:00.000Z",
                "SendMessage",
                "s1",
                serde_json::json!({"to": "uds:/tmp/cc-socks/77.sock", "summary": "hi", "recipient_kind": "session"}),
            ),
            result(
                "2026-12-10T08:07:01.000Z",
                "s1",
                serde_json::json!({"success": true, "msg_id": "m1"}),
            ),
            tool_use(
                "2026-12-10T08:20:00.000Z",
                "mcp__session-map__update",
                "u2",
                steps(["completed", "in_progress"]),
            ),
            tool_use(
                "2026-12-10T08:21:00.000Z",
                "Agent",
                "a2",
                serde_json::json!({"description": "Still going", "subagent_type": "Explore"}),
            ),
        ]
    }

    fn fixture() -> (tempfile::TempDir, Vec<AgentRun>) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".claude/projects/-w");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{A}.jsonl")),
            transcript().join("\n") + "\n",
        )
        .unwrap();
        let sessions = tmp.path().join(".claude/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            sessions.join("77.json"),
            serde_json::json!({"pid": 77, "sessionId": B}).to_string(),
        )
        .unwrap();
        let mut a = run(&format!("claude:{A}"), "alpha", "2026-12-10T08:30:00.000Z");
        let mut map = map_with(vec![
            {
                let mut h = handoff("operator", "Approve the migration");
                h.n = Some(1);
                h.kind = "signoff".into();
                h
            },
            handoff("@docs-47 [26e3aa]", "Rebase on the new schema"),
        ]);
        map.status = Some("active".into());
        map.steps = vec![
            MapStep {
                text: "Map the view".into(),
                status: "completed".into(),
            },
            MapStep {
                text: "Write it".into(),
                status: "in_progress".into(),
            },
        ];
        map.refs = vec![MapRef {
            kind: "pr".into(),
            repo: "o/r".into(),
            number: 271,
            url: "https://github.com/o/r/pull/271".into(),
            roles: vec![],
            title: None,
            state: Some("merged".into()),
        }];
        map.reports = vec![MapReport {
            slug: "plan".into(),
            url: None,
            path: None,
            unanswered: None,
            done: false,
        }];
        a.map = Some(map);
        a.goal = Some("Agents view search".into());
        let b = run(
            &format!("claude:{B}"),
            "docs-47",
            "2026-12-10T08:00:00.000Z",
        );
        (tmp, vec![a, b])
    }

    fn graph(home: &Path, runs: &[AgentRun], msgs: &Messages) -> TaskGraph {
        let pids = registry_pids(home);
        let dir = Directory::new(runs, &pids);
        TaskCache::default().graph(&runs[0], &dir, msgs, (home, &home.join(".codex")))
    }

    fn has(g: &TaskGraph, from: &str, to: &str, kind: &str) -> bool {
        g.edges
            .iter()
            .any(|e| (e.from.as_str(), e.to.as_str(), e.kind.as_str()) == (from, to, kind))
    }

    fn find<'a>(g: &'a TaskGraph, id: &str) -> &'a TaskNode {
        g.nodes
            .iter()
            .find(|n| n.id == id)
            .unwrap_or_else(|| panic!("no node {id}"))
    }

    #[test]
    fn builds_every_node_and_edge_kind() {
        let (tmp, runs) = fixture();
        let g = graph(tmp.path(), &runs, &Messages::default());
        assert!(g.complete);
        assert_eq!(find(&g, "goal").label, "Agents view search");
        assert_eq!(find(&g, "goal").status.as_deref(), Some("active"));

        let s1 = find(&g, "step:1");
        assert_eq!(s1.status.as_deref(), Some("completed"));
        assert_eq!(s1.at.as_deref(), Some("2026-12-10T08:00:00.000Z"));
        assert_eq!(s1.done_at.as_deref(), Some("2026-12-10T08:20:00.000Z"));
        assert_eq!(
            find(&g, "step:2").at.as_deref(),
            Some("2026-12-10T08:20:00.000Z")
        );
        assert!(has(&g, "goal", "step:1", "step"));
        assert!(has(&g, "step:1", "step:2", "next"));

        let t1 = find(&g, "task:1");
        assert_eq!(t1.status.as_deref(), Some("completed"));
        assert_eq!(t1.detail.as_deref(), Some("specs/x.md"));
        assert_eq!(find(&g, "task:2").status.as_deref(), Some("in_progress"));
        assert!(has(&g, "task:1", "task:2", "blocks"));
        assert!(has(&g, "step:1", "task:1", "task"));
        assert!(
            !has(&g, "step:1", "task:2", "task"),
            "a blocked task hangs from its blocker"
        );

        let a = find(&g, "agent:a2ec5ae57a2975759");
        assert_eq!(a.status.as_deref(), Some("completed"));
        assert_eq!(a.detail.as_deref(), Some("web-fetch · 42 s · 31k tok"));
        assert!(has(&g, "step:1", "agent:a2ec5ae57a2975759", "spawned"));
        let pending = find(&g, "agent:a2");
        assert_eq!(pending.status.as_deref(), Some("unknown"));
        assert!(has(&g, "step:2", "agent:a2", "spawned"));

        let peer = find(&g, &format!("peer:claude:{B}"));
        assert_eq!(peer.label, "docs-47");
        assert_eq!(peer.detail.as_deref(), Some("1 message"));
        assert_eq!(peer.run.as_deref(), Some(format!("claude:{B}").as_str()));
        assert!(has(&g, "step:1", &format!("peer:claude:{B}"), "message"));

        let h = find(&g, "handoff:1");
        assert_eq!(h.label, "\\1 operator — Approve the migration");
        assert_eq!(h.status.as_deref(), Some("signoff"));
        assert!(has(&g, "goal", "handoff:1", "handoff"));
        assert_eq!(h.run, None);
        let to_peer = find(&g, "handoff:2");
        assert_eq!(to_peer.run.as_deref(), Some(format!("claude:{B}").as_str()));
        let r = find(&g, "ref:https://github.com/o/r/pull/271");
        assert_eq!(
            (r.label.as_str(), r.status.as_deref()),
            ("o/r#271", Some("merged"))
        );
        assert!(has(&g, "goal", "ref:plan", "ref"));
        assert_eq!(g.truncated, Truncated::default());
    }

    #[test]
    fn a_running_sub_agent_without_a_result_on_a_live_run() {
        let (tmp, mut runs) = fixture();
        runs[0].live = Some(crate::model::LiveInfo {
            pid: 1,
            tty: None,
            status: crate::model::LiveStatus::Busy,
        });
        let g = graph(tmp.path(), &runs, &Messages::default());
        assert_eq!(find(&g, "agent:a2").status.as_deref(), Some("running"));
    }

    #[test]
    fn a_peer_resolves_through_the_scanned_messages_when_the_registry_is_gone() {
        let (tmp, runs) = fixture();
        std::fs::remove_dir_all(tmp.path().join(".claude/sessions")).unwrap();
        let received = serde_json::json!({
            "type": "user", "sessionId": B, "timestamp": "2026-12-10T08:07:02.000Z",
            "origin": {"kind": "peer", "msg_id": "m1", "name": "alpha", "body": "hi"},
            "message": {"content": "x"}
        })
        .to_string();
        let other = tmp.path().join(format!(".claude/projects/-w/{B}.jsonl"));
        std::fs::write(&other, received + "\n").unwrap();
        let net = Network::new(tmp.path().to_path_buf());
        net.scan_now();
        let g = graph(tmp.path(), &runs, &net.peek());
        assert!(g.nodes.iter().any(|n| n.id == format!("peer:claude:{B}")));
    }

    #[test]
    fn keeps_the_newest_two_hundred_and_counts_the_rest() {
        let (tmp, runs) = fixture();
        let mut lines = Vec::new();
        for i in 0..230 {
            lines.push(tool_use(
                "2026-12-10T08:00:00.000Z",
                "TaskCreate",
                &format!("c{i}"),
                serde_json::json!({}),
            ));
            lines.push(result("2026-12-10T08:00:01.000Z", &format!("c{i}"), serde_json::json!({"task": {"id": i.to_string(), "subject": format!("t{i}"), "description": ""}})));
            lines.push(tool_use(
                "2026-12-10T08:00:02.000Z",
                "Agent",
                &format!("a{i}"),
                serde_json::json!({"description": format!("s{i}")}),
            ));
        }
        let path = tmp.path().join(format!(".claude/projects/-w/{A}.jsonl"));
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let g = graph(tmp.path(), &runs, &Messages::default());
        assert_eq!(
            g.truncated,
            Truncated {
                tasks: 30,
                subagents: 30,
                captures: 0,
            }
        );
        assert_eq!(g.nodes.iter().filter(|n| n.kind == "task").count(), 200);
        assert!(g.nodes.iter().any(|n| n.id == "task:229"));
        assert!(g.nodes.iter().all(|n| n.id != "task:29"));
    }

    #[test]
    fn parses_only_appended_lines_on_the_next_request() {
        let (tmp, runs) = fixture();
        let pids = registry_pids(tmp.path());
        let dir = Directory::new(&runs, &pids);
        let cache = TaskCache::default();
        let g = cache.graph(
            &runs[0],
            &dir,
            &Messages::default(),
            (tmp.path(), &tmp.path().join(".codex")),
        );
        let before = g.nodes.len();
        let path = tmp.path().join(format!(".claude/projects/-w/{A}.jsonl"));
        let mut body = std::fs::read_to_string(&path).unwrap();
        body.push_str(&tool_use(
            "2026-12-10T09:00:00.000Z",
            "Agent",
            "a3",
            serde_json::json!({"description": "new"}),
        ));
        body.push('\n');
        std::fs::write(&path, body).unwrap();
        let g = cache.graph(
            &runs[0],
            &dir,
            &Messages::default(),
            (tmp.path(), &tmp.path().join(".codex")),
        );
        assert_eq!(g.nodes.len(), before + 1);
    }

    #[test]
    fn a_codex_run_has_goal_steps_handoffs_and_refs_only() {
        let (tmp, runs) = fixture();
        let mut codex = run(
            "codex:019a0b7c-1d2e-7f30-8a41-5b6c7d8e9f01",
            "cx",
            "2026-12-10T08:00:00.000Z",
        );
        codex.map = runs[0].map.clone();
        codex.goal = Some("Fix billing".into());
        let all = vec![codex.clone(), runs[1].clone()];
        let pids = registry_pids(tmp.path());
        let dir = Directory::new(&all, &pids);
        let g = TaskCache::default().graph(
            &codex,
            &dir,
            &Messages::default(),
            (tmp.path(), &tmp.path().join(".codex")),
        );
        let kinds: std::collections::BTreeSet<&str> =
            g.nodes.iter().map(|n| n.kind.as_str()).collect();
        assert_eq!(
            kinds.into_iter().collect::<Vec<_>>(),
            vec!["goal", "handoff", "ref", "step"]
        );
        assert_eq!(g.id, codex.id);
    }

    fn plan(steps: &[(&str, &str)]) -> Value {
        serde_json::json!({"steps": steps.iter()
            .map(|(t, s)| serde_json::json!({"text": t, "status": s})).collect::<Vec<_>>()})
    }

    fn write_transcript(home: &Path, lines: &[String]) {
        let path = home.join(format!(".claude/projects/-w/{A}.jsonl"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, lines.join("\n") + "\n").unwrap();
    }

    #[test]
    fn with_no_step_in_progress_work_goes_to_the_first_pending_step() {
        let tmp = tempfile::tempdir().unwrap();
        write_transcript(
            tmp.path(),
            &[
                tool_use(
                    "2026-12-10T08:00:00.000Z",
                    "mcp__session-map__update",
                    "u1",
                    plan(&[
                        ("Done", "completed"),
                        ("Next", "pending"),
                        ("Later", "pending"),
                    ]),
                ),
                tool_use(
                    "2026-12-10T08:01:00.000Z",
                    "Agent",
                    "a1",
                    serde_json::json!({"description": "between updates"}),
                ),
            ],
        );
        let mut a = run(&format!("claude:{A}"), "alpha", "2026-12-10T08:30:00.000Z");
        let mut m = map_with(vec![]);
        m.steps = ["Done", "Next", "Later"]
            .iter()
            .zip(["completed", "pending", "pending"])
            .map(|(t, st)| MapStep {
                text: (*t).into(),
                status: st.into(),
            })
            .collect();
        a.map = Some(m);
        let runs = vec![a];
        let g = graph(tmp.path(), &runs, &Messages::default());
        assert!(has(&g, "step:2", "agent:a1", "spawned"));
    }

    #[test]
    fn keeps_earlier_plan_steps_that_have_work_under_them() {
        let tmp = tempfile::tempdir().unwrap();
        let sm = "mcp__session-map__update";
        write_transcript(
            tmp.path(),
            &[
                tool_use(
                    "2026-12-10T08:00:00.000Z",
                    sm,
                    "u1",
                    plan(&[
                        ("Old A", "in_progress"),
                        ("Old B", "pending"),
                        ("Reworded", "pending"),
                    ]),
                ),
                tool_use(
                    "2026-12-10T08:01:00.000Z",
                    "Agent",
                    "a1",
                    serde_json::json!({"description": "under A"}),
                ),
                tool_use(
                    "2026-12-10T08:02:00.000Z",
                    sm,
                    "u2",
                    plan(&[
                        ("Old A", "completed"),
                        ("Old B", "in_progress"),
                        ("Reworded", "pending"),
                    ]),
                ),
                tool_use(
                    "2026-12-10T08:03:00.000Z",
                    "Agent",
                    "a2",
                    serde_json::json!({"description": "under B"}),
                ),
                // The whole list is replaced: nothing in common with the above.
                tool_use(
                    "2026-12-10T08:10:00.000Z",
                    sm,
                    "u3",
                    plan(&[("New 1", "in_progress"), ("New 2", "pending")]),
                ),
                tool_use(
                    "2026-12-10T08:11:00.000Z",
                    "Agent",
                    "a3",
                    serde_json::json!({"description": "under New 1"}),
                ),
            ],
        );
        let mut a = run(&format!("claude:{A}"), "alpha", "2026-12-10T08:30:00.000Z");
        let mut m = map_with(vec![]);
        m.steps = vec![
            MapStep {
                text: "New 1".into(),
                status: "in_progress".into(),
            },
            MapStep {
                text: "New 2".into(),
                status: "pending".into(),
            },
            MapStep {
                text: "Store only".into(),
                status: "pending".into(),
            },
        ];
        a.map = Some(m);
        let runs = vec![a];
        let g = graph(tmp.path(), &runs, &Messages::default());

        let labels: Vec<(&str, &str)> = g
            .nodes
            .iter()
            .filter(|n| n.kind == "step")
            .map(|n| (n.id.as_str(), n.label.as_str()))
            .collect();
        assert_eq!(
            labels,
            vec![
                ("step:1", "Old A"),
                ("step:2", "Old B"),
                ("step:3", "New 1"),
                ("step:4", "New 2"),
                ("step:5", "Store only")
            ],
            "Reworded has no work under it and is not in the current map"
        );
        let old_a = find(&g, "step:1");
        assert_eq!(old_a.status.as_deref(), Some("completed"));
        assert_eq!(old_a.detail.as_deref(), Some("earlier plan"));
        assert_eq!(old_a.at.as_deref(), Some("2026-12-10T08:00:00.000Z"));
        assert_eq!(find(&g, "step:2").status.as_deref(), Some("in_progress"));
        let new1 = find(&g, "step:3");
        assert_eq!(new1.status.as_deref(), Some("in_progress"));
        assert_eq!(new1.detail, None);
        assert_eq!(find(&g, "step:5").at, None);

        assert!(has(&g, "step:1", "agent:a1", "spawned"));
        assert!(has(&g, "step:2", "agent:a2", "spawned"));
        assert!(has(&g, "step:3", "agent:a3", "spawned"));
        for (a, b) in [
            ("step:1", "step:2"),
            ("step:2", "step:3"),
            ("step:3", "step:4"),
            ("step:4", "step:5"),
        ] {
            assert!(has(&g, a, b, "next"));
        }
        assert_eq!(g.edges.iter().filter(|e| e.kind == "next").count(), 4);
        assert_eq!(g.edges.iter().filter(|e| e.kind == "step").count(), 5);
    }

    #[test]
    fn a_line_without_a_timestamp_gives_no_time() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = |name: &str, id: &str, input: Value| {
            let mut v: Value = serde_json::from_str(&tool_use("", name, id, input)).unwrap();
            v.as_object_mut().unwrap().remove("timestamp");
            v.to_string()
        };
        write_transcript(
            tmp.path(),
            &[
                bare(
                    "mcp__session-map__update",
                    "u1",
                    plan(&[("S", "in_progress")]),
                ),
                bare("Agent", "a1", serde_json::json!({"description": "d"})),
                bare(
                    "mcp__session-map__update",
                    "u2",
                    plan(&[("S", "completed")]),
                ),
            ],
        );
        let mut a = run(&format!("claude:{A}"), "alpha", "2026-12-10T08:30:00.000Z");
        let mut m = map_with(vec![]);
        m.steps = vec![MapStep {
            text: "S".into(),
            status: "completed".into(),
        }];
        a.map = Some(m);
        let g = graph(tmp.path(), &[a], &Messages::default());
        assert!(g
            .nodes
            .iter()
            .all(|n| n.at.as_deref() != Some("") && n.done_at.as_deref() != Some("")));
        assert_eq!(find(&g, "agent:a1").at, None);
        assert_eq!(find(&g, "step:1").at, None);
        assert_eq!(find(&g, "step:1").done_at, None);
        let json = serde_json::to_string(&g).unwrap();
        assert!(!json.contains("\"at\":\"\""), "{json}");
    }

    fn read_call(at: &str, id: &str, file: &str) -> String {
        tool_use(at, "Read", id, serde_json::json!({"file_path": file}))
    }

    fn image_result(at: &str, id: &str, n: usize) -> String {
        let img = serde_json::json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}});
        serde_json::json!({
            "type": "user", "sessionId": A, "timestamp": at,
            "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": vec![img.clone(); n]}]},
            "toolUseResult": {"content": [img]}
        })
        .to_string()
    }

    #[test]
    fn lists_main_and_sub_agent_captures_with_their_nodes() {
        let tmp = tempfile::tempdir().unwrap();
        let sm = "mcp__session-map__update";
        write_transcript(
            tmp.path(),
            &[
                tool_use(
                    "2026-12-10T08:00:00.000Z",
                    sm,
                    "u1",
                    plan(&[("S1", "in_progress")]),
                ),
                read_call("2026-12-10T08:01:00.000Z", "r1", "/w/board.png"),
                image_result("2026-12-10T08:01:01.000Z", "r1", 1),
                read_call("2026-12-10T08:02:00.000Z", "r2", "/w/spec.pdf"),
                image_result("2026-12-10T08:02:01.000Z", "r2", 3),
                tool_use(
                    "2026-12-10T08:03:00.000Z",
                    "Agent",
                    "a1",
                    serde_json::json!({"description": "look"}),
                ),
                result(
                    "2026-12-10T08:04:00.000Z",
                    "a1",
                    serde_json::json!({"status": "completed", "agentId": "abc123"}),
                ),
                tool_use(
                    "2026-12-10T08:05:00.000Z",
                    "Agent",
                    "a2",
                    serde_json::json!({"description": "no result"}),
                ),
            ],
        );
        let sub = tmp
            .path()
            .join(format!(".claude/projects/-w/{A}/subagents"));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(
            sub.join("agent-abc123.jsonl"),
            [
                tool_use(
                    "2026-12-10T08:03:10.000Z",
                    "mcp__claude-in-chrome__computer",
                    "c1",
                    serde_json::json!({"action": "screenshot"}),
                ),
                image_result("2026-12-10T08:03:11.000Z", "c1", 2),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();
        let mut a = run(&format!("claude:{A}"), "alpha", "2026-12-10T08:30:00.000Z");
        let mut m = map_with(vec![]);
        m.steps = vec![MapStep {
            text: "S1".into(),
            status: "in_progress".into(),
        }];
        a.map = Some(m);
        let g = graph(tmp.path(), &[a], &Messages::default());

        let got: Vec<(&str, &str, &str)> = g
            .captures
            .iter()
            .map(|c| (c.id.as_str(), c.node.as_str(), c.label.as_str()))
            .collect();
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0].1, "agent:abc123");
        assert_eq!(got[0].2, "computer screenshot");
        assert!(got[0].0.starts_with("t.abc123.") && got[0].0.ends_with(".0"));
        assert!(
            got[1].0.ends_with(".1"),
            "newest first, second image of the line: {got:?}"
        );
        assert_eq!(got[2], (got[2].0, "step:1", "board.png"));
        assert!(got[2].0.starts_with("t.main.") && got[2].0.ends_with(".0"));
        assert!(g
            .captures
            .iter()
            .all(|c| c.source == "transcript" && c.media_type == "image/png"));
        assert_eq!(g.truncated.captures, 0);
    }

    #[test]
    fn capture_ids_stay_the_same_across_an_incremental_parse() {
        let tmp = tempfile::tempdir().unwrap();
        write_transcript(
            tmp.path(),
            &[
                read_call("2026-12-10T08:01:00.000Z", "r1", "/w/a.png"),
                image_result("2026-12-10T08:01:01.000Z", "r1", 1),
            ],
        );
        let runs = vec![run(
            &format!("claude:{A}"),
            "alpha",
            "2026-12-10T08:30:00.000Z",
        )];
        let pids = registry_pids(tmp.path());
        let dir = Directory::new(&runs, &pids);
        let cache = TaskCache::default();
        let first = cache.graph(
            &runs[0],
            &dir,
            &Messages::default(),
            (tmp.path(), &tmp.path().join(".codex")),
        );
        let path = tmp.path().join(format!(".claude/projects/-w/{A}.jsonl"));
        let mut body = std::fs::read_to_string(&path).unwrap();
        body.push_str(&image_result("2026-12-10T09:00:00.000Z", "r1", 1));
        body.push('\n');
        std::fs::write(&path, body).unwrap();
        let second = cache.graph(
            &runs[0],
            &dir,
            &Messages::default(),
            (tmp.path(), &tmp.path().join(".codex")),
        );
        let fresh = TaskCache::default().graph(
            &runs[0],
            &dir,
            &Messages::default(),
            (tmp.path(), &tmp.path().join(".codex")),
        );
        assert_eq!(first.captures.len(), 1);
        assert_eq!(second.captures.len(), 2);
        assert!(second.captures.iter().any(|c| c.id == first.captures[0].id));
        assert_eq!(second.captures, fresh.captures);
    }

    #[test]
    fn keeps_the_newest_three_hundred_captures() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lines = vec![read_call("2026-12-10T08:00:00.000Z", "r1", "/w/a.png")];
        for i in 0..310 {
            lines.push(image_result(
                &format!("2026-12-10T09:{:02}:{:02}.000Z", i / 60, i % 60),
                "r1",
                1,
            ));
        }
        write_transcript(tmp.path(), &lines);
        let runs = vec![run(
            &format!("claude:{A}"),
            "alpha",
            "2026-12-10T08:30:00.000Z",
        )];
        let g = graph(tmp.path(), &runs, &Messages::default());
        assert_eq!(g.captures.len(), 300);
        assert_eq!(g.truncated.captures, 10);
        assert_eq!(
            g.captures[0].at.as_deref(),
            Some("2026-12-10T09:05:09.000Z")
        );
    }

    const T0: u64 = 1_796_889_600; // 2026-12-10T08:00:00Z

    fn touch(path: &Path, bytes: &[u8], at: u64) {
        std::fs::write(path, bytes).unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at))
            .unwrap();
    }

    #[test]
    fn file_captures_hang_from_their_step_or_sub_agent_and_count_a_path_once() {
        let png = b"\x89PNG\r\n\x1a\n0000";
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("w");
        std::fs::create_dir(&cwd).unwrap();
        touch(&cwd.join("x.png"), png, T0 + 602);
        touch(&cwd.join("y.png"), png, T0 + 195);
        let sm = "mcp__session-map__update";
        let write = |at: &str, id: &str, file: &str| {
            tool_use(at, "Write", id, serde_json::json!({"file_path": file}))
        };
        let done = |at: &str, id: &str| {
            serde_json::json!({"type":"user","timestamp":at,
                "message":{"content":[{"type":"tool_result","tool_use_id":id,"content":"ok"}]}})
            .to_string()
        };
        write_transcript(
            tmp.path(),
            &[
                tool_use(
                    "2026-12-10T08:00:00.000Z",
                    sm,
                    "u1",
                    plan(&[("S1", "in_progress"), ("S2", "pending")]),
                ),
                write("2026-12-10T08:00:00.000Z", "w1", "x.png"),
                done("2026-12-10T08:00:05.000Z", "w1"),
                tool_use(
                    "2026-12-10T08:09:00.000Z",
                    sm,
                    "u2",
                    plan(&[("S1", "completed"), ("S2", "in_progress")]),
                ),
                write("2026-12-10T08:10:00.000Z", "w2", "x.png"),
                done("2026-12-10T08:10:05.000Z", "w2"),
                tool_use(
                    "2026-12-10T08:03:00.000Z",
                    "Agent",
                    "a1",
                    serde_json::json!({"description": "look"}),
                ),
                result(
                    "2026-12-10T08:04:00.000Z",
                    "a1",
                    serde_json::json!({"status": "completed", "agentId": "abc123"}),
                ),
            ],
        );
        let sub = tmp
            .path()
            .join(format!(".claude/projects/-w/{A}/subagents"));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(
            sub.join("agent-abc123.jsonl"),
            [
                write("2026-12-10T08:03:10.000Z", "s1", "y.png"),
                done("2026-12-10T08:03:20.000Z", "s1"),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();
        let mut a = run(&format!("claude:{A}"), "alpha", "2026-12-10T08:30:00.000Z");
        a.cwd = cwd.display().to_string();
        let mut m = map_with(vec![]);
        m.steps = vec![
            MapStep {
                text: "S1".into(),
                status: "completed".into(),
            },
            MapStep {
                text: "S2".into(),
                status: "in_progress".into(),
            },
        ];
        a.map = Some(m);
        let g = graph(tmp.path(), &[a], &Messages::default());
        let caps: Vec<(&str, &str, &str)> = g
            .captures
            .iter()
            .map(|c| (c.label.as_str(), c.node.as_str(), c.source.as_str()))
            .collect();
        assert_eq!(
            caps,
            vec![
                ("x.png", "step:2", "file"),
                ("y.png", "agent:abc123", "file")
            ]
        );
        assert!(g.files.contains_key(&g.captures[0].id));
        assert!(g.captures[1].id.starts_with("f.abc123."));
    }

    #[test]
    fn codex_captures_hang_from_the_current_step_else_the_goal() {
        let mut codex = run(
            "codex:019a0b7c-1d2e-7f30-8a41-5b6c7d8e9f01",
            "cx",
            "2026-12-10T08:00:00.000Z",
        );
        let found = |offset: u64, step: Option<&str>| crate::captures::CodexFound {
            offset,
            n: 0,
            label: "exec".into(),
            media_type: "image/png".into(),
            at: Some(format!("2026-12-10T08:0{offset}:00.000Z")),
            step: step.map(str::to_string),
        };
        let mut scan = CodexScan::default();
        scan.found = vec![
            found(1, Some("Two")),
            found(2, None),
            found(3, Some("Gone")),
        ];
        let tmp = tempfile::tempdir().unwrap();
        let build_for = |run: &AgentRun| {
            let all = vec![run.clone()];
            let pids = registry_pids(tmp.path());
            let dir = Directory::new(&all, &pids);
            let src = Sources {
                home: tmp.path(),
                codex: Some(&scan),
            };
            build(run, &dir, &Messages::default(), &TaskState::default(), &src)
        };
        let nodes = |g: &TaskGraph| -> Vec<(String, String, String)> {
            g.captures
                .iter()
                .map(|c| (c.id.clone(), c.node.clone(), c.source.clone()))
                .collect()
        };
        let plain = build_for(&codex);
        assert_eq!(
            nodes(&plain)
                .iter()
                .map(|c| c.1.as_str())
                .collect::<Vec<_>>(),
            vec!["goal", "goal", "goal"]
        );
        let mut m = map_with(vec![]);
        m.steps = vec![
            MapStep {
                text: "One".into(),
                status: "completed".into(),
            },
            MapStep {
                text: "Two".into(),
                status: "in_progress".into(),
            },
        ];
        codex.progress = Some(m.progress());
        codex.map = Some(m);
        let g = build_for(&codex);
        assert_eq!(
            nodes(&g),
            vec![
                ("c.3.0".into(), "goal".into(), "codex".into()),
                ("c.2.0".into(), "step:2".into(), "codex".into()),
                ("c.1.0".into(), "step:2".into(), "codex".into()),
            ]
        );
    }
    #[test]
    fn a_run_without_a_map_has_a_goal_from_its_title() {
        let tmp = tempfile::tempdir().unwrap();
        let runs = vec![run(
            &format!("claude:{A}"),
            "alpha",
            "2026-12-10T08:30:00.000Z",
        )];
        let g = graph(tmp.path(), &runs, &Messages::default());
        assert_eq!(g.nodes.len(), 1);
        assert_eq!(g.nodes[0].label, "title alpha");
    }
}
