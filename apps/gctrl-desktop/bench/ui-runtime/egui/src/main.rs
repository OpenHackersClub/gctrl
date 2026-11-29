//! Minimal egui (eframe) app for the UI-runtime benchmark: one window that
//! renders the agents-board fixture as project lanes x state columns of
//! cards, matching `../gpui/` and `../electron/`.
//!
//! Prints `READY <epoch_ms>` at the start of the frame after the first frame
//! that shows the cards.
//!
//! `--updates=K` replaces every card title K times, 250 ms apart, from a
//! background thread (the data change starts the clock, as a poll result
//! arriving would), and prints `UPDATES <json>`: milliseconds from data change
//! to the start of the frame after the one that shows it.
//! `--virtual` renders through `ScrollArea::show_rows`, so only visible rows
//! are laid out.
//! `--close` hides the window afterwards and prints `CLOSED <epoch_ms>`;
//! eframe exits when its root window closes, so hiding is the windowless state
//! it supports.
//!
//! Usage: egui-bench [--updates=K] [--virtual] [--close] <fixture.json>

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Color32, RichText, Stroke};
use serde::Deserialize;

const STATES: [&str; 5] = ["needs_you", "running", "idle", "resumable", "done"];
const ROW_H: f32 = 44.0;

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
    title: String,
    meta: String,
    accent: Color32,
}

struct Lane {
    label: String,
    columns: Vec<Vec<Card>>,
}

/// Written by the update thread, read by the UI.
#[derive(Default)]
struct Shared {
    generation: usize,
    changed_at: Option<Instant>,
    /// Set by the UI once it has recorded the sample for `generation`.
    sampled: usize,
}

struct Bench {
    runs: Vec<Run>,
    lanes: Vec<Lane>,
    rows: Vec<(usize, Option<usize>)>,
    shown_generation: usize,
    frames: u64,
    ready: bool,
    updates: usize,
    virtual_list: bool,
    close: bool,
    shared: Arc<Mutex<Shared>>,
    /// Set on the frame that shows a new generation; sampled on the next.
    pending: Option<Instant>,
    samples: Vec<f64>,
    closed: bool,
    close_at: Option<Instant>,
}

fn epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn accent(state: &str) -> Color32 {
    match state {
        "needs_you" => Color32::from_rgb(0xf4, 0x3f, 0x5e),
        "running" => Color32::from_rgb(0xfb, 0xbf, 0x24),
        "idle" => Color32::from_rgb(0x34, 0xd3, 0x99),
        _ => Color32::from_rgb(0x52, 0x52, 0x5b),
    }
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
                        .map(|r| Card {
                            title: if generation == 0 {
                                r.title.clone()
                            } else {
                                format!("#{generation} {}", r.title)
                            },
                            meta: format!("{}  {} tok · {}", r.harness, r.tokens, r.cwd),
                            accent: accent(&r.state),
                        })
                        .collect()
                })
                .collect();
            Lane {
                label: format!("{key} ({})", mine.len()),
                columns,
            }
        })
        .collect()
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

fn card(ui: &mut egui::Ui, c: &Card, width: f32) {
    egui::Frame::new()
        .fill(Color32::from_rgb(0x18, 0x18, 0x1b))
        .stroke(Stroke::new(1.0, Color32::from_rgb(0x27, 0x27, 0x2a)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(width - 18.0);
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(3.0, 28.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 1.0, c.accent);
                ui.vertical(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&c.title).strong().size(12.0)).truncate(),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(&c.meta)
                                .monospace()
                                .size(10.0)
                                .color(Color32::from_rgb(0x71, 0x71, 0x7a)),
                        )
                        .truncate(),
                    );
                });
            });
        });
}

impl Bench {
    fn column_width(ui: &egui::Ui) -> f32 {
        ((ui.available_width() - 140.0 - 5.0 * 8.0) / 5.0).max(40.0)
    }

