//! What each graph view draws, derived from the kernel's responses: the
//! network's visible nodes and edges, the task graph's layout input, the
//! Tasks view's run list, and the shape keys that decide when a layout is
//! reused.

use super::layout::{self, LayeredNode, Layout};
use crate::kernel::api::agents::{
    AgentRun, Capture, GraphEdge, GraphResponse, TaskNode, TasksResponse,
};
use crate::ui::time;
use crate::views::agents::lanes::{Column, card_headline, column_for, millis};
use chrono::{DateTime, Duration, Utc};
use std::collections::{HashMap, HashSet};

pub const RUN_NODE: (f32, f32) = (204., 56.);
pub const AGENT_NODE: (f32, f32) = (124., 32.);
pub const TASK_NODE: (f32, f32) = (204., 58.);

/// Which edges the network shows, by `last_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    #[default]
    Week,
    All,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NetKind {
    Run {
        /// Board column the run sits in.
        column: Column,
        project: String,
        /// `name [/worktree]`.
        title: String,
        /// Tooltip text.
        detail: String,
    },
    /// An agent a hand-off names that is no run.
    Agent { label: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct NetNode {
    pub id: String,
    pub kind: NetKind,
}

impl NetNode {
    pub fn size(&self) -> (f32, f32) {
        match self.kind {
            NetKind::Run { .. } => RUN_NODE,
            NetKind::Agent { .. } => AGENT_NODE,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NetEdge {
    /// Indexes into [`NetModel::nodes`].
    pub from: usize,
    pub to: usize,
    pub edge: GraphEdge,
}

/// The visible part of the agent network.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NetModel {
    pub nodes: Vec<NetNode>,
    pub edges: Vec<NetEdge>,
}

/// Key of the network's shape: nodes and edge endpoints, not counts or
/// times. Layouts are reused while it holds.
pub fn network_shape(m: &NetModel) -> Vec<String> {
    m.nodes
        .iter()
        .map(|n| n.id.clone())
        .chain(
            m.edges
                .iter()
                .map(|e| format!("{}>{}:{}", e.from, e.to, e.edge.kind)),
        )
        .collect()
}

/// The network without hidden projects' runs, and for [`Range::Week`]
/// without edges older than 7 days. A node stays only while a shown edge
/// touches it. Nodes sort by project and id, runs before agents, so the
/// order does not depend on the response's.
pub fn network_model(
    resp: &GraphResponse,
    hidden: &HashSet<String>,
    range: Range,
    needs_you: &HashSet<String>,
    now: DateTime<Utc>,
) -> NetModel {
    let runs: HashMap<&str, &AgentRun> = resp.runs.iter().map(|r| (r.id.as_str(), r)).collect();
    let agents: HashMap<&str, &str> = resp
        .agents
        .iter()
        .map(|a| (a.id.as_str(), a.label.as_str()))
        .collect();
    let cutoff = (now - Duration::days(7)).timestamp_millis();
    let known = |id: &str| match runs.get(id) {
        Some(r) => !hidden.contains(&r.project_key),
        None => agents.contains_key(id),
    };
    let kept: Vec<&GraphEdge> = resp
        .edges
        .iter()
        .filter(|e| known(&e.from) && known(&e.to))
        .filter(|e| {
            range == Range::All
                || e.last_at
                    .as_deref()
                    .and_then(time::parse)
                    .is_none_or(|t| t.timestamp_millis() >= cutoff)
        })
        .collect();

    let touched: HashSet<&str> = kept
        .iter()
        .flat_map(|e| [e.from.as_str(), e.to.as_str()])
        .collect();
    let mut run_ids: Vec<&AgentRun> = resp
        .runs
        .iter()
        .filter(|r| touched.contains(r.id.as_str()))
        .collect();
    run_ids.sort_by(|a, b| (&a.project_key, &a.id).cmp(&(&b.project_key, &b.id)));
    let mut agent_ids: Vec<(&str, &str)> = agents
        .iter()
        .filter(|(id, _)| touched.contains(**id))
        .map(|(id, label)| (*id, *label))
        .collect();
    agent_ids.sort();

    let mut nodes: Vec<NetNode> = run_ids
        .into_iter()
        .map(|r| NetNode {
            id: r.id.clone(),
            kind: NetKind::Run {
                column: column_for(r, needs_you),
                project: r.project_key.clone(),
                title: run_title(r),
                detail: run_detail(r),
            },
        })
        .collect();
    nodes.extend(agent_ids.into_iter().map(|(id, label)| NetNode {
        id: id.to_string(),
        kind: NetKind::Agent {
            label: label.to_string(),
        },
    }));
    let index: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let edges = kept
        .into_iter()
        .filter_map(|e| {
            Some(NetEdge {
                from: *index.get(e.from.as_str())?,
                to: *index.get(e.to.as_str())?,
                edge: e.clone(),
            })
        })
        .collect();
    NetModel { nodes, edges }
}

/// `name [/worktree]`.
fn run_title(r: &AgentRun) -> String {
    match &r.worktree {
        Some(w) => format!("{} [/{w}]", card_headline(r)),
        None => card_headline(r),
    }
}

fn run_detail(r: &AgentRun) -> String {
    [
        Some(run_title(r)),
        r.goal.as_ref().map(|g| format!("Goal: {g}")),
        r.git_branch.clone(),
        Some(format!("{} · {}", r.harness.as_str(), r.state.as_str())),
        Some("Click to inspect, double-click to open in iTerm2".to_string()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n")
}

/// Positions for the network's nodes.
pub fn network_layout(m: &NetModel) -> Layout {
    let sizes: Vec<(f32, f32)> = m.nodes.iter().map(NetNode::size).collect();
    let edges: Vec<(usize, usize)> = m.edges.iter().map(|e| (e.from, e.to)).collect();
    layout::force(&sizes, &edges)
}

/// A run's task graph with edges resolved to node indexes. Edges that name
/// an unknown node are dropped.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TaskModel {
    pub edges: Vec<(usize, usize, String)>,
}

pub fn task_model(resp: &TasksResponse) -> TaskModel {
    let index: HashMap<&str, usize> = resp
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let edges = resp
        .edges
        .iter()
        .filter_map(|e| {
            Some((
                *index.get(e.from.as_str())?,
                *index.get(e.to.as_str())?,
                e.kind.clone(),
            ))
        })
        .collect();
    TaskModel { edges }
}

/// Key of the task graph's shape: node ids and kinds, edge endpoints.
pub fn task_shape(resp: &TasksResponse, m: &TaskModel) -> Vec<String> {
    resp.nodes
        .iter()
        .map(|n| format!("{}:{}", n.kind, n.id))
        .chain(m.edges.iter().map(|(a, b, k)| format!("{a}>{b}:{k}")))
        .collect()
}

/// Left-to-right layout: the goal and the steps pin to one row.
pub fn task_layout(resp: &TasksResponse, m: &TaskModel) -> Layout {
    let nodes: Vec<LayeredNode> = resp
        .nodes
        .iter()
        .map(|n| LayeredNode {
            w: TASK_NODE.0,
            h: TASK_NODE.1,
            pinned: matches!(n.kind.as_str(), "goal" | "step"),
        })
        .collect();
    let edges: Vec<(usize, usize)> = m.edges.iter().map(|(a, b, _)| (*a, *b)).collect();
    layout::layered(&nodes, &edges)
}

/// Text of a task node's tooltip.
pub fn task_tooltip(n: &TaskNode) -> String {
    [
        Some(n.label.clone()),
        n.status.clone(),
        n.detail.clone(),
        n.at.as_ref().map(|t| format!("started {t}")),
        n.done_at.as_ref().map(|t| format!("done {t}")),
        n.url.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n")
}

/// The Tasks view's list: runs matching every typed word against name,
/// title, goal, project and branch; live runs first, then newest.
pub fn task_runs<'a>(runs: &'a [AgentRun], query: &str) -> Vec<&'a AgentRun> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut shown: Vec<&AgentRun> = runs
        .iter()
        .filter(|r| {
            let hay = [
                r.name.as_deref(),
                Some(r.title.as_str()),
                r.goal.as_deref(),
                Some(r.project_key.as_str()),
                r.git_branch.as_deref(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n")
            .to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect();
    shown.sort_by(|a, b| {
        b.live
            .is_some()
            .cmp(&a.live.is_some())
            .then_with(|| millis(&b.updated_at).cmp(&millis(&a.updated_at)))
    });
    shown
}

/// Captures per node id.
pub fn capture_counts(captures: &[Capture]) -> HashMap<&str, usize> {
    let mut counts = HashMap::new();
    for c in captures {
        *counts.entry(c.node.as_str()).or_insert(0) += 1;
    }
    counts
}

/// The strip's captures, newest first: all of them, or the ones that belong
/// to `node`. Captures without a time follow the dated ones in kernel order.
pub fn strip<'a>(captures: &'a [Capture], node: Option<&str>) -> Vec<&'a Capture> {
    let mut shown: Vec<&Capture> = captures
        .iter()
        .filter(|c| node.is_none_or(|n| c.node == n))
        .collect();
    shown.sort_by_key(|c| std::cmp::Reverse(c.at.as_deref().map_or(i64::MIN, millis)));
    shown
}

/// The id `step` rows from `current` in `ids`, clamped to the ends; the
/// first id when nothing is selected.
pub fn move_selection(ids: &[&str], current: Option<&str>, step: isize) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let next = match ids.iter().position(|i| Some(*i) == current) {
        None => 0,
        Some(i) => (i as isize + step).clamp(0, ids.len() as isize - 1) as usize,
    };
    Some(ids[next].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::api::agents::{GraphAgent, Harness, LiveInfo, LiveStatus, RunState};
    use crate::kernel::api::agents::{TaskEdge, Truncated};

    fn run(id: &str, project: &str) -> AgentRun {
        serde_json::from_value(serde_json::json!({
            "id": id, "harness": "claude-code", "native_id": id, "title": id,
            "name": id, "project_key": project, "cwd": "/w", "cwd_exists": true,
            "started_at": "2026-12-10T00:00:00Z", "updated_at": "2026-12-10T00:00:00Z",
            "state": "idle"
        }))
        .unwrap()
    }

    fn edge(from: &str, to: &str, kind: &str, last: &str) -> GraphEdge {
        GraphEdge {
            from: from.into(),
            to: to.into(),
            kind: kind.into(),
            count: 2,
            first_at: None,
            last_at: Some(last.into()),
            summary: None,
        }
    }

    fn now() -> DateTime<Utc> {
        time::parse("2026-12-10T12:00:00Z").unwrap()
    }

    fn net() -> GraphResponse {
        GraphResponse {
            generated_at: String::new(),
            complete: true,
            runs: vec![run("claude:b", "web"), run("claude:a", "api")],
            agents: vec![GraphAgent {
                id: "who:codex".into(),
                label: "codex".into(),
            }],
            edges: vec![
                edge("claude:a", "claude:b", "message", "2026-12-10T08:00:00Z"),
                edge("claude:b", "who:codex", "handoff", "2026-11-01T08:00:00Z"),
            ],
            unresolved: 0,
        }
    }

    #[test]
    fn nodes_sort_by_project_and_runs_come_before_agents() {
        let m = network_model(&net(), &HashSet::new(), Range::All, &HashSet::new(), now());
        let ids: Vec<&str> = m.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["claude:a", "claude:b", "who:codex"]);
        assert_eq!(m.edges.len(), 2);
        assert_eq!((m.edges[0].from, m.edges[0].to), (0, 1));
    }

    #[test]
    fn the_week_range_drops_old_edges_and_the_nodes_only_they_touch() {
        let m = network_model(&net(), &HashSet::new(), Range::Week, &HashSet::new(), now());
        let ids: Vec<&str> = m.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["claude:a", "claude:b"]);
        assert_eq!(m.edges.len(), 1);
    }

    #[test]
    fn hidden_projects_leave_out_their_runs_and_edges() {
        let hidden = HashSet::from(["web".to_string()]);
        let m = network_model(&net(), &hidden, Range::All, &HashSet::new(), now());
        assert!(m.nodes.is_empty() && m.edges.is_empty());
    }

    #[test]
    fn the_shape_ignores_counts_and_times_but_not_endpoints() {
        let a = network_model(&net(), &HashSet::new(), Range::All, &HashSet::new(), now());
        let mut changed = net();
        changed.edges[0].count = 99;
        changed.edges[0].last_at = Some("2026-12-10T11:00:00Z".into());
        let b = network_model(
            &changed,
            &HashSet::new(),
            Range::All,
            &HashSet::new(),
            now(),
        );
        assert_eq!(network_shape(&a), network_shape(&b));
        changed.edges.pop();
        let c = network_model(
            &changed,
            &HashSet::new(),
            Range::All,
            &HashSet::new(),
            now(),
        );
        assert_ne!(network_shape(&a), network_shape(&c));
    }

    #[test]
    fn a_blocked_live_run_sits_in_needs_you() {
        let mut resp = net();
        resp.runs[1].progress = Some(crate::kernel::api::agents::Progress {
            status: Some("blocked".into()),
            ..Default::default()
        });
        resp.runs[1].live = Some(LiveInfo {
            pid: 1,
            tty: None,
            status: LiveStatus::Idle,
        });
        let m = network_model(&resp, &HashSet::new(), Range::All, &HashSet::new(), now());
        let NetKind::Run { column, .. } = &m.nodes[0].kind else {
            panic!("run node");
        };
        assert_eq!(*column, Column::NeedsYou);
    }

    #[test]
    fn the_network_layout_is_stable_for_one_shape() {
        let m = network_model(&net(), &HashSet::new(), Range::All, &HashSet::new(), now());
        assert_eq!(network_layout(&m), network_layout(&m));
    }

    fn node(id: &str, kind: &str) -> TaskNode {
        TaskNode {
            id: id.into(),
            kind: kind.into(),
            label: id.into(),
            status: None,
            detail: None,
            at: None,
            done_at: None,
            run: None,
            url: None,
        }
    }

    fn tasks() -> TasksResponse {
        let e = |a: &str, b: &str, k: &str| TaskEdge {
            from: a.into(),
            to: b.into(),
            kind: k.into(),
        };
        TasksResponse {
            id: "claude:a".into(),
            complete: true,
            nodes: vec![
                node("goal", "goal"),
                node("step:1", "step"),
                node("step:2", "step"),
                node("agent:x", "subagent"),
            ],
            edges: vec![
                e("goal", "step:1", "step"),
                e("goal", "step:2", "step"),
                e("step:1", "step:2", "next"),
                e("step:1", "agent:x", "spawned"),
                e("step:1", "gone", "task"),
            ],
            captures: Vec::new(),
            truncated: Truncated::default(),
        }
    }

    #[test]
    fn task_edges_to_unknown_nodes_are_dropped() {
        let m = task_model(&tasks());
        assert_eq!(m.edges.len(), 4);
    }

    #[test]
    fn task_layout_keeps_the_step_order_and_puts_the_subagent_after_its_step() {
        let t = tasks();
        let l = task_layout(&t, &task_model(&t));
        assert!(l.rects[1].x < l.rects[2].x);
        assert_eq!(l.rects[1].y, l.rects[2].y);
        assert!(l.rects[3].x > l.rects[1].x);
    }

    #[test]
    fn the_task_shape_changes_with_nodes_not_with_status() {
        let mut t = tasks();
        let before = task_shape(&t, &task_model(&t));
        t.nodes[1].status = Some("completed".into());
        assert_eq!(before, task_shape(&t, &task_model(&t)));
        t.nodes.push(node("task:1", "task"));
        assert_ne!(before, task_shape(&t, &task_model(&t)));
    }

    #[test]
    fn task_runs_lists_live_first_then_newest_and_matches_every_word() {
        let mut a = run("claude:a", "api");
        a.updated_at = "2026-12-09T00:00:00Z".into();
        let mut b = run("claude:b", "web");
        b.updated_at = "2026-12-10T00:00:00Z".into();
        let mut c = run("claude:c", "api");
        c.updated_at = "2026-12-01T00:00:00Z".into();
        c.state = RunState::Idle;
        c.live = Some(LiveInfo {
            pid: 1,
            tty: None,
            status: LiveStatus::Idle,
        });
        c.git_branch = Some("fix/search".into());
        c.harness = Harness::Codex;
        let runs = vec![a, b, c];
        let ids =
            |q: &str| -> Vec<String> { task_runs(&runs, q).iter().map(|r| r.id.clone()).collect() };
        assert_eq!(ids(""), ["claude:c", "claude:b", "claude:a"]);
        assert_eq!(ids("api SEARCH"), ["claude:c"]);
        assert_eq!(ids("api"), ["claude:c", "claude:a"]);
        assert!(ids("api web").is_empty());
    }

    fn capture(id: &str, node: &str, at: Option<&str>) -> Capture {
        Capture {
            id: id.into(),
            node: node.into(),
            source: "posted".into(),
            label: id.into(),
            caption: None,
            media_type: "image/png".into(),
            at: at.map(String::from),
        }
    }

    #[test]
    fn the_strip_is_newest_first_and_filters_by_node() {
        let all = vec![
            capture("old", "step:1", Some("2026-12-10T08:00:00Z")),
            capture("undated", "goal", None),
            capture("new", "agent:x", Some("2026-12-10T09:00:00Z")),
            capture("mid", "step:1", Some("2026-12-10T08:30:00Z")),
        ];
        let ids = |node: Option<&str>| -> Vec<&str> {
            strip(&all, node).iter().map(|c| c.id.as_str()).collect()
        };
        assert_eq!(ids(None), ["new", "mid", "old", "undated"]);
        assert_eq!(ids(Some("step:1")), ["mid", "old"]);
        assert!(ids(Some("task:9")).is_empty());
        let counts = capture_counts(&all);
        assert_eq!(counts["step:1"], 2);
        assert_eq!(counts.get("task:9"), None);
    }

    #[test]
    fn selection_moves_and_clamps() {
        let ids = ["a", "b", "c"];
        assert_eq!(move_selection(&ids, None, 1).as_deref(), Some("a"));
        assert_eq!(move_selection(&ids, Some("a"), 1).as_deref(), Some("b"));
        assert_eq!(move_selection(&ids, Some("c"), 1).as_deref(), Some("c"));
        assert_eq!(move_selection(&ids, Some("a"), -1).as_deref(), Some("a"));
        assert_eq!(move_selection(&[], Some("a"), 1), None);
    }
}
