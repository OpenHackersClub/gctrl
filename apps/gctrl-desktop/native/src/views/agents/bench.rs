//! Benchmark mode, compiled only with `--features bench`
//! (desktop-gpui.md § Performance Budgets). With `--bench-fixture
//! <file.json>`, the agents view reads its runs from the file, which
//! `apps/gctrl-desktop/bench/ui-runtime/fixture.py` writes, instead of the
//! kernel. Every other route still goes to the kernel.
//!
//! The protocol matches the minimal GPUI app in `bench/ui-runtime/gpui`:
//!
//! - `READY <epoch_ms>` on the frame after the first frame that shows the
//!   board.
//! - With `--updates=K`, K full board rebuilds 250 ms apart, each with every
//!   title changed, then `UPDATES [ms,…]`: each rebuild's milliseconds from
//!   the data change to the frame after it paints.
//! - With `--close`, the window closes after the run and `CLOSED <epoch_ms>`
//!   prints; the app keeps running in the menu bar.

use super::AgentsView;
use crate::kernel::api::agents::{
    AgentRun, AgentRunsResponse, Harness, LIST_PATH, LiveInfo, LiveStatus, Progress, RunState,
};
use crate::kernel::client::StreamBody;
use crate::kernel::{self, Kernel, KernelClient, KernelError, KernelResult, Method, Request};
use chrono::Utc;
use gpui_kit::{App, Context, Global, Window};
use serde::Deserialize;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const UPDATE_EVERY: Duration = Duration::from_millis(250);

struct Bench {
    updates: usize,
    close: bool,
    signalled: bool,
    served: Arc<Mutex<AgentRunsResponse>>,
}

impl Global for Bench {}

/// One run as `fixture.py` writes it. `state` is a board column, so
/// `needs_you` maps to a live idle run with a hand-off.
#[derive(Debug, Deserialize)]
struct FixtureRun {
    id: String,
    harness: String,
    project_key: String,
    state: String,
    title: String,
    #[serde(default)]
    goal: Option<String>,
    cwd: String,
    updated_at: String,
    #[serde(default)]
    tokens: Option<i64>,
}

fn live(i: usize, status: LiveStatus) -> Option<LiveInfo> {
    Some(LiveInfo {
        pid: 10_000 + i as u32,
        tty: Some(format!("/dev/ttys{:03}", i % 1000)),
        status,
    })
}

fn to_run(i: usize, f: FixtureRun) -> AgentRun {
    let (state, live, status, archived) = match f.state.as_str() {
        "needs_you" => (
            RunState::Idle,
            live(i, LiveStatus::Idle),
            Some("handoff"),
            false,
        ),
        "running" => (RunState::Running, live(i, LiveStatus::Busy), None, false),
        "idle" => (RunState::Idle, live(i, LiveStatus::Idle), None, false),
        "done" => (RunState::Done, None, None, true),
        _ => (RunState::Resumable, None, None, false),
    };
    let harness =
        serde_json::from_value(serde_json::Value::String(f.harness)).unwrap_or(Harness::Other);
    AgentRun {
        native_id: f.id.split_once(':').map_or(&*f.id, |(_, n)| n).to_string(),
        id: f.id,
        harness,
        title: f.title,
        name: None,
        project_key: f.project_key,
        cwd: f.cwd,
        cwd_exists: true,
        worktree: None,
        git_branch: Some("main".into()),
        goal: f.goal,
        progress: status.map(|s| Progress {
            status: Some(s.into()),
            ..Default::default()
        }),
        map: None,
        links: None,
        last_prompt: None,
        pr: None,
        cost_usd: None,
        tokens: f.tokens,
        model: None,
        started_at: f.updated_at.clone(),
        updated_at: f.updated_at,
        headless: false,
        archived,
        stale: false,
        live,
        state,
        resume_command: None,
    }
}

fn read_fixture(path: &str) -> Result<AgentRunsResponse, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let runs: Vec<FixtureRun> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok(AgentRunsResponse {
        generated_at: Utc::now().to_rfc3339(),
        runs: runs
            .into_iter()
            .enumerate()
            .map(|(i, r)| to_run(i, r))
            .collect(),
        hidden: Default::default(),
        gather_queue: Vec::new(),
    })
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let eq = format!("{flag}=");
    args.iter().enumerate().find_map(|(i, a)| {
        a.strip_prefix(&eq).or_else(|| {
            (a == flag)
                .then(|| args.get(i + 1).map(String::as_str))
                .flatten()
        })
    })
}

/// Install the fixture kernel when `args` carry `--bench-fixture <file>`;
/// otherwise do nothing. Call it after the kernel client is installed and
/// before the first window opens.
pub fn install(args: &[String], cx: &mut App) {
    let Some(path) = flag_value(args, "--bench-fixture") else {
        return;
    };
    let served = match read_fixture(path) {
        Ok(r) => Arc::new(Mutex::new(r)),
        Err(e) => {
            log::error!("bench fixture {path}: {e}");
            return;
        }
    };
    let updates = flag_value(args, "--updates")
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let close = args.iter().any(|a| a == "--close");
    let inner = kernel::client(cx);
    Kernel::install(
        Arc::new(FixtureKernel {
            inner,
            served: served.clone(),
        }),
        cx,
    );
    cx.set_global(Bench {
        updates,
        close,
        signalled: false,
        served,
    });
}

