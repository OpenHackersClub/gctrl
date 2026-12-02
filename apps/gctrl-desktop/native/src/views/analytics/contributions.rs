//! Contributions tab: PRs and commits in one repository, joined to sessions
//! through `Session-Id:` trailers. The repository choice lasts for the app
//! session.

use super::widgets::{self, MONO, col, col_w, note, text};
use crate::kernel::api::analytics::{
    self as api, ContributionQuery, ContributionRow, ContributionType, SessionKind,
};
use crate::kernel::{self, KernelError};
use crate::platform::external_url;
use crate::ui::{self, hue};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Div, Entity, EventEmitter, Global,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};

/// The repository the tab queries until the operator picks another.
pub const DEFAULT_REPO: &str = "OpenHackersClub/gctrl";

/// The last repository queried, shared by every Contributions tab.
struct ContribRepo(String);

impl Global for ContribRepo {}

/// How far back to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Since {
    Week,
    #[default]
    Month,
    Quarter,
    All,
}

impl Since {
    pub const OPTIONS: [(Since, &'static str); 4] = [
        (Since::Week, "7d"),
        (Since::Month, "30d"),
        (Since::Quarter, "90d"),
        (Since::All, "all"),
    ];

    pub fn param(self) -> Option<&'static str> {
        match self {
            Since::Week => Some("7d"),
            Since::Month => Some("30d"),
            Since::Quarter => Some("90d"),
            Since::All => None,
        }
    }
}

/// The operator clicked a row's session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSession(pub String);

pub struct ContributionsTab {
    pub(crate) kind: SessionKind,
    pub(crate) since: Since,
    pub(crate) input: Entity<InputState>,
    /// The repository of the last request.
    pub(crate) repo: String,
    pub(crate) rows: Option<Vec<ContributionRow>>,
    pub(crate) error: Option<String>,
    pub(crate) loading: bool,
    window: AnyWindowHandle,
    _load: Task<()>,
    _input: Subscription,
}

impl EventEmitter<OpenSession> for ContributionsTab {}

