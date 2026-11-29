//! Minimal Dioxus app for the UI-runtime benchmark: one window that renders
//! the agents-board fixture as project lanes x state columns of cards, with
//! the same markup and CSS as `../electron/`.
//!
//! Built twice: `--features desktop` (WebView renderer, WKWebView on macOS)
//! and `--features native` (Blitz renderer, no web view).
//!
//! Prints `READY <epoch_ms>` after the first render is committed. In the
//! desktop build it then waits two `requestAnimationFrame`s in the web view,
//! so `READY` follows the first paint, as in the Electron app. The native
//! build has no paint hook, so its `READY` marks the commit, before paint.
//!
//! `--updates=K` replaces every card title K times, 250 ms apart, and prints
//! `UPDATES <json>`: milliseconds from data change to the same `READY` point.
//! `--close` (desktop build) closes the window afterwards and prints
//! `CLOSED <epoch_ms>`; the process keeps running with no window.
//!
//! Usage: dioxus-bench [--updates=K] [--close] <fixture.json>

use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dioxus::prelude::*;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use serde::Deserialize;

const STATES: [&str; 5] = ["needs_you", "running", "idle", "resumable", "done"];

const CSS: &str = r#"
body { margin: 0; background: #09090b; color: #e4e4e7; font: 12px -apple-system, system-ui, sans-serif; }
.lane { display: grid; grid-template-columns: 140px repeat(5, 1fr); gap: 8px; padding: 8px 12px; border-bottom: 1px solid #27272a; }
.key { font: 600 11px ui-monospace, monospace; color: #a1a1aa; }
.col { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
.card { border: 1px solid #27272a; border-left: 3px solid #52525b; border-radius: 6px; padding: 6px 8px; background: #18181b; }
.card.needs_you { border-left-color: #f43f5e; } .card.running { border-left-color: #fbbf24; } .card.idle { border-left-color: #34d399; }
.title { font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.meta { color: #71717a; font: 10px ui-monospace, monospace; margin-top: 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.badge { display: inline-block; border: 1px solid #3f3f46; border-radius: 3px; padding: 0 3px; margin-right: 4px; }
"#;

#[derive(Deserialize, Clone, PartialEq)]
struct Run {
    id: String,
    harness: String,
    project_key: String,
    state: String,
    title: String,
    cwd: String,
    tokens: u64,
}

struct Opts {
    runs: Vec<Run>,
    updates: usize,
    close: bool,
}

static OPTS: OnceLock<Opts> = OnceLock::new();

#[derive(Clone, PartialEq)]
struct Lane {
    key: String,
    label: String,
    columns: Vec<Vec<Run>>,
}

fn epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn lanes(runs: &[Run], generation: usize) -> Vec<Lane> {
    let mut keys: Vec<&str> = runs.iter().map(|r| r.project_key.as_str()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .map(|key| {
            let mine: Vec<&Run> = runs.iter().filter(|r| r.project_key == key).collect();
            let columns = STATES
                .iter()
                .map(|state| {
                    mine.iter()
                        .filter(|r| r.state == *state)
                        .map(|r| Run {
                            title: if generation == 0 {
                                r.title.clone()
                            } else {
                                format!("#{generation} {}", r.title)
                            },
                            ..(*r).clone()
                        })
                        .collect()
                })
                .collect();
            Lane {
                key: key.to_string(),
                label: format!("{key} ({})", mine.len()),
                columns,
            }
        })
        .collect()
}

/// A timer that works under any executor: a thread sleeps, then completes a
/// oneshot the task awaits.
async fn sleep_ms(ms: u64) {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        let _ = tx.send(());
    });
    let _ = rx.await;
}

#[cfg(feature = "desktop")]
async fn after_paint() {
    let mut e =
        document::eval("requestAnimationFrame(() => requestAnimationFrame(() => dioxus.send(1)));");
    let _ = e.recv::<i32>().await;
}

#[cfg(not(feature = "desktop"))]
async fn after_paint() {}

#[cfg(feature = "desktop")]
fn close_window() {
    dioxus::desktop::window().close();
}

#[cfg(not(feature = "desktop"))]
fn close_window() {
    eprintln!("--close is supported only in the desktop build");
}

#[component]
fn App() -> Element {
    let opts = OPTS.get().expect("options");
    let mut generation = use_signal(|| 0usize);
    let tx = use_hook(|| {
        let (tx, rx) = mpsc::unbounded::<usize>();
        spawn(async move {
            let mut rx = rx;
            // Effects run after the render that read `generation` commits.
            rx.next().await;
            after_paint().await;
            println!("READY {}", epoch_ms());
            let mut samples = Vec::new();
            for i in 1..=opts.updates {
                sleep_ms(250).await;
                let t0 = Instant::now();
                generation.set(i);
                while let Some(g) = rx.next().await {
                    if g == i {
                        break;
                    }
                }
                after_paint().await;
                samples.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            if opts.updates > 0 {
                let list: Vec<String> = samples.iter().map(|s| format!("{s:.2}")).collect();
                println!("UPDATES [{}]", list.join(","));
            }
            if opts.close {
                sleep_ms(500).await;
                close_window();
                println!("CLOSED {}", epoch_ms());
            }
        });
        tx
    });
    use_effect(move || {
        let _ = tx.unbounded_send(generation());
    });

    let board = lanes(&opts.runs, generation());
    rsx! {
        style { "{CSS}" }
        div { id: "root",
            for lane in board {
                div { class: "lane", key: "{lane.key}",
                    div { class: "key", "{lane.label}" }
                    for col in lane.columns {
                        div { class: "col",
                            for r in col {
                                div { class: "card {r.state}", key: "{r.id}",
                                    div { class: "title", "{r.title}" }
                                    div { class: "meta",
                                        span { class: "badge", "{r.harness}" }
                                        "{r.tokens} tok · {r.cwd}"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let updates = args
        .iter()
        .find_map(|a| a.strip_prefix("--updates="))
        .map_or(0, |n| n.parse().expect("--updates=K"));
    let close = args.iter().any(|a| a == "--close");
    let path = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .expect("usage: dioxus-bench [--updates=K] [--close] <fixture.json>");
    let runs: Vec<Run> =
        serde_json::from_slice(&std::fs::read(path).expect("read fixture")).expect("parse fixture");
    let _ = OPTS.set(Opts {
        runs,
        updates,
        close,
    });

    #[cfg(feature = "desktop")]
    let cfg = {
        use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
        Config::new()
            .with_window(
                WindowBuilder::new()
                    .with_title("dioxus-bench")
                    .with_inner_size(LogicalSize::new(1280.0, 800.0)),
            )
            .with_background_color((9, 9, 11, 255))
            .with_exits_when_last_window_closes(!close)
    };
    #[cfg(feature = "native")]
    let cfg = {
        use dioxus::native::{Config, LogicalSize, WindowAttributes};
        Config::new().with_window_attributes(
            WindowAttributes::default()
                .with_title("dioxus-bench")
                .with_inner_size(LogicalSize::new(1280.0, 800.0)),
        )
    };

    dioxus::LaunchBuilder::new().with_cfg(cfg).launch(App);
}
