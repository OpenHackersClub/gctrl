//! Column, lane and copy rules of the agents board, ported from the SPA's
//! `apps/gctrl-board/web/src/lib/agent-lanes.ts`. The tests port
//! `lib/__tests__/agent-lanes.test.ts` case for case.

use crate::kernel::KernelError;
use crate::kernel::api::agents::{
    AgentRun, GatherResult, InboxMessage, LiveStatus, MapHandoff, OpenResult, RunState, SessionMap,
};
use crate::ui::time;
use chrono::{DateTime, Utc};
use std::cmp::Ordering;
use std::collections::HashSet;

/// Board columns, most urgent first (agent-panel.md § States).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Column {
    NeedsYou,
    Running,
    Idle,
    Resumable,
    Done,
}

impl Column {
    pub const ALL: [Column; 5] = [
        Column::NeedsYou,
        Column::Running,
        Column::Idle,
        Column::Resumable,
        Column::Done,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Column::NeedsYou => "Needs you",
            Column::Running => "Running",
            Column::Idle => "Idle",
            Column::Resumable => "Resumable",
            Column::Done => "Done",
        }
    }

    /// Position in [`Column::ALL`], which is also the urgency rank.
    pub fn index(self) -> usize {
        self as usize
    }

    fn of(state: RunState) -> Column {
        match state {
            RunState::Running => Column::Running,
            RunState::Idle => Column::Idle,
            RunState::Resumable => Column::Resumable,
            RunState::Done => Column::Done,
        }
    }
}

/// Counts per column, indexed by [`Column::index`].
pub type Counts = [usize; 5];

#[derive(Debug, Clone, PartialEq)]
pub struct Lane {
    pub project_key: String,
    /// Runs per column, indexed by [`Column::index`], newest first.
    pub columns: [Vec<AgentRun>; 5],
    pub counts: Counts,
    /// Rank of the most urgent non-empty column.
    pub urgency: usize,
    /// Latest `updated_at` across the lane's runs.
    pub latest_update: String,
    /// True when any run in the lane has a live process.
    pub live: bool,
    /// PRs, issues and reports from the lane's runs, newest first.
    pub links: Vec<LaneLink>,
}

impl Lane {
    pub fn column(&self, c: Column) -> &[AgentRun] {
        &self.columns[c.index()]
    }

    pub fn total(&self) -> usize {
        self.counts.iter().sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Pr,
    Issue,
    Report,
}

/// A PR, issue or report on a project's links line.
#[derive(Debug, Clone, PartialEq)]
pub struct LaneLink {
    pub key: String,
    pub kind: LinkKind,
    pub label: String,
    pub title: Option<String>,
    /// `open`, `merged`, `closed`; for a report `answered`, `N unanswered`
    /// or `draft`.
    pub state: Option<String>,
    /// None for a report with no `https://` page.
    pub url: Option<String>,
    pub at: String,
}

/// Milliseconds since the epoch, or 0 when `iso` does not parse.
fn millis(iso: &str) -> i64 {
    time::parse(iso).map_or(0, |t| t.timestamp_millis())
}

fn is_web_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// Report state shown beside its slug.
pub fn report_state(done: bool, unanswered: Option<u32>) -> String {
    match unanswered {
        _ if done => "answered".into(),
        Some(n) if n > 0 => format!("{n} unanswered"),
        _ => "draft".into(),
    }
}

/// `PR` or `Issue`, for a ref's `kind`.
pub fn ref_kind_label(kind: &str) -> &'static str {
    if kind == "pr" { "PR" } else { "Issue" }
}

/// The PRs, issues and reports the lane's runs touched, one entry per URL
/// (or report), newest first. Stale runs contribute none.
pub fn lane_links<'a>(runs: impl IntoIterator<Item = &'a AgentRun>) -> Vec<LaneLink> {
    let mut by_key: Vec<LaneLink> = Vec::new();
    let mut add = |l: LaneLink| {
        if let Some(i) = by_key.iter().position(|x| x.key == l.key) {
            if millis(&l.at) <= millis(&by_key[i].at) {
                return;
            }
            // Re-insert so links at one time keep the newer run's order.
            by_key.remove(i);
        }
        by_key.push(l);
    };
    for r in runs {
        let Some(links) = r.links.as_ref().filter(|_| !r.stale) else {
            continue;
        };
        for rf in &links.refs {
            let repo = rf.repo.rsplit('/').next().unwrap_or_default();
            add(LaneLink {
                key: rf.url.clone(),
                kind: if rf.kind == "pr" {
                    LinkKind::Pr
                } else {
                    LinkKind::Issue
                },
                label: format!("{} {repo}#{}", ref_kind_label(&rf.kind), rf.number),
                title: rf.title.clone(),
                state: rf.state.clone(),
                url: Some(rf.url.clone()),
                at: links.at.clone(),
            });
        }
        for rep in &links.reports {
            let id = rep.url.as_ref().or(rep.path.as_ref()).unwrap_or(&rep.slug);
            add(LaneLink {
                key: format!("report:{id}"),
                kind: LinkKind::Report,
                label: rep.slug.clone(),
                title: None,
                state: Some(report_state(rep.done, rep.unanswered)),
                url: rep.url.clone().filter(|u| is_web_url(u)),
                at: links.at.clone(),
            });
        }
    }
    by_key.sort_by_key(|l| std::cmp::Reverse(millis(&l.at)));
    by_key
}

/// Session ids with an open request for the operator: a pending inbox
/// message with `requires_action`, not yet expired, whose
/// `context.session_id` names the harness session.
pub fn needs_you_session_ids(messages: &[InboxMessage], now: DateTime<Utc>) -> HashSet<String> {
    let mut ids = HashSet::new();
    for m in messages {
        if m.status != "pending" || !m.requires_action {
            continue;
        }
        let expired = m
            .expires_at
            .as_deref()
            .and_then(time::parse)
            .is_some_and(|t| t <= now);
        if expired {
            continue;
        }
        if let Some(id) = m.context.get("session_id").and_then(|v| v.as_str())
            && !id.is_empty()
        {
            ids.insert(id.to_string());
        }
    }
    ids
}