impl ContributionsTab {
    pub fn new(kind: SessionKind, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let repo = cx
            .try_global::<ContribRepo>()
            .map(|r| r.0.clone())
            .unwrap_or_else(|| DEFAULT_REPO.to_string());
        let initial = repo.clone();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("owner/repo")
                .default_value(initial)
        });
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::PressEnter { .. } => this.submit(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        let mut tab = Self {
            kind,
            since: Since::default(),
            input,
            repo,
            rows: None,
            error: None,
            loading: false,
            window: window.window_handle(),
            _load: Task::ready(()),
            _input: sub,
        };
        tab.refresh(cx);
        tab
    }

    pub fn set_kind(&mut self, kind: SessionKind, cx: &mut Context<Self>) {
        if self.kind != kind {
            self.kind = kind;
            self.refresh(cx);
        }
    }

    pub fn set_since(&mut self, since: Since, cx: &mut Context<Self>) {
        if self.since != since {
            self.since = since;
            self.refresh(cx);
        }
    }

    /// Query the repository in the input and remember it.
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        let repo = self.input.read(cx).value().trim().to_string();
        if repo.is_empty() || self.loading {
            return;
        }
        cx.set_global(ContribRepo(repo.clone()));
        self.repo = repo;
        self.refresh(cx);
    }

    pub fn query(&self) -> ContributionQuery {
        ContributionQuery {
            repo: self.repo.clone(),
            kind: self.kind,
            limit: Some(30),
            since: self.since.param().map(str::to_string),
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.query();
        self.loading = true;
        self._load = kernel::run(
            cx,
            move |k| api::contributions(k, &query),
            |this, result, cx| {
                this.loading = false;
                match result {
                    Ok(r) => {
                        this.rows = Some(r.contributions);
                        this.error = None;
                    }
                    Err(e) => this.error = Some(fail(this.window, &e, cx)),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn render_table(&self, rows: &[ContributionRow], cx: &mut Context<Self>) -> Div {
        let cols = [
            col_w("", 72., false),
            col_w("Ref", 88., false),
            col("Title"),
            col_w("Author", 140., false),
            col_w("Session", 140., false),
            col_w("State", 88., false),
        ];
        widgets::table(
            &cols,
            rows.iter()
                .enumerate()
                .map(|(i, r)| {
                    let kind = match r.kind {
                        ContributionType::Pr => "pr",
                        ContributionType::Commit => "commit",
                    };
                    vec![
                        ui::pill(kind, hue::zinc(400)).into_any_element(),
                        reference(i, r, cx),
                        text(r.title.clone().unwrap_or_default(), hue::zinc(200)),
                        text(r.author.clone(), hue::zinc(400)),
                        session_cell(i, r, cx),
                        state_badge(r.state.as_deref()).into_any_element(),
                    ]
                })
                .collect(),
        )
    }
}

fn fail(window: AnyWindowHandle, e: &KernelError, cx: &mut App) -> String {
    widgets::toast_error(window, e, cx);
    e.message()
}

/// `#42` or a short SHA, opening the row's URL in the browser.
fn reference(i: usize, row: &ContributionRow, _cx: &mut Context<ContributionsTab>) -> AnyElement {
    let url = row.url.clone();
    div()
        .id(("contrib-ref", i))
        .role(Role::Link)
        .aria_label(SharedString::from(format!("Open {}", row.reference())))
        .font_family(MONO)
        .text_xs()
        .text_color(hue::emerald())
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(row.reference())
        .on_click(move |_, _, cx: &mut App| {
            if let Some(url) = &url {
                external_url::open(url, cx);
            }
        })
        .into_any_element()
}

/// The joined session's agent, or `unattributed`.
fn session_cell(i: usize, row: &ContributionRow, cx: &mut Context<ContributionsTab>) -> AnyElement {
    let Some(id) = row.session_id.clone() else {
        return div()
            .italic()
            .text_xs()
            .text_color(hue::zinc(500))
            .child("unattributed")
            .into_any_element();
    };
    let label: SharedString = row
        .session_agent
        .clone()
        .unwrap_or_else(|| id.chars().take(8).collect())
        .into();
    let tip = format!(
        "agent {}, kind {}",
        row.session_agent.as_deref().unwrap_or("?"),
        row.created_by.map(|c| c.as_str()).unwrap_or("?")
    );
    div()
        .id(("contrib-session", i))
        .role(Role::Link)
        .aria_label(SharedString::from(format!("Open session {id}")))
        .font_family(MONO)
        .text_xs()
        .text_color(hue::emerald())
        .cursor_pointer()
        .hover(|s| s.underline())
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .child(label)
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSession(id.clone()))))
        .into_any_element()
}

fn state_badge(state: Option<&str>) -> Div {
    match state.map(str::to_ascii_uppercase).as_deref() {
        Some("MERGED") => ui::pill("merged", hue::emerald()),
        Some("CLOSED") => ui::pill("closed", hue::zinc(400)),
        Some("OPEN") => ui::pill("● open", hue::emerald()),
        Some(_) => ui::pill(
            SharedString::from(state.unwrap_or_default().to_string()),
            hue::zinc(400),
        ),
        None => ui::pill("—", hue::zinc(400)),
    }
}

/// The empty-table text; with a kind filter, unattributed rows are dropped.
pub fn empty_text(repo: &str, kind: SessionKind) -> String {
    match kind {
        SessionKind::All => format!("No PRs found in {repo}."),
        k => format!(
            "No PRs in {repo} match kind={}. Unattributed PRs are dropped when a kind filter is active — switch back to \"all\" to see them.",
            k.label()
        ),
    }
}

impl Render for ContributionsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        let empty_input = self.input.read(cx).value().trim().is_empty();
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().text_sm().text_color(hue::zinc(100)).child("Contributions"))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_family(MONO)
                            .text_color(hue::zinc(500))
                            .child("PRs joined to sessions via Session-Id: commit trailers — see analytics spec §M5"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(widgets::segmented(
                        "contrib-since",
                        &Since::OPTIONS,
                        self.since,
                        move |s, _, cx| {
                            entity.update(cx, |this, cx| this.set_since(s, cx)).ok();
                        },
                    ))
                    .child(div().w(px(224.)).child(Input::new(&self.input).small()))
                    .child(
                        Button::new("contrib-refresh")
                            .label(if self.loading { "Loading…" } else { "Refresh" })
                            .small()
                            .disabled(empty_input || self.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            );

        let card = panel_shell().child(head);
        let card = match (&self.rows, &self.error) {
            (None, Some(e)) => card.child(
                ui::error_state(
                    format!("Failed to load: {e}"),
                    cx.listener(|this, _, _, cx| this.refresh(cx)),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(hue::zinc(500))
                        .child("The kernel shells out to `gh pr list` for this route — make sure `gh auth status` is OK on the kernel host."),
                ),
            ),
            (None, None) => card.child(ui::kernel_starting()),
            (Some(rows), _) if rows.is_empty() => {
                card.child(widgets::empty_row(empty_text(&self.repo, self.kind)))
            }
            (Some(rows), _) => card.child(self.render_table(rows, cx)),
        };

        div()
            .id("analytics-contributions")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(card)
                    .child(note(
                        "PRs (gh pr list) and commits (gh api repos/…/commits) merged by date. Closed-issues join lands in a follow-up; missing trailers are kept as unattributed rows per spec §4 (loss-tolerant inference).",
                    )),
            )
    }
}

/// The bordered card without a title row; the tab draws its own header.
fn panel_shell() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded_md()
        .border_1()
        .border_color(hue::zinc(800))
        .bg(hue::zinc(900).opacity(0.4))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_explains_the_kind_filter() {
        assert_eq!(empty_text("a/b", SessionKind::All), "No PRs found in a/b.");
        assert!(empty_text("a/b", SessionKind::Internal).contains("kind=internal"));
    }

    #[test]
    fn since_defaults_to_thirty_days() {
        assert_eq!(Since::default().param(), Some("30d"));
        assert_eq!(Since::All.param(), None);
    }
}