/// Serves the agents list and runs from the fixture, no inbox requests, and
/// passes every other request to the real kernel.
struct FixtureKernel {
    inner: Arc<dyn KernelClient>,
    served: Arc<Mutex<AgentRunsResponse>>,
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl KernelClient for FixtureKernel {
    fn send(&self, req: Request) -> KernelResult<serde_json::Value> {
        if req.method == Method::Get {
            let served = self.served.lock().unwrap();
            let path = req.path.split('?').next().unwrap_or_default();
            if path == LIST_PATH {
                return serde_json::to_value(&*served)
                    .map_err(|e| KernelError::Decode(e.to_string()));
            }
            if let Some(id) = path.strip_prefix("/api/agents/") {
                let id = percent_decode(id);
                return match served.runs.iter().find(|r| r.id == id) {
                    Some(r) => {
                        serde_json::to_value(r).map_err(|e| KernelError::Decode(e.to_string()))
                    }
                    None => Err(KernelError::Status {
                        status: 404,
                        body: "unknown run".into(),
                    }),
                };
            }
            if path == "/api/inbox/messages" {
                return Ok(serde_json::json!([]));
            }
        }
        self.inner.send(req)
    }

    fn stream(&self, path: &str, last_event_id: Option<&str>) -> KernelResult<StreamBody> {
        self.inner.stream(path, last_event_id)
    }
}

fn epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Called from every render of the agents view.
pub(super) fn on_render(view: &mut AgentsView, window: &mut Window, cx: &mut Context<AgentsView>) {
    let Some(bench) = cx.try_global::<Bench>() else {
        return;
    };
    if bench.signalled || view.data.is_none() {
        return;
    }
    let (updates, close) = (bench.updates, bench.close);
    cx.global_mut::<Bench>().signalled = true;
    window.on_next_frame(|_, _| println!("READY {}", epoch_ms()));
    if updates > 0 || close {
        after_ready(window, cx, updates, close);
    }
}

impl AgentsView {
    /// Retitle every run (`#i <title>`) and rebuild the board from scratch,
    /// as a poll that changes everything does.
    fn bench_update(&mut self, i: usize, cx: &mut Context<Self>) {
        let served = cx.global::<Bench>().served.clone();
        let mut next = served.lock().unwrap().clone();
        for r in &mut next.runs {
            r.title = format!("#{i} {}", r.title);
        }
        *served.lock().unwrap() = next.clone();
        self.data = Some(next);
        self.rebuild(Utc::now());
        cx.notify();
    }
}

fn after_ready(window: &Window, cx: &mut Context<AgentsView>, count: usize, close: bool) {
    let samples: Rc<RefCell<Vec<f64>>> = Rc::new(RefCell::new(Vec::new()));
    cx.spawn_in(window, async move |this, cx| {
        for i in 1..=count {
            cx.background_executor().timer(UPDATE_EVERY).await;
            let t0 = Instant::now();
            let painted = Rc::new(Cell::new(false));
            let (flag, samples) = (painted.clone(), samples.clone());
            let _ = this.update_in(cx, |view, window, cx| {
                view.bench_update(i, cx);
                // Registered before this frame renders, so it runs on the
                // frame after the rebuilt board is presented.
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |_, _| {
                        samples
                            .borrow_mut()
                            .push(t0.elapsed().as_secs_f64() * 1000.0);
                        flag.set(true);
                    });
                });
            });
            while !painted.get() {
                cx.background_executor()
                    .timer(Duration::from_millis(1))
                    .await;
            }
        }
        if count > 0 {
            let list: Vec<String> = samples.borrow().iter().map(|s| format!("{s:.2}")).collect();
            println!("UPDATES [{}]", list.join(","));
        }
        if close {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update_in(cx, |_, window, _| window.remove_window());
            println!("CLOSED {}", epoch_ms());
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_runs_map_board_columns_to_kernel_state() {
        let run = |state: &str| {
            to_run(
                3,
                FixtureRun {
                    id: "claude:00000003-0000-4000-8000-000000000000".into(),
                    harness: "pi".into(),
                    project_key: "project-4".into(),
                    state: state.into(),
                    title: "Run 0003".into(),
                    goal: None,
                    cwd: "/work/project-4/wt-3".into(),
                    updated_at: "2026-11-04T03:03:00Z".into(),
                    tokens: Some(24757),
                },
            )
        };
        let none = std::collections::HashSet::new();
        use super::super::lanes::{Column, column_for};
        assert_eq!(column_for(&run("needs_you"), &none), Column::NeedsYou);
        assert_eq!(column_for(&run("running"), &none), Column::Running);
        assert_eq!(column_for(&run("idle"), &none), Column::Idle);
        assert_eq!(column_for(&run("resumable"), &none), Column::Resumable);
        assert_eq!(column_for(&run("done"), &none), Column::Done);
        assert_eq!(run("idle").harness, Harness::Pi);
        assert_eq!(
            run("idle").native_id,
            "00000003-0000-4000-8000-000000000000"
        );
    }

    #[test]
    fn flags_take_a_separate_or_inline_value() {
        let args: Vec<String> = ["gctrl", "--bench-fixture", "f.json", "--updates=20"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(flag_value(&args, "--bench-fixture"), Some("f.json"));
        assert_eq!(flag_value(&args, "--updates"), Some("20"));
        assert_eq!(flag_value(&args, "--close"), None);
        assert_eq!(percent_decode("claude%3Aabc"), "claude:abc");
    }
}
