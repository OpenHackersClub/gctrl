//! `/agents/new`: pick a project and a harness, type the first prompt, and
//! the kernel opens a new iTerm2 window on this Space running the agent in
//! the project's checkout. Ports `NewAgentPage.tsx` and `lib/agent-start.ts`;
//! rules: agent-panel.md § Start a run.

use crate::kernel::api::start::{
    self, Harness, StartOptions, StartProject, StartRequest, StartResult,
};
use crate::kernel::{self, KernelError};
use crate::shell::{Nav, toast};
use crate::ui::{self, hue, time};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FontWeight, Global, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where the last project and harness are stored between launches.
pub struct StateDir(pub PathBuf);

impl Global for StateDir {}

const LAST_START_FILE: &str = "new-agent.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastStart {
    pub project: Option<String>,
    pub harness: Option<Harness>,
}

fn state_dir(cx: &App) -> PathBuf {
    cx.try_global::<StateDir>()
        .map(|s| s.0.clone())
        .unwrap_or_else(crate::app::user_data_dir)
}

pub fn load_last_start(cx: &App) -> LastStart {
    std::fs::read_to_string(state_dir(cx).join(LAST_START_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_last_start(last: &LastStart, cx: &App) {
    let dir = state_dir(cx);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string(last) {
        let _ = std::fs::write(dir.join(LAST_START_FILE), text);
    }
}

/// Projects whose key or directory contains every word of `query`,
/// case-insensitively.
pub fn filter_projects<'a>(projects: &'a [StartProject], query: &str) -> Vec<&'a StartProject> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    projects
        .iter()
        .filter(|p| {
            let hay = format!("{} {}", p.key, p.dir).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

/// Toast text for a start result: success, or why it did not start.
pub fn result_message(
    result: &StartResult,
    harness: Harness,
    project: &str,
) -> Result<String, String> {
    if result.action == "launched" {
        Ok(format!(
            "Started {} in {project} — new iTerm2 window",
            harness.label()
        ))
    } else {
        Err(format!(
            "Not started: {}",
            result
                .detail
                .clone()
                .unwrap_or_else(|| result.action.clone())
        ))
    }
}

/// Toast text for a failed start call.
pub fn error_message(e: &KernelError) -> String {
    match e.status() {
        Some(403) => "Automation denied — allow gctrl to control iTerm2 in System Settings".into(),
        Some(404) => "That project has no checkout any more — reload the list".into(),
        Some(413) => "The prompt is over 64 KiB".into(),
        _ => format!("Start failed: {}", e.message()),
    }
}

/// The selection after moving `step` rows through `shown`.
pub fn move_selection(
    shown: &[&StartProject],
    current: Option<&str>,
    step: isize,
) -> Option<String> {
    if shown.is_empty() {
        return None;
    }
    let i = shown.iter().position(|p| Some(p.key.as_str()) == current);
    let next = match i {
        None => 0,
        Some(i) => (i as isize + step).clamp(0, shown.len() as isize - 1) as usize,
    };
    Some(shown[next].key.clone())
}

pub struct NewAgentView {
    _nav: Nav,
    options: Option<StartOptions>,
    error: Option<String>,
    project: Option<String>,
    harness: Option<Harness>,
    starting: bool,
    filter: Entity<InputState>,
    prompt: Entity<TextareaState>,
    load_task: Option<Task<()>>,
    start_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl NewAgentView {
    pub fn new(nav: Nav, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter projects"));
        let prompt =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("What should the agent do?"));
        let subs = vec![
            cx.subscribe(&filter, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&prompt, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            _nav: nav,
            options: None,
            error: None,
            project: None,
            harness: None,
            starting: false,
            filter,
            prompt,
            load_task: None,
            start_task: None,
            _subscriptions: subs,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.load_task = Some(kernel::run(
            cx,
            start::projects,
            |this: &mut Self, result, cx| {
                match result {
                    Ok(opts) => {
                        let last = load_last_start(cx);
                        let has = |k: &Option<String>| {
                            k.as_ref()
                                .is_some_and(|k| opts.projects.iter().any(|p| &p.key == k))
                        };
                        if !has(&this.project) {
                            this.project = if has(&last.project) {
                                last.project.clone()
                            } else {
                                opts.projects.first().map(|p| p.key.clone())
                            };
                        }
                        let usable =
                            |h: &Option<Harness>| h.is_some_and(|h| opts.harnesses.contains(&h));
                        if !usable(&this.harness) {
                            this.harness = if usable(&last.harness) {
                                last.harness
                            } else {
                                opts.harnesses.first().copied()
                            };
                        }
                        this.options = Some(opts);
                    }
                    Err(e) => this.error = Some(e.message()),
                }
                cx.notify();
            },
        ));
    }

    fn shown<'a>(&'a self, cx: &App) -> Vec<&'a StartProject> {
        let query = self.filter.read(cx).value();
        self.options
            .as_ref()
            .map(|o| filter_projects(&o.projects, &query))
            .unwrap_or_default()
    }

    fn selected(&self) -> Option<&StartProject> {
        let key = self.project.as_deref()?;
        self.options
            .as_ref()?
            .projects
            .iter()
            .find(|p| p.key == key)
    }

    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(project), Some(harness)) = (self.project.clone(), self.harness) else {
            return;
        };
        if self.starting || self.selected().is_none() {
            return;
        }
        self.starting = true;
        let req = StartRequest {
            project: project.clone(),
            harness,
            prompt: self.prompt.read(cx).value().to_string(),
        };
        cx.notify();
        self.start_task = Some(kernel::run_in(
            window,
            cx,
            move |k| start::start(k, &req),
            move |this: &mut Self, result, window, cx| {
                this.starting = false;
                match result {
                    Ok(r) => match result_message(&r, harness, &project) {
                        Ok(msg) => {
                            toast::success(window, cx, msg);
                            save_last_start(
                                &LastStart {
                                    project: Some(project.clone()),
                                    harness: Some(harness),
                                },
                                cx,
                            );
                            this.prompt.update(cx, |p, cx| p.set_value("", window, cx));
                        }
                        Err(msg) => toast::error(window, cx, msg),
                    },
                    Err(e) => toast::error(window, cx, error_message(&e)),
                }
                cx.notify();
            },
        ));
    }

    fn on_filter_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let step = match ev.keystroke.key.as_str() {
            "down" => 1,
            "up" => -1,
            "enter" => {
                let shown = self.shown(cx);
                let visible = shown
                    .iter()
                    .any(|p| Some(p.key.as_str()) == self.project.as_deref());
                if !visible && let Some(first) = shown.first() {
                    self.project = Some(first.key.clone());
                }
                self.prompt.update(cx, |p, cx| p.focus(window, cx));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            _ => return,
        };
        let shown = self.shown(cx);
        if let Some(next) = move_selection(&shown, self.project.as_deref(), step) {
            self.project = Some(next);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn project_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let now = chrono::Utc::now();
        let body = if let Some(err) = &self.error {
            div()
                .p_2()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(hue::rose())
                        .child(format!("Cannot reach /api/agents/projects: {err}")),
                )
                .child(
                    div().child(
                        Button::new("retry")
                            .label("Retry")
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    ),
                )
                .into_any_element()
        } else if self.options.is_none() {
            ui::kernel_starting().into_any_element()
        } else {
            let shown = self.shown(cx);
            if shown.is_empty() {
                let total = self.options.as_ref().map_or(0, |o| o.projects.len());
                ui::empty(if total == 0 {
                    "No projects yet. A project appears once an agent has run in its Git checkout."
                } else {
                    "No project matches the filter."
                })
                .into_any_element()
            } else {
                let mut list = div().flex().flex_col();
                for p in shown {
                    let active = Some(p.key.as_str()) == self.project.as_deref();
                    let key = p.key.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("project-{}", p.key)))
                            .test_support()
                            .px_2p5()
                            .py_2()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .border_l_2()
                            .cursor_pointer()
                            .border_color(if active {
                                hue::emerald()
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .when(active, |d| d.bg(hue::emerald().opacity(0.1)))
                            .hover(|d| d.bg(hue::zinc(900)))
                            .on_click(cx.listener(
                                move |this, ev: &gpui_kit::ClickEvent, window, cx| {
                                    this.project = Some(key.clone());
                                    if ev.click_count() >= 2 {
                                        this.prompt.update(cx, |p, cx| p.focus(window, cx));
                                    }
                                    cx.notify();
                                },
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(hue::zinc(100))
                                            .child(p.key.clone()),
                                    )
                                    .when(p.live > 0, |d| {
                                        d.child(
                                            div()
                                                .text_xs()
                                                .text_color(hue::emerald())
                                                .child(format!("● {} live", p.live)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .ml_auto()
                                            .text_xs()
                                            .text_color(hue::zinc(600))
                                            .child(time::relative(&p.updated_at, now)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(hue::zinc(500))
                                    .truncate()
                                    .child(ui::shorten_home(&p.dir)),
                            ),
                    );
                }
                list.into_any_element()
            }
        };
        div()
            .id("project-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_4()
            .child(body)
    }

    fn harness_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = div().flex().gap_2();
        for h in self
            .options
            .as_ref()
            .map(|o| o.harnesses.clone())
            .unwrap_or_default()
        {
            let active = Some(h) == self.harness;
            row = row.child(
                div()
                    .id(SharedString::from(format!("harness-{}", h.label())))
                    .test_support()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_1()
                    .cursor_pointer()
                    .text_sm()
                    .border_color(if active {
                        hue::emerald().opacity(0.5)
                    } else {
                        hue::zinc(800)
                    })
                    .text_color(if active {
                        hue::zinc(100)
                    } else {
                        hue::zinc(400)
                    })
                    .when(active, |d| d.bg(hue::emerald().opacity(0.1)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.harness = Some(h);
                        cx.notify();
                    }))
                    .child(ui::pill(h.mark(), hue::sky()))
                    .child(h.label()),
            );
        }
        row
    }
}

use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;

impl Render for NewAgentView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let where_text = match self.selected() {
            Some(p) => format!(
                "Opens a new iTerm2 window on this Space in {}",
                ui::shorten_home(&p.dir)
            ),
            None => "Pick a project".into(),
        };
        let can_start = self.selected().is_some() && self.harness.is_some() && !self.starting;
        div()
            .flex()
            .size_full()
            .min_w_0()
            .child(
                div()
                    .w(px(416.))
                    .flex_shrink_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_r_1()
                    .border_color(hue::zinc(800))
                    .child(
                        div()
                            .px_4()
                            .pt_4()
                            .pb_2()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(ui::section_label("Project"))
                            .child(
                                div()
                                    .capture_key_down(cx.listener(Self::on_filter_key))
                                    .child(Input::new(&self.filter).id("new-agent-filter")),
                            ),
                    )
                    .child(self.project_list(cx)),
            )
            .child(
                div()
                    .id("new-agent-form")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .p_6()
                    .max_w(px(896.))
                    .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        let m = &ev.keystroke.modifiers;
                        if ev.keystroke.key == "enter" && (m.platform || m.control) {
                            this.start(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(ui::section_label("Agent"))
                            .child(self.harness_buttons(cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .flex_1()
                            .min_h_0()
                            .child(ui::section_label("Prompt"))
                            .child(
                                div()
                                    .flex_1()
                                    .min_h(px(192.))
                                    .child(Textarea::new(&self.prompt).h_full()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                Button::new("new-agent-start")
                                    .primary()
                                    .label(if self.starting {
                                        "Starting…"
                                    } else {
                                        "Start in iTerm2  ⌘↩"
                                    })
                                    .disabled(!can_start)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.start(window, cx)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("new-agent-where")
                                    .text_xs()
                                    .text_color(hue::zinc(500))
                                    .truncate()
                                    .child(where_text),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::Method;
    use crate::kernel::fake::FakeKernel;
    use crate::testing;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use serde_json::json;
    use std::sync::Arc;

    fn options() -> serde_json::Value {
        json!({
            "projects": [
                {"key": "gctrl", "dir": "/Users/me/workspaces/ohc/gctrl", "updated_at": "2026-12-01T10:00:00Z", "runs": 4, "live": 1},
                {"key": "api", "dir": "/Users/me/workspaces/acme/api", "updated_at": "2026-12-01T09:00:00Z", "runs": 2, "live": 0}
            ],
            "harnesses": ["claude-code", "codex"]
        })
    }

    fn project(key: &str, dir: &str) -> StartProject {
        StartProject {
            key: key.into(),
            dir: dir.into(),
            updated_at: String::new(),
            runs: 1,
            live: 0,
        }
    }

    #[test]
    fn filters_by_every_word_in_key_or_dir() {
        let ps = vec![
            project("gctrl", "/w/ohc/gctrl"),
            project("api", "/w/acme/api"),
        ];
        let keys = |q| {
            filter_projects(&ps, q)
                .iter()
                .map(|p| p.key.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(keys("acme"), ["api"]);
        assert_eq!(keys("OHC gc"), ["gctrl"]);
        assert_eq!(keys(""), ["gctrl", "api"]);
        assert!(keys("nope").is_empty());
    }

    #[test]
    fn arrow_keys_move_within_the_shown_list() {
        let ps = [project("a", "/a"), project("b", "/b"), project("c", "/c")];
        let shown: Vec<&StartProject> = ps.iter().collect();
        assert_eq!(move_selection(&shown, Some("a"), 1).as_deref(), Some("b"));
        assert_eq!(move_selection(&shown, Some("c"), 1).as_deref(), Some("c"));
        assert_eq!(move_selection(&shown, Some("a"), -1).as_deref(), Some("a"));
        assert_eq!(
            move_selection(&shown, Some("gone"), 1).as_deref(),
            Some("a")
        );
        assert_eq!(move_selection(&[], Some("a"), 1), None);
    }

    #[test]
    fn messages_match_the_board() {
        let ok = StartResult {
            action: "launched".into(),
            detail: Some("iTerm2".into()),
            command: None,
        };
        assert_eq!(
            result_message(&ok, Harness::Codex, "api"),
            Ok("Started Codex in api — new iTerm2 window".into())
        );
        let no = StartResult {
            action: "would_launch".into(),
            detail: None,
            command: None,
        };
        assert_eq!(
            result_message(&no, Harness::Codex, "api"),
            Err("Not started: would_launch".into())
        );
        let e = |status| KernelError::Status {
            status,
            body: "x".into(),
        };
        assert!(error_message(&e(403)).starts_with("Automation denied"));
        assert!(error_message(&e(404)).contains("no checkout"));
        assert_eq!(error_message(&e(413)), "The prompt is over 64 KiB");
        assert_eq!(error_message(&e(500)), "Start failed: x");
    }

    fn setup(cx: &mut TestAppContext, fake: Arc<FakeKernel>) -> tempfile::TempDir {
        testing::init(cx, fake);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        cx.update(|cx| cx.set_global(StateDir(path)));
        dir
    }

    #[gpui_kit::test]
    fn starts_the_chosen_harness_in_the_chosen_project(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeKernel::new());
        fake.on_get(start::PROJECTS_PATH, options());
        fake.on_post(
            start::START_PATH,
            json!({"action": "launched", "detail": "iTerm2"}),
        );
        let _dir = setup(cx, fake.clone());
        let (window, view) = testing::open_view(cx, |window, cx| {
            NewAgentView::new(Nav::detached(), window, cx)
        });
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(view.read(cx).project.as_deref(), Some("gctrl")));

        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("project-api", cx);
            window.click("harness-Codex", cx);
            view.update(cx, |v, cx| {
                v.prompt
                    .update(cx, |p, cx| p.set_value("fix the flaky test", window, cx));
                v.start(window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();

        let sent = fake.sent_to(Method::Post, start::START_PATH);
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].body,
            Some(json!({"project": "api", "harness": "codex", "prompt": "fix the flaky test"}))
        );
        cx.update(|cx| {
            assert_eq!(view.read(cx).prompt.read(cx).value().as_ref(), "");
            assert_eq!(
                load_last_start(cx),
                LastStart {
                    project: Some("api".into()),
                    harness: Some(Harness::Codex)
                }
            );
        });
    }

    #[gpui_kit::test]
    fn restores_the_last_choice_and_keeps_the_prompt_when_the_start_fails(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeKernel::new());
        fake.on_get(start::PROJECTS_PATH, options());
        fake.fail(Method::Post, start::START_PATH, 403, "Automation denied");
        let _dir = setup(cx, fake.clone());
        cx.update(|cx| {
            save_last_start(
                &LastStart {
                    project: Some("api".into()),
                    harness: Some(Harness::Codex),
                },
                cx,
            )
        });
        let (window, view) = testing::open_view(cx, |window, cx| {
            NewAgentView::new(Nav::detached(), window, cx)
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let v = view.read(cx);
            assert_eq!(v.project.as_deref(), Some("api"));
            assert_eq!(v.harness, Some(Harness::Codex));
        });
        cx.update_window(window.into(), |_, window, cx| {
            view.update(cx, |v, cx| {
                v.prompt
                    .update(cx, |p, cx| p.set_value("ship it", window, cx));
                v.start(window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let v = view.read(cx);
            assert!(!v.starting);
            assert_eq!(v.prompt.read(cx).value().as_ref(), "ship it");
        });
    }

    #[gpui_kit::test]
    fn an_unreachable_kernel_shows_the_error_with_retry(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeKernel::new());
        fake.fail(Method::Get, start::PROJECTS_PATH, 502, "");
        let _dir = setup(cx, fake.clone());
        let (_window, view) = testing::open_view(cx, |window, cx| {
            NewAgentView::new(Nav::detached(), window, cx)
        });
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(view.read(cx).error.as_deref(), Some("HTTP 502")));
        fake.on_get(start::PROJECTS_PATH, options());
        view.update(cx, |v, cx| v.load(cx));
        cx.run_until_parked();
        cx.update(|cx| {
            let v = view.read(cx);
            assert!(v.error.is_none());
            assert_eq!(v.options.as_ref().map(|o| o.projects.len()), Some(2));
        });
    }
}