/// Column for one run. An inbox request, or a session map that reports
/// `blocked` or `handoff`, counts only while the run's process is live: a
/// dead process cannot answer.
pub fn column_for(run: &AgentRun, needs_you: &HashSet<String>) -> Column {
    if run.state == RunState::Done {
        return Column::Done;
    }
    let is_live = matches!(run.state, RunState::Running | RunState::Idle);
    let waiting = matches!(
        run.progress.as_ref().and_then(|p| p.status.as_deref()),
        Some("blocked" | "handoff")
    );
    if is_live && (needs_you.contains(&run.native_id) || waiting) {
        return Column::NeedsYou;
    }
    Column::of(run.state)
}

/// `String.prototype.localeCompare` for the keys the board sorts:
/// case-insensitive first, lowercase before uppercase on a tie.
pub fn locale_cmp(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| b.cmp(a))
}

/// One lane per `project_key`. Cards sort newest first; lanes sort by their
/// most urgent column, then by latest activity, then by key.
pub fn build_lanes(runs: &[AgentRun], needs_you: &HashSet<String>) -> Vec<Lane> {
    let mut order: Vec<&str> = Vec::new();
    let mut groups: std::collections::HashMap<&str, Vec<&AgentRun>> =
        std::collections::HashMap::new();
    for r in runs {
        let bucket = groups.entry(r.project_key.as_str()).or_insert_with(|| {
            order.push(r.project_key.as_str());
            Vec::new()
        });
        bucket.push(r);
    }

    let mut lanes: Vec<Lane> = order
        .into_iter()
        .map(|key| {
            let project_runs = &groups[key];
            let mut columns: [Vec<AgentRun>; 5] = Default::default();
            for r in project_runs {
                columns[column_for(r, needs_you).index()].push((*r).clone());
            }
            for col in &mut columns {
                col.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            }
            let counts: Counts = std::array::from_fn(|i| columns[i].len());
            let urgency = counts
                .iter()
                .position(|&n| n > 0)
                .unwrap_or(Column::ALL.len());
            let latest_update = project_runs
                .iter()
                .map(|r| r.updated_at.as_str())
                .fold("", |max, u| if u > max { u } else { max })
                .to_string();
            Lane {
                project_key: key.to_string(),
                columns,
                counts,
                urgency,
                latest_update,
                live: project_runs.iter().any(|r| r.live.is_some()),
                links: lane_links(project_runs.iter().copied()),
            }
        })
        .collect();

    lanes.sort_by(|a, b| {
        a.urgency
            .cmp(&b.urgency)
            .then_with(|| b.latest_update.cmp(&a.latest_update))
            .then_with(|| locale_cmp(&a.project_key, &b.project_key))
    });
    lanes
}

/// One-line summary for a collapsed lane.
pub fn lane_summary(lane: &Lane, now: DateTime<Utc>) -> String {
    let mut parts: Vec<String> = Column::ALL
        .iter()
        .filter(|c| lane.counts[c.index()] > 0)
        .map(|c| format!("{} {}", lane.counts[c.index()], c.label().to_lowercase()))
        .collect();
    if !lane.latest_update.is_empty() {
        parts.push(format!(
            "last active {}",
            time::relative(&lane.latest_update, now)
        ));
    }
    parts.join(" · ")
}

/// Card headline: the `/rename` or thread name, else `agent-<harness>`
/// (`agent-claudecode`).
pub fn card_headline(run: &AgentRun) -> String {
    run.name
        .clone()
        .unwrap_or_else(|| format!("agent-{}", run.harness.as_str().replace('-', "")))
}

/// What the card leads with: the goal, else the title. None when it would
/// repeat the headline.
pub fn card_goal(run: &AgentRun) -> Option<String> {
    let goal = run.goal.as_deref().unwrap_or(&run.title);
    (!goal.is_empty() && goal != card_headline(run)).then(|| goal.to_string())
}

/// One line on where the work stands: current step or summary, with the
/// step count.
pub fn card_progress(run: &AgentRun) -> Option<String> {
    let p = run.progress.as_ref()?;
    let text = p
        .current_step
        .as_deref()
        .or(p.summary.as_deref())
        .filter(|t| !t.is_empty());
    let count = (p.steps_total > 0).then(|| format!("{}/{}", p.steps_done, p.steps_total));
    match (text, count) {
        (None, count) => count,
        (Some(t), Some(c)) => Some(format!("{t} · {c}")),
        (Some(t), None) => Some(t.to_string()),
    }
}

/// `Number.prototype.toFixed`: ties round away from zero.
fn to_fixed(x: f64, digits: i32) -> String {
    let scale = 10f64.powi(digits);
    let n = (x * scale).round() / scale;
    format!("{n:.prec$}", prec = digits as usize)
}

