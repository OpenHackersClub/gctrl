//! Minimal GPUI app for the UI-runtime benchmark: one window that renders the
//! agents-board fixture as project lanes x state columns of cards, matching
//! `../electron/render.js`. Every card is an element; nothing is virtualized,
//! so the element count matches the Electron page's DOM.
//!
//! Prints `READY <epoch_ms>` on the frame after the first frame that shows the
//! cards. With `--updates=K` it then replaces the board K times, 250 ms apart
//! (a full rebuild, as a poll result does), and prints `UPDATES <json>`: each
//! update's milliseconds from data change to the frame after it paints.
//!
//! `--virtual` renders the board through one `uniform_list` of rows (a lane
//! header, or one card per state column), so only visible rows are built.
//! `--close` closes the window after the run (and its updates) and prints
//! `CLOSED <epoch_ms>`; the process keeps running with no window.
//!
//! Usage: gpui-bench [--updates=K] [--virtual] [--close] <fixture.json>

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    App, Application, Bounds, Context, Rgba, SharedString, Window, WindowBounds, WindowOptions,
    div, prelude::*, px, rgb, size, uniform_list,
};
use serde::Deserialize;

const STATES: [&str; 5] = ["needs_you", "running", "idle", "resumable", "done"];

#[derive(Deserialize, Clone)]
struct Run {
    harness: String,
    project_key: String,
    state: String,
    title: String,
    cwd: String,
    tokens: u64,
}

struct Card {
    title: SharedString,
    meta: SharedString,
    accent: Rgba,
}

struct Lane {
    label: SharedString,
    columns: Vec<Vec<Card>>,
}

struct Board {
    runs: Vec<Run>,
    lanes: Vec<Lane>,
    /// Flattened rows for `--virtual`: (lane, None) is the lane header,
    /// (lane, Some(i)) is the i-th card of every state column.
    rows: Vec<(usize, Option<usize>)>,
    signalled: bool,
    updates: usize,
    virtual_list: bool,
    close: bool,
}

fn rows_for(lanes: &[Lane]) -> Vec<(usize, Option<usize>)> {
    let mut rows = Vec::new();
    for (li, lane) in lanes.iter().enumerate() {
        rows.push((li, None));
        let depth = lane.columns.iter().map(Vec::len).max().unwrap_or(0);
        rows.extend((0..depth).map(|i| (li, Some(i))));
    }
    rows
}

impl Board {
    /// Replace every run's title, then rebuild the lanes from scratch.
    fn apply_update(&mut self, i: usize) {
        let next: Vec<Run> = self
            .runs
            .iter()
            .map(|r| Run {
                title: format!("#{i} {}", r.title),
                ..r.clone()
            })
            .collect();
        self.lanes = lanes(next);
        self.rows = rows_for(&self.lanes);
    }

    fn row(&self, ix: usize) -> gpui::AnyElement {
        let (li, slot) = self.rows[ix];
        let lane = &self.lanes[li];
        let base = div().id(ix).h(px(44.)).flex().gap_2().px_3().items_center();
        match slot {
            None => base
                .border_b_1()
                .border_color(rgb(0x27272a))
                .text_color(rgb(0xa1a1aa))
                .child(lane.label.clone())
                .into_any_element(),
            Some(i) => base
                .child(div().w(px(140.)))
                .children(lane.columns.iter().map(|col| {
                    let cell = div().flex_1().min_w_0();
                    match col.get(i) {
                        Some(c) => cell.child(card(c)),
                        None => cell,
                    }
                }))
                .into_any_element(),
        }
    }
}