    fn board(&self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let w = Self::column_width(ui);
                for lane in &self.lanes {
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui(egui::vec2(140.0, 20.0), |ui| {
                            ui.label(
                                RichText::new(&lane.label)
                                    .monospace()
                                    .color(Color32::from_rgb(0xa1, 0xa1, 0xaa)),
                            );
                        });
                        for col in &lane.columns {
                            ui.vertical(|ui| {
                                ui.set_width(w);
                                for c in col {
                                    card(ui, c, w);
                                }
                            });
                        }
                    });
                    ui.separator();
                }
            });
    }

    fn board_virtual(&self, ui: &mut egui::Ui) {
        let w = Self::column_width(ui);
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            ROW_H,
            self.rows.len(),
            |ui, range| {
                for ix in range {
                    let (li, slot) = self.rows[ix];
                    let lane = &self.lanes[li];
                    ui.allocate_ui(egui::vec2(ui.available_width(), ROW_H), |ui| {
                        ui.horizontal_top(|ui| match slot {
                            None => {
                                ui.label(
                                    RichText::new(&lane.label)
                                        .monospace()
                                        .color(Color32::from_rgb(0xa1, 0xa1, 0xaa)),
                                );
                            }
                            Some(i) => {
                                ui.add_space(140.0);
                                for col in &lane.columns {
                                    ui.vertical(|ui| {
                                        ui.set_width(w);
                                        if let Some(c) = col.get(i) {
                                            card(ui, c, w);
                                        }
                                    });
                                }
                            }
                        });
                    });
                }
            },
        );
    }
}

impl eframe::App for Bench {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        self.frames += 1;
        if self.frames == 2 && !self.ready {
            self.ready = true;
            println!("READY {}", epoch_ms());
            if self.updates > 0 {
                spawn_updates(self.shared.clone(), ctx.clone(), self.updates);
            } else if self.close {
                self.close_at = Some(Instant::now() + Duration::from_millis(500));
            }
        }

        // The frame after the one that showed a new generation: sample it.
        if let Some(t0) = self.pending.take() {
            self.samples.push(t0.elapsed().as_secs_f64() * 1000.0);
            self.shared.lock().expect("shared").sampled = self.shown_generation;
            if self.samples.len() == self.updates {
                let list: Vec<String> = self.samples.iter().map(|s| format!("{s:.2}")).collect();
                println!("UPDATES [{}]", list.join(","));
                if self.close {
                    self.close_at = Some(Instant::now() + Duration::from_millis(500));
                }
            }
        }

        let (generation, changed_at) = {
            let s = self.shared.lock().expect("shared");
            (s.generation, s.changed_at)
        };
        if generation != self.shown_generation {
            self.shown_generation = generation;
            self.lanes = lanes(&self.runs, generation);
            self.rows = rows_for(&self.lanes);
            self.pending = changed_at;
        }

        if let Some(at) = self.close_at {
            if Instant::now() >= at && !self.closed {
                self.closed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                println!("CLOSED {}", epoch_ms());
            } else if !self.closed {
                ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
            }
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x09, 0x09, 0x0b))
                    .inner_margin(12.0),
            )
            .show(root, |ui| {
                if self.virtual_list {
                    self.board_virtual(ui);
                } else {
                    self.board(ui);
                }
            });

        if !self.ready || self.pending.is_some() {
            ctx.request_repaint();
        }
    }
}

fn spawn_updates(shared: Arc<Mutex<Shared>>, ctx: egui::Context, count: usize) {
    std::thread::spawn(move || {
        for i in 1..=count {
            std::thread::sleep(Duration::from_millis(250));
            {
                let mut s = shared.lock().expect("shared");
                s.generation = i;
                s.changed_at = Some(Instant::now());
            }
            ctx.request_repaint();
            while shared.lock().expect("shared").sampled < i {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    });
}

fn main() -> eframe::Result {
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
        .expect("usage: egui-bench [--updates=K] [--virtual] [--close] <fixture.json>");
    let runs: Vec<Run> =
        serde_json::from_slice(&std::fs::read(path).expect("read fixture")).expect("parse fixture");
    let first = lanes(&runs, 0);
    let rows = rows_for(&first);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("egui-bench")
            .with_inner_size([1280.0, 800.0]),
        ..Default::default()
    };
    eframe::run_native(
        "egui-bench",
        options,
        Box::new(move |_cc| {
            Ok(Box::new(Bench {
                runs,
                lanes: first,
                rows,
                shown_generation: 0,
                frames: 0,
                ready: false,
                updates,
                virtual_list,
                close,
                shared: Arc::new(Mutex::new(Shared::default())),
                pending: None,
                samples: Vec::new(),
                closed: false,
                close_at: None,
            }))
        }),
    )
}