/// Cost for Claude and Hermes, tokens for Codex.
pub fn format_usage(run: &AgentRun) -> Option<String> {
    if let Some(cost) = run.cost_usd {
        return Some(format!("${}", to_fixed(cost, 2)));
    }
    let tokens = run.tokens?;
    Some(if tokens >= 1_000_000 {
        format!("{}M tok", to_fixed(tokens as f64 / 1_000_000.0, 1))
    } else if tokens >= 1_000 {
        format!("{}k tok", to_fixed(tokens as f64 / 1_000.0, 1))
    } else {
        format!("{tokens} tok")
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Error,
    Info,
}

/// A toast's copy and kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub message: String,
    pub kind: ToastKind,
}

impl Toast {
    pub fn new(message: impl Into<String>, kind: ToastKind) -> Self {
        Self {
            message: message.into(),
            kind,
        }
    }

    pub fn success(message: impl Into<String>) -> Self {
        Self::new(message, ToastKind::Success)
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self::new(message, ToastKind::Error)
    }

    pub fn info(message: impl Into<String>) -> Self {
        Self::new(message, ToastKind::Info)
    }
}

/// Toast copy for a `POST /api/agents/{id}/open` result.
pub fn open_result_message(result: &OpenResult) -> Toast {
    if let Some(action) = result.action.strip_prefix("would_") {
        let what = if action.starts_with("launch")
            && let Some(cmd) = &result.command
        {
            format!("launch `{cmd}`")
        } else if action.starts_with("focus") {
            format!("focus {}", result.detail.as_deref().unwrap_or("the pane"))
        } else {
            result.detail.clone().unwrap_or_else(|| "do nothing".into())
        };
        return Toast::new(format!("Dry run: would {what}"), ToastKind::Success);
    }
    match result.action.as_str() {
        "focused" => Toast::new(
            format!("Focused {}", result.detail.as_deref().unwrap_or("terminal")),
            ToastKind::Success,
        ),
        "launched" => Toast::new("Resumed in a new iTerm2 tab", ToastKind::Success),
        _ => Toast::new(
            "Live, but its terminal pane was not found",
            ToastKind::Error,
        ),
    }
}

/// The SPA's error text for a failed request: `<status>: <body>`.
fn spa_error_text(e: &KernelError) -> String {
    match e {
        KernelError::Status { status, body } => format!("{status}: {}", body.trim()),
        other => other.message(),
    }
}

/// Toast copy for a failed open call.
pub fn open_error_message(e: &KernelError) -> String {
    match e.status() {
        Some(409) => "Worktree removed — cannot resume here".into(),
        Some(403) => "Automation denied — allow gctrl to control iTerm2 in System Settings".into(),
        Some(404) => "Run no longer exists".into(),
        _ => format!("Open failed: {}", spa_error_text(e)),
    }
}

/// How a gather treats each selected run (agent-panel.md § Gather into a
/// Space).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GatherPreview {
    /// No live process: resumes directly.
    pub resume: usize,
    /// Live and idle: stopped, then resumed in the new window.
    pub moves: usize,
    /// Live and mid-turn (or unknown): moves when the turn ends.
    pub wait: usize,
    /// Worktree removed, or live with no terminal.
    pub skip: usize,
}

impl GatherPreview {
    /// Runs the gather can act on.
    pub fn actionable(&self) -> usize {
        self.resume + self.moves + self.wait
    }

    /// The dialog's preview lines.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.resume > 0 {
            out.push(format!("{} resume directly", self.resume));
        }
        if self.moves > 0 {
            out.push(format!(
                "{} idle: stopped, then resumed in the new window",
                self.moves
            ));
        }
        if self.wait > 0 {
            out.push(format!("{} mid-turn: move when the turn ends", self.wait));
        }
        if self.skip > 0 {
            out.push(format!(
                "{} skipped (worktree removed or no terminal)",
                self.skip
            ));
        }
        out
    }
}

pub fn gather_preview<'a>(runs: impl IntoIterator<Item = &'a AgentRun>) -> GatherPreview {
    let mut p = GatherPreview::default();
    for r in runs {
        match &r.live {
            _ if !r.cwd_exists => p.skip += 1,
            None => p.resume += 1,
            Some(l) if l.tty.is_none() => p.skip += 1,
            Some(l) if l.status == LiveStatus::Idle => p.moves += 1,
            Some(_) => p.wait += 1,
        }
    }
    p
}