fn after_ready(window: &Window, cx: &mut Context<Board>, count: usize, close: bool) {
    let samples: Rc<RefCell<Vec<f64>>> = Rc::new(RefCell::new(Vec::new()));
    cx.spawn_in(window, async move |this, cx| {
        for i in 1..=count {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let samples = samples.clone();
            let t0 = Instant::now();
            let painted: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
            let flag = painted.clone();
            let _ = this.update_in(cx, |board, window, cx| {
                board.apply_update(i);
                cx.notify();
                // Registered before this frame renders, so it runs on the
                // frame after the updated board is presented.
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |_, _| {
                        samples
                            .borrow_mut()
                            .push(t0.elapsed().as_secs_f64() * 1000.0);
                        *flag.borrow_mut() = true;
                    });
                });
            });
            while !*painted.borrow() {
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

fn epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn accent(state: &str) -> Rgba {
    match state {
        "needs_you" => rgb(0xf43f5e),
        "running" => rgb(0xfbbf24),
        "idle" => rgb(0x34d399),
        _ => rgb(0x52525b),
    }
}

fn lanes(runs: Vec<Run>) -> Vec<Lane> {
    let mut keys: Vec<String> = runs.iter().map(|r| r.project_key.clone()).collect();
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
                        .map(|r| Card {
                            title: r.title.clone().into(),
                            meta: format!("{}  {} tok · {}", r.harness, r.tokens, r.cwd).into(),
                            accent: accent(&r.state),
                        })
                        .collect()
                })
                .collect();
            Lane {
                label: format!("{key} ({})", mine.len()).into(),
                columns,
            }
        })
        .collect()
}

fn card(c: &Card) -> impl IntoElement {
    div()
        .flex()
        .rounded_md()
        .border_1()
        .border_color(rgb(0x27272a))
        .bg(rgb(0x18181b))
        .overflow_hidden()
        .child(div().w(px(3.)).bg(c.accent))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px_2()
                .py_1p5()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .truncate()
                        .child(c.title.clone()),
                )
                .child(
                    div()
                        .text_color(rgb(0x71717a))
                        .truncate()
                        .child(c.meta.clone()),
                ),
        )
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.signalled {
            self.signalled = true;
            window.on_next_frame(|_, _| println!("READY {}", epoch_ms()));
            if self.updates > 0 || self.close {
                after_ready(window, cx, self.updates, self.close);
            }
        }
        if self.virtual_list {
            return div()
                .size_full()
                .bg(rgb(0x09090b))
                .text_color(rgb(0xe4e4e7))
                .text_xs()
                .child(
                    uniform_list(
                        "rows",
                        self.rows.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, _window, _cx| {
                            range.map(|ix| this.row(ix)).collect::<Vec<_>>()
                        }),
                    )
                    .h_full(),
                )
                .into_any_element();
        }
        div()
            .id("board")
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(0x09090b))
            .text_color(rgb(0xe4e4e7))
            .text_xs()
            .children(self.lanes.iter().map(|lane| {
                div()
                    .flex()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(0x27272a))
                    .child(
                        div()
                            .w(px(140.))
                            .text_color(rgb(0xa1a1aa))
                            .child(lane.label.clone()),
                    )
                    .children(lane.columns.iter().map(|col| {
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .children(col.iter().map(card))
                    }))
            }))
            .into_any_element()
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let updates = args
        .iter()
        .find_map(|a| a.strip_prefix("--updates="))
        .map_or(0, |n| n.parse().expect("--updates=K"));
    let virtual_list = args.iter().any(|a| a == "--virtual");
    let close = args.iter().any(|a| a == "--close");
    let path = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .expect("usage: gpui-bench [--updates=K] [--virtual] [--close] <fixture.json>");
    let bytes = std::fs::read(path).expect("read fixture");
    let runs: Vec<Run> = serde_json::from_slice(&bytes).expect("parse fixture");
    let first = lanes(runs.clone());
    let rows = rows_for(&first);

    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Board {
                    runs,
                    lanes: first,
                    rows,
                    signalled: false,
                    updates,
                    virtual_list,
                    close,
                })
            },
        )
        .expect("open window");
        cx.activate(true);
    });
}