/// Toast copy for a `POST /api/agents/gather` result.
pub fn gather_result_message(result: &GatherResult) -> Toast {
    let count = |a: &str| result.items.iter().filter(|i| i.action == a).count();
    let opened = count("resumed") + count("moved");
    let queued = count("queued");
    let stopped = count("stopped");
    let skipped: Vec<_> = result
        .items
        .iter()
        .filter(|i| i.action == "skipped")
        .collect();
    let mut parts: Vec<String> = Vec::new();
    if opened > 0 {
        parts.push(format!("{opened} in one iTerm2 window"));
    }
    if queued > 0 {
        let whose = if queued == 1 { "its" } else { "their" };
        parts.push(format!("{queued} waiting for {whose} turn to end"));
    }
    if stopped > 0 {
        parts.push(format!("{stopped} stopped but not resumed"));
    }
    if !skipped.is_empty() {
        let mut why: Vec<&str> = Vec::new();
        for i in &skipped {
            let d = i.detail.as_deref().unwrap_or("skipped");
            if !why.contains(&d) {
                why.push(d);
            }
        }
        parts.push(format!("{} skipped ({})", skipped.len(), why.join(", ")));
    }
    let ok = opened + queued > 0;
    let body = if parts.is_empty() {
        "no runs".to_string()
    } else {
        parts.join(" · ")
    };
    Toast::new(
        format!(
            "{}: {body}",
            if ok { "Gathered" } else { "Nothing gathered" }
        ),
        if ok && stopped == 0 {
            ToastKind::Success
        } else {
            ToastKind::Error
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatherStage {
    Switch,
    Gather,
}

/// Toast copy for a failed Space switch or gather call.
pub fn gather_error_message(e: &KernelError, stage: GatherStage) -> String {
    let text = spa_error_text(e);
    match (stage, e.status()) {
        (GatherStage::Switch, Some(403)) => "Switching Spaces needs Accessibility for gctrld (System Settings → Privacy & Security → Accessibility)".into(),
        (GatherStage::Switch, Some(501)) => {
            "Space switching is off: enable the Mission Control shortcuts in Keyboard settings"
                .into()
        }
        (GatherStage::Switch, _) => format!("Space switch failed: {text}"),
        (GatherStage::Gather, Some(403)) => {
            "Automation denied — allow gctrl to control iTerm2 in System Settings".into()
        }
        (GatherStage::Gather, _) => format!("Gather failed: {text}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectOption {
    pub key: String,
    pub runs: usize,
    pub live: bool,
}

/// Every project on the board, alphabetical, for the project filter.
pub fn project_options(lanes: &[Lane]) -> Vec<ProjectOption> {
    let mut out: Vec<ProjectOption> = lanes
        .iter()
        .map(|l| ProjectOption {
            key: l.project_key.clone(),
            runs: l.total(),
            live: l.live,
        })
        .collect();
    out.sort_by(|a, b| locale_cmp(&a.key, &b.key));
    out
}

/// Lanes whose project the operator has not hidden.
pub fn visible_lanes<'a>(lanes: &'a [Lane], hidden: &HashSet<String>) -> Vec<&'a Lane> {
    lanes
        .iter()
        .filter(|l| !hidden.contains(&l.project_key))
        .collect()
}

/// Hidden set for "Live only": every project with no live run.
pub fn hide_all_but_live(options: &[ProjectOption]) -> HashSet<String> {
    options
        .iter()
        .filter(|o| !o.live)
        .map(|o| o.key.clone())
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct HandoffGroup {
    pub who: String,
    pub rows: Vec<MapHandoff>,
}

fn is_operator(who: &str) -> bool {
    who.eq_ignore_ascii_case("operator")
}

/// Hand-offs grouped by recipient in order of first appearance, operator
/// first.
pub fn handoff_groups(handoffs: &[MapHandoff]) -> Vec<HandoffGroup> {
    let mut groups: Vec<HandoffGroup> = Vec::new();
    for h in handoffs {
        match groups.iter_mut().find(|g| g.who == h.who) {
            Some(g) => g.rows.push(h.clone()),
            None => groups.push(HandoffGroup {
                who: h.who.clone(),
                rows: vec![h.clone()],
            }),
        }
    }
    let (mut ops, rest): (Vec<_>, Vec<_>) = groups.into_iter().partition(|g| is_operator(&g.who));
    ops.extend(rest);
    ops
}

/// A hand-off row's identity: every field, so a reused number with new
/// content is a different row.
pub fn handoff_key(h: &MapHandoff) -> String {
    serde_json::json!([h.n, h.who, h.kind, h.action, h.why, h.pinned]).to_string()
}

pub fn handoff_type_label(kind: &str) -> &'static str {
    match kind {
        "signoff" => "SignOff",
        "ops" => "Ops",
        _ => "Task",
    }
}

/// `\N` for a numbered row, `→` otherwise.
pub fn handoff_index(h: &MapHandoff) -> String {
    h.n.map_or_else(|| "→".to_string(), |n| format!("\\{n}"))
}

fn step_mark(status: &str) -> &'static str {
    match status {
        "completed" => "x",
        "in_progress" => ">",
        _ => " ",
    }
}

/// The map as plain text, the same brief the session-map mod copies.
pub fn map_brief(run: &AgentRun, map: &SessionMap) -> String {
    let where_ = [map.repo.as_deref(), map.branch.as_deref()]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let mut lines = vec![
        format!(
            "Session {}{}",
            run.name.as_deref().unwrap_or(&run.native_id),
            if where_.is_empty() {
                String::new()
            } else {
                format!(" [{where_}]")
            }
        ),
        format!(
            "Goal: {}",
            map.goal
                .as_deref()
                .or(run.goal.as_deref())
                .unwrap_or("(not set)")
        ),
        format!(
            "Status: {}{}",
            map.status.as_deref().unwrap_or("active"),
            map.summary
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|s| format!(" — {s}"))
                .unwrap_or_default()
        ),
    ];
    if !map.handoffs.is_empty() {
        lines.push("Hand-offs:".into());
        for g in handoff_groups(&map.handoffs) {
            for h in g.rows {
                lines.push(format!(
                    "{} {} [{}] {}{}",
                    handoff_index(&h),
                    h.who,
                    handoff_type_label(&h.kind),
                    h.action,
                    h.why
                        .as_deref()
                        .filter(|w| !w.is_empty())
                        .map(|w| format!(" — {w}"))
                        .unwrap_or_default()
                ));
            }
        }
    }
    if !map.steps.is_empty() {
        lines.push("Steps:".into());
        lines.extend(
            map.steps
                .iter()
                .map(|s| format!("- [{}] {}", step_mark(&s.status), s.text)),
        );
    }
    if !map.refs.is_empty() {
        lines.push("GitHub:".into());
        lines.extend(map.refs.iter().map(|r| {
            format!(
                "- {} {}#{}{} {}",
                ref_kind_label(&r.kind),
                r.repo,
                r.number,
                r.state
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(" ({s})"))
                    .unwrap_or_default(),
                r.roles.join(", ")
            )
        }));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::api::agents::{
        GatherItem, Harness, LiveInfo, MapRef, MapReport, MapStep, Progress, RunLinks,
    };

    fn now() -> DateTime<Utc> {
        time::parse("2026-11-28T12:00:00Z").unwrap()
    }

    fn harness_of(id: &str) -> Harness {
        match id.split(':').next() {
            Some("codex") => Harness::Codex,
            Some("hermes") => Harness::Hermes,
            Some("pi") => Harness::Pi,
            _ => Harness::ClaudeCode,
        }
    }

    /// The TS test's `run()` fixture: defaults, then `f` applies overrides.
    fn run(id: &str, f: impl FnOnce(&mut AgentRun)) -> AgentRun {
        let mut r = AgentRun {
            id: id.into(),
            harness: Harness::ClaudeCode,
            native_id: id.split_once(':').map_or(id, |(_, n)| n).into(),
            title: format!("Run {id}"),
            name: None,
            project_key: "gctrl".into(),
            cwd: "/repo/gctrl".into(),
            cwd_exists: true,
            worktree: None,
            git_branch: Some("main".into()),
            goal: None,
            progress: None,
            map: None,
            links: None,
            last_prompt: None,
            pr: None,
            cost_usd: None,
            tokens: None,
            model: None,
            started_at: "2026-11-28T10:00:00Z".into(),
            updated_at: "2026-11-28T11:00:00Z".into(),
            headless: false,
            archived: false,
            stale: false,
            live: None,
            state: RunState::Resumable,
            resume_command: Some("cd '/repo/gctrl' && claude --resume x".into()),
        };
        f(&mut r);
        r
    }

    fn live(status: LiveStatus, tty: Option<&str>) -> Option<LiveInfo> {
        Some(LiveInfo {
            pid: 1,
            tty: tty.map(str::to_string),
            status,
        })
    }

    fn message(id: &str, f: impl FnOnce(&mut InboxMessage)) -> InboxMessage {
        let mut m = InboxMessage {
            id: id.into(),
            thread_id: Some("t1".into()),
            kind: Some("permission_request".into()),
            title: Some("Allow Bash?".into()),
            status: "pending".into(),
            requires_action: true,
            expires_at: None,
            context: serde_json::Map::new(),
        };
        f(&mut m);
        m
    }

    fn ctx(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        v.as_object().cloned().unwrap()
    }

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn ids(runs: &[AgentRun]) -> Vec<&str> {
        runs.iter().map(|r| r.id.as_str()).collect()
    }

    // ── needsYouSessionIds ──

    #[test]
    fn needs_you_collects_session_ids_of_pending_actionable_unexpired_messages() {
        let msgs = vec![
            message("m1", |m| {
                m.context = ctx(serde_json::json!({"session_id": "aaa"}))
            }),
            message("m2", |m| {
                m.context = ctx(serde_json::json!({"session_id": "bbb"}));
                m.status = "resolved".into();
            }),
            message("m3", |m| {
                m.context = ctx(serde_json::json!({"session_id": "ccc"}));
                m.requires_action = false;
            }),
            message("m4", |m| {
                m.context = ctx(serde_json::json!({"session_id": "ddd"}));
                m.expires_at = Some("2026-11-28T11:00:00Z".into());
            }),
            message("m5", |m| {
                m.context = ctx(serde_json::json!({"session_id": "eee"}));
                m.expires_at = Some("2026-11-28T13:00:00Z".into());
            }),
            message("m6", |_| {}),
            message("m7", |m| {
                m.context = ctx(serde_json::json!({"session_id": 42}))
            }),
        ];
        let mut got: Vec<String> = needs_you_session_ids(&msgs, now()).into_iter().collect();
        got.sort();
        assert_eq!(got, vec!["aaa", "eee"]);
    }

    // ── columnFor ──

    #[test]
    fn column_maps_kernel_state_to_its_column() {
        let needs = set(&["live-q", "dead-q"]);
        let st = |id, s| run(id, |r| r.state = s);
        assert_eq!(
            column_for(&st("claude:a", RunState::Running), &needs),
            Column::Running
        );
        assert_eq!(
            column_for(&st("claude:b", RunState::Idle), &needs),
            Column::Idle
        );
        assert_eq!(
            column_for(&st("claude:c", RunState::Resumable), &needs),
            Column::Resumable
        );
        assert_eq!(
            column_for(&st("claude:d", RunState::Done), &needs),
            Column::Done
        );
    }

    #[test]
    fn column_puts_a_live_run_with_an_open_request_in_needs_you() {
        let needs = set(&["live-q", "dead-q"]);
        let r = run("claude:live-q", |r| {
            r.state = RunState::Idle;
            r.live = live(LiveStatus::Idle, None);
        });
        assert_eq!(column_for(&r, &needs), Column::NeedsYou);
    }

    #[test]
    fn column_keeps_a_dead_or_done_run_out_of_needs_you() {
        let needs = set(&["live-q", "dead-q"]);
        let dead = run("claude:dead-q", |r| r.state = RunState::Resumable);
        assert_eq!(column_for(&dead, &needs), Column::Resumable);
        let done = run("claude:live-q", |r| r.state = RunState::Done);
        assert_eq!(column_for(&done, &needs), Column::Done);
    }

    // ── buildLanes ──

    #[test]
    fn lanes_group_by_project_and_sort_by_most_urgent_column_then_recency() {
        let runs = vec![
            run("claude:old", |r| {
                r.project_key = "alpha".into();
                r.updated_at = "2026-11-28T09:00:00Z".into();
            }),
            run("claude:busy", |r| {
                r.project_key = "beta".into();
                r.state = RunState::Running;
                r.live = live(LiveStatus::Busy, Some("/dev/ttys001"));
                r.updated_at = "2026-11-28T08:00:00Z".into();
            }),
            run("codex:fresh", |r| {
                r.harness = Harness::Codex;
                r.project_key = "gamma".into();
                r.updated_at = "2026-11-28T11:30:00Z".into();
            }),
            run("claude:ask", |r| {
                r.project_key = "delta".into();
                r.state = RunState::Idle;
                r.live = live(LiveStatus::Idle, None);
                r.updated_at = "2026-11-27T08:00:00Z".into();
            }),
        ];
        let lanes = build_lanes(&runs, &set(&["ask"]));
        let keys: Vec<&str> = lanes.iter().map(|l| l.project_key.as_str()).collect();
        assert_eq!(keys, vec!["delta", "beta", "gamma", "alpha"]);
        assert_eq!(ids(lanes[0].column(Column::NeedsYou)), vec!["claude:ask"]);
    }

    #[test]
    fn lanes_sort_cards_newest_first_and_mark_live_lanes() {
        let lanes = build_lanes(
            &[
                run("claude:a", |r| r.updated_at = "2026-11-28T09:00:00Z".into()),
                run("claude:b", |r| r.updated_at = "2026-11-28T11:00:00Z".into()),
                run("claude:c", |r| {
                    r.state = RunState::Idle;
                    r.live = live(LiveStatus::Idle, None);
                    r.project_key = "other".into();
                }),
            ],
            &HashSet::new(),
        );
        let gctrl = lanes.iter().find(|l| l.project_key == "gctrl").unwrap();
        let other = lanes.iter().find(|l| l.project_key == "other").unwrap();
        assert_eq!(
            ids(gctrl.column(Column::Resumable)),
            vec!["claude:b", "claude:a"]
        );
        assert!(!gctrl.live);
        assert!(other.live);
        assert_eq!(gctrl.counts, [0, 0, 0, 2, 0]);
    }

    // ── laneSummary ──

    #[test]
    fn lane_summary_lists_non_empty_columns_and_the_last_activity() {
        let lanes = build_lanes(
            &[
                run("claude:a", |r| r.updated_at = "2026-11-26T12:00:00Z".into()),
                run("codex:b", |r| {
                    r.harness = Harness::Codex;
                    r.state = RunState::Done;
                    r.updated_at = "2026-11-25T12:00:00Z".into();
                }),
            ],
            &HashSet::new(),
        );
        assert_eq!(
            lane_summary(&lanes[0], now()),
            "1 resumable · 1 done · last active 2d ago"
        );
    }

    // ── relativeTime ──

    #[test]
    fn relative_time_buckets_by_minute_hour_and_day() {
        assert_eq!(time::relative("2026-11-28T11:59:40Z", now()), "just now");
        assert_eq!(time::relative("2026-11-28T11:55:00Z", now()), "5m ago");
        assert_eq!(time::relative("2026-11-28T09:00:00Z", now()), "3h ago");
        assert_eq!(time::relative("2026-11-20T12:00:00Z", now()), "8d ago");
    }

    // ── cardHeadline ──

    #[test]
    fn headline_prefers_the_name_then_agent_harness() {
        let a = run("claude:a", |r| {
            r.name = Some("s-agent-panel".into());
            r.title = "agent panel".into();
        });
        assert_eq!(card_headline(&a), "s-agent-panel");
        let b = run("claude:b", |r| r.title = "Fix the build".into());
        assert_eq!(card_headline(&b), "agent-claudecode");
        let c = run("codex:c", |r| r.harness = Harness::Codex);
        assert_eq!(card_headline(&c), "agent-codex");
        let d = run("pi:d", |r| r.harness = harness_of("pi:d"));
        assert_eq!(card_headline(&d), "agent-pi");
    }

    // ── formatUsage ──

    #[test]
    fn usage_shows_cost_for_claude_and_tokens_for_codex() {
        assert_eq!(
            format_usage(&run("claude:a", |r| r.cost_usd = Some(3.104))).as_deref(),
            Some("$3.10")
        );
        let tok = |n| run("codex:b", move |r| r.tokens = Some(n));
        assert_eq!(format_usage(&tok(12_345)).as_deref(), Some("12.3k tok"));
        assert_eq!(format_usage(&tok(2_500_000)).as_deref(), Some("2.5M tok"));
        assert_eq!(format_usage(&run("claude:d", |_| {})), None);
    }

    // ── openResultMessage ──

    fn open_result(action: &str, detail: Option<&str>, command: Option<&str>) -> OpenResult {
        OpenResult {
            action: action.into(),
            detail: detail.map(str::to_string),
            command: command.map(str::to_string),
        }
    }

    #[test]
    fn open_result_describes_each_action() {
        assert_eq!(
            open_result_message(&open_result("focused", Some("iTerm2"), None)),
            Toast::new("Focused iTerm2", ToastKind::Success)
        );
        assert_eq!(
            open_result_message(&open_result(
                "launched",
                None,
                Some("cd x && claude --resume y")
            )),
            Toast::new("Resumed in a new iTerm2 tab", ToastKind::Success)
        );
        assert_eq!(
            open_result_message(&open_result("none", Some("terminal_not_found"), None)),
            Toast::new(
                "Live, but its terminal pane was not found",
                ToastKind::Error
            )
        );
        assert_eq!(
            open_result_message(&open_result(
                "would_launched",
                None,
                Some("cd x && claude --resume y")
            )),
            Toast::new(
                "Dry run: would launch `cd x && claude --resume y`",
                ToastKind::Success
            )
        );
    }

    // ── openErrorMessage ──

    fn status(status: u16, body: &str) -> KernelError {
        KernelError::Status {
            status,
            body: body.into(),
        }
    }

    #[test]
    fn open_error_maps_kernel_status_codes_to_operator_copy() {
        assert_eq!(
            open_error_message(&status(409, "cwd_missing")),
            "Worktree removed — cannot resume here"
        );
        assert_eq!(
            open_error_message(&status(403, "automation denied")),
            "Automation denied — allow gctrl to control iTerm2 in System Settings"
        );
        assert_eq!(
            open_error_message(&status(404, "unknown run")),
            "Run no longer exists"
        );
        assert_eq!(
            open_error_message(&status(502, "boom")),
            "Open failed: 502: boom"
        );
    }

    // ── gather ──

    #[test]
    fn gather_previews_how_each_selected_run_moves() {
        let runs = [
            run("claude:a", |_| {}),
            run("codex:b", |r| {
                r.live = live(LiveStatus::Idle, Some("/dev/ttys001"))
            }),
            run("hermes:c", |r| {
                r.live = live(LiveStatus::Busy, Some("/dev/ttys001"))
            }),
            run("pi:d", |r| {
                r.live = live(LiveStatus::Unknown, Some("/dev/ttys001"))
            }),
            run("claude:e", |r| r.cwd_exists = false),
            run("claude:f", |r| r.live = live(LiveStatus::Idle, None)),
        ];
        assert_eq!(
            gather_preview(&runs),
            GatherPreview {
                resume: 1,
                moves: 1,
                wait: 2,
                skip: 2
            }
        );
    }

    fn item(id: &str, action: &str, detail: Option<&str>) -> GatherItem {
        GatherItem {
            id: id.into(),
            action: action.into(),
            detail: detail.map(str::to_string),
        }
    }

    #[test]
    fn gather_summarizes_a_result() {
        let t = gather_result_message(&GatherResult {
            window_id: Some(7),
            items: vec![
                item("a", "resumed", None),
                item("b", "moved", None),
                item("c", "queued", None),
                item("d", "skipped", Some("cwd_missing")),
            ],
        });
        assert_eq!(t.kind, ToastKind::Success);
        assert_eq!(
            t.message,
            "Gathered: 2 in one iTerm2 window · 1 waiting for its turn to end · 1 skipped (cwd_missing)"
        );
        let none = gather_result_message(&GatherResult {
            window_id: None,
            items: vec![item("a", "skipped", Some("unknown_run"))],
        });
        assert_eq!(none.kind, ToastKind::Error);
    }

    #[test]
    fn gather_explains_switch_and_gather_failures() {
        assert!(
            gather_error_message(&status(403, "denied"), GatherStage::Switch)
                .contains("Accessibility")
        );
        assert!(
            gather_error_message(&status(501, "off"), GatherStage::Switch)
                .contains("Mission Control")
        );
        assert!(
            gather_error_message(&status(403, "x"), GatherStage::Gather)
                .contains("Automation denied")
        );
    }

    // ── goal and progress ──

    fn progress(f: impl FnOnce(&mut Progress)) -> Option<Progress> {
        let mut p = Progress {
            status: Some("active".into()),
            ..Default::default()
        };
        f(&mut p);
        Some(p)
    }

    #[test]
    fn goal_leads_and_never_repeats_the_headline() {
        let named = |id, name: &str, f: &dyn Fn(&mut AgentRun)| {
            run(id, |r| {
                r.name = Some(name.into());
                f(r)
            })
        };
        assert_eq!(
            card_goal(&named("claude:a", "s-x", &|r| r.goal =
                Some("Ship the parser".into())))
            .as_deref(),
            Some("Ship the parser")
        );
        assert_eq!(
            card_goal(&named("codex:b", "Fix login", &|r| r.goal =
                Some("Fix login".into()))),
            None
        );
        assert_eq!(
            card_goal(&named("claude:c", "s-y", &|r| r.title = "Refactor auth".into())).as_deref(),
            Some("Refactor auth")
        );
        assert_eq!(
            card_goal(&run("claude:d", |r| r.title = "Only title".into())).as_deref(),
            Some("Only title")
        );
        assert_eq!(
            card_goal(&named("claude:e", "Same", &|r| r.title = "Same".into())),
            None
        );
    }

    #[test]
    fn progress_shows_the_current_step_else_the_summary_with_the_step_count() {
        let step = run("claude:a", |r| {
            r.progress = progress(|p| {
                p.current_step = Some("review".into());
                p.steps_done = 2;
                p.steps_total = 4;
            })
        });
        assert_eq!(card_progress(&step).as_deref(), Some("review · 2/4"));
        let summary = run("claude:b", |r| {
            r.progress = progress(|p| p.summary = Some("tests green".into()))
        });
        assert_eq!(card_progress(&summary).as_deref(), Some("tests green"));
        assert_eq!(card_progress(&run("claude:c", |_| {})), None);
    }

    #[test]
    fn a_live_blocked_or_handoff_run_moves_to_needs_you() {
        let none = HashSet::new();
        let blocked = run("claude:a", |r| {
            r.state = RunState::Idle;
            r.live = live(LiveStatus::Idle, Some("/dev/ttys001"));
            r.progress = progress(|p| p.status = Some("blocked".into()));
        });
        assert_eq!(column_for(&blocked, &none), Column::NeedsYou);
        let ended = run("claude:b", |r| {
            r.state = RunState::Resumable;
            r.progress = progress(|p| p.status = Some("handoff".into()));
        });
        assert_eq!(column_for(&ended, &none), Column::Resumable);
        let active = run("claude:c", |r| {
            r.state = RunState::Idle;
            r.live = live(LiveStatus::Idle, Some("/dev/ttys001"));
            r.progress = progress(|_| {});
        });
        assert_eq!(column_for(&active, &none), Column::Idle);
    }

    // ── project filter ──

    fn filter_lanes() -> Vec<Lane> {
        build_lanes(
            &[
                run("claude:a", |r| {
                    r.project_key = "web".into();
                    r.state = RunState::Idle;
                    r.live = live(LiveStatus::Idle, Some("/dev/ttys001"));
                }),
                run("claude:b", |r| r.project_key = "api".into()),
                run("codex:c", |r| r.project_key = "api".into()),
            ],
            &HashSet::new(),
        )
    }

    #[test]
    fn filter_lists_projects_alphabetically_with_run_counts_and_liveness() {
        assert_eq!(
            project_options(&filter_lanes()),
            vec![
                ProjectOption {
                    key: "api".into(),
                    runs: 2,
                    live: false
                },
                ProjectOption {
                    key: "web".into(),
                    runs: 1,
                    live: true
                },
            ]
        );
    }

    #[test]
    fn filter_hides_the_projects_the_operator_unticked() {
        let lanes = filter_lanes();
        let mut all: Vec<&str> = visible_lanes(&lanes, &HashSet::new())
            .iter()
            .map(|l| l.project_key.as_str())
            .collect();
        all.sort();
        assert_eq!(all, vec!["api", "web"]);
        let shown: Vec<&str> = visible_lanes(&lanes, &set(&["api"]))
            .iter()
            .map(|l| l.project_key.as_str())
            .collect();
        assert_eq!(shown, vec!["web"]);
    }

    #[test]
    fn live_only_hides_every_project_without_a_live_run() {
        let hidden: Vec<String> = hide_all_but_live(&project_options(&filter_lanes()))
            .into_iter()
            .collect();
        assert_eq!(hidden, vec!["api"]);
    }

    // ── session map ──

    fn sample_map() -> SessionMap {
        SessionMap {
            source: "session-map".into(),
            goal: Some("Ship the panel".into()),
            status: Some("active".into()),
            summary: Some("pane done".into()),
            steps: vec![
                MapStep {
                    text: "scan".into(),
                    status: "completed".into(),
                },
                MapStep {
                    text: "pane".into(),
                    status: "in_progress".into(),
                },
            ],
            handoffs: vec![
                MapHandoff {
                    who: "codex".into(),
                    kind: "task".into(),
                    action: "Fix lipo".into(),
                    why: None,
                    n: None,
                    pinned: false,
                },
                MapHandoff {
                    who: "operator".into(),
                    kind: "ops".into(),
                    action: "Grant Accessibility".into(),
                    why: Some("binary swap".into()),
                    n: Some(1),
                    pinned: false,
                },
            ],
            refs: vec![MapRef {
                kind: "pr".into(),
                repo: "acme/api".into(),
                number: 7,
                url: "https://github.com/acme/api/pull/7".into(),
                roles: vec!["created".into()],
                title: None,
                state: Some("OPEN".into()),
            }],
            reports: vec![],
            repo: Some("acme/api".into()),
            branch: Some("main".into()),
            ..Default::default()
        }
    }

    #[test]
    fn handoffs_group_with_the_operator_first() {
        let who: Vec<String> = handoff_groups(&sample_map().handoffs)
            .into_iter()
            .map(|g| g.who)
            .collect();
        assert_eq!(who, vec!["operator", "codex"]);
    }

    #[test]
    fn brief_renders_what_the_session_map_mod_copies() {
        let r = run("claude:a", |r| r.name = Some("s-panel".into()));
        assert_eq!(
            map_brief(&r, &sample_map()),
            [
                "Session s-panel [acme/api · main]",
                "Goal: Ship the panel",
                "Status: active — pane done",
                "Hand-offs:",
                "\\1 operator [Ops] Grant Accessibility — binary swap",
                "→ codex [Task] Fix lipo",
                "Steps:",
                "- [x] scan",
                "- [>] pane",
                "GitHub:",
                "- PR acme/api#7 (OPEN) created",
            ]
            .join("\n")
        );
    }

    // ── laneLinks ──

    fn pr_ref(n: u64, state: &str) -> MapRef {
        MapRef {
            kind: "pr".into(),
            repo: "OpenHackersClub/gctrl".into(),
            number: n,
            url: format!("https://github.com/OpenHackersClub/gctrl/pull/{n}"),
            roles: vec!["created".into()],
            title: Some(format!("PR {n}")),
            state: Some(state.into()),
        }
    }

    fn links(refs: Vec<MapRef>, reports: Vec<MapReport>, at: &str) -> Option<RunLinks> {
        Some(RunLinks {
            refs,
            reports,
            at: at.into(),
        })
    }

    #[test]
    fn links_list_each_pr_once_at_its_newest_time_newest_first_without_stale_runs() {
        let runs = [
            run("claude:a", |r| {
                r.links = links(vec![pr_ref(243, "merged")], vec![], "2026-11-28T09:00:00Z")
            }),
            run("claude:b", |r| {
                r.links = links(
                    vec![pr_ref(247, "open"), pr_ref(243, "merged")],
                    vec![
                        MapReport {
                            slug: "plan".into(),
                            url: Some("https://r.example/plan".into()),
                            path: None,
                            unanswered: Some(2),
                            done: false,
                        },
                        MapReport {
                            slug: "notes".into(),
                            url: None,
                            path: Some("/tmp/notes.mdx".into()),
                            unanswered: None,
                            done: true,
                        },
                    ],
                    "2026-11-28T11:30:00.000Z",
                )
            }),
            run("claude:c", |r| {
                r.stale = true;
                r.links = links(vec![pr_ref(100, "open")], vec![], "2026-11-01T00:00:00Z");
            }),
            run("claude:d", |r| {
                r.links = links(vec![pr_ref(245, "open")], vec![], "2026-11-28T10:00:00Z")
            }),
        ];
        let got = lane_links(&runs);
        let labels: Vec<&str> = got.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "PR gctrl#247",
                "PR gctrl#243",
                "plan",
                "notes",
                "PR gctrl#245"
            ]
        );
        let find = |label: &str| got.iter().find(|l| l.label == label).unwrap();
        assert_eq!(find("PR gctrl#243").at, "2026-11-28T11:30:00.000Z");
        assert_eq!(find("plan").state.as_deref(), Some("2 unanswered"));
        // A report with no https page has no link.
        assert_eq!(find("notes").url, None);
        assert_eq!(find("notes").state.as_deref(), Some("answered"));
    }

    #[test]
    fn links_are_put_on_the_lane() {
        let lanes = build_lanes(
            &[run("claude:a", |r| {
                r.links = links(vec![pr_ref(1, "open")], vec![], "2026-11-28T09:00:00Z")
            })],
            &HashSet::new(),
        );
        let keys: Vec<&str> = lanes[0].links.iter().map(|l| l.key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["https://github.com/OpenHackersClub/gctrl/pull/1"]
        );
    }

    #[test]
    fn to_fixed_rounds_ties_away_from_zero_like_js() {
        assert_eq!(to_fixed(0.25, 1), "0.3");
        assert_eq!(to_fixed(3.104, 2), "3.10");
        assert_eq!(to_fixed(12.345, 1), "12.3");
    }
}
