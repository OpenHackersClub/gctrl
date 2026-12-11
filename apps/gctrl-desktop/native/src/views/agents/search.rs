//! Session search, the board's counterpart of a browser's tab search.
//! **Search**, ⌘K, ⌘F, or typing on the board opens it. Every typed word
//! must occur in some text of a run: name, title, goal, summary, current
//! step, last prompt, project, worktree, branch, cwd, PR and refs, model,
//! harness or id. Runs rank by where the words occur, then by column
//! urgency, then by latest activity. The search covers every run the kernel
//! indexes, stale and headless included, whatever the board's toggles and
//! Projects filter show. ↑ and ↓ move, ↩ goes to the run's terminal
//! ([`AgentsView::open_run`]), ⇧↩ shows its session map
//! ([`AgentsView::show_run`]).

use super::AgentsView;
use super::board::{column_accent, harness_mark};
use super::lanes::{Column, card_goal, card_headline, column_for, millis};
use crate::kernel;
use crate::kernel::api::agents::{self, AgentRun};
use crate::ui::{hue, shorten_home, time};
use chrono::Utc;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, ClickEvent, Context, Entity, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task,
    WeakEntity, Window, div, px,
};
use std::collections::HashSet;
use std::ops::Range;

/// At most this many results show.
pub const MAX_RESULTS: usize = 50;
/// Characters of context kept before the first match in a snippet.
const SNIPPET_BEFORE: usize = 32;
/// Characters a snippet keeps in all.
const SNIPPET_LEN: usize = 120;

/// A text of a run that the search reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Title,
    Goal,
    Worktree,
    Branch,
    Project,
    Summary,
    Step,
    Prompt,
    Links,
    Cwd,
    Model,
    Harness,
    Id,
}

impl Field {
    /// How much a match in this text says about the run.
    fn weight(self) -> u32 {
        match self {
            Field::Name | Field::Title => 8,
            Field::Goal => 6,
            Field::Worktree | Field::Branch | Field::Project => 5,
            Field::Summary | Field::Step | Field::Prompt => 3,
            Field::Links | Field::Cwd => 2,
            Field::Model | Field::Harness | Field::Id => 1,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Field::Name => "name",
            Field::Title => "title",
            Field::Goal => "goal",
            Field::Worktree => "worktree",
            Field::Branch => "branch",
            Field::Project => "project",
            Field::Summary => "summary",
            Field::Step => "step",
            Field::Prompt => "last prompt",
            Field::Links => "PR / refs",
            Field::Cwd => "cwd",
            Field::Model => "model",
            Field::Harness => "harness",
            Field::Id => "id",
        }
    }
}

/// One run's searchable texts, whitespace collapsed, with their lowercase
/// forms.
#[derive(Debug, Clone)]
pub struct Doc {
    fields: Vec<(Field, String, String)>,
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Doc {
    pub fn new(run: &AgentRun) -> Self {
        let mut fields: Vec<(Field, String)> = Vec::new();
        let mut push = |f: Field, text: Option<&str>| {
            if let Some(t) = text.map(collapse).filter(|t| !t.is_empty()) {
                fields.push((f, t));
            }
        };
        push(Field::Name, run.name.as_deref());
        push(Field::Title, Some(&run.title));
        push(Field::Goal, run.goal.as_deref());
        push(Field::Worktree, run.worktree.as_deref());
        push(Field::Branch, run.git_branch.as_deref());
        push(Field::Project, Some(&run.project_key));
        if let Some(p) = &run.progress {
            push(Field::Summary, p.summary.as_deref());
            push(Field::Step, p.current_step.as_deref());
        }
        push(Field::Prompt, run.last_prompt.as_deref());
        push(Field::Links, Some(&links_text(run)));
        push(Field::Cwd, Some(&run.cwd));
        push(Field::Model, run.model.as_deref());
        let (_, _, harness) = harness_mark(run.harness);
        push(
            Field::Harness,
            Some(&format!("{harness} {}", run.harness.as_str())),
        );
        push(Field::Id, Some(&run.id));
        Self {
            fields: fields
                .into_iter()
                .map(|(f, t)| {
                    let lower = t.to_lowercase();
                    (f, t, lower)
                })
                .collect(),
        }
    }

    /// The best score of `word` over the fields, and the field that gives it.
    fn score(&self, word: &str) -> Option<(u32, Field)> {
        self.fields
            .iter()
            .filter_map(|(f, _, lower)| {
                let bonus = lower
                    .match_indices(word)
                    .map(|(i, _)| match lower[..i].chars().next_back() {
                        None => 3,
                        Some(c) if !c.is_alphanumeric() => 2,
                        Some(_) => 1,
                    })
                    .max()?;
                Some((f.weight() * bonus, *f))
            })
            .max_by_key(|(score, _)| *score)
    }

    fn text(&self, field: Field) -> Option<&str> {
        self.fields
            .iter()
            .find(|(f, _, _)| *f == field)
            .map(|(_, t, _)| t.as_str())
    }
}

/// The run's PR, GitHub refs and reports as one line.
fn links_text(run: &AgentRun) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(pr) = &run.pr {
        let repo = pr.repository.as_deref().unwrap_or_default();
        parts.push(format!("{repo}#{} {}", pr.number, pr.url));
    }
    if let Some(links) = &run.links {
        for r in &links.refs {
            parts.push(format!(
                "{}#{} {} {}",
                r.repo,
                r.number,
                r.title.as_deref().unwrap_or_default(),
                r.url
            ));
        }
        for r in &links.reports {
            parts.push(r.slug.clone());
        }
    }
    parts.join(" · ")
}

/// The lowercase words of a query.
pub fn query_words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// One result: the run's index in the searched list, its score and column,
/// and the text that explains the match when the row does not show it.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub ix: usize,
    pub score: u32,
    pub column: Column,
    pub context: Option<(Field, String)>,
}

/// The texts a result row shows: headline, goal or title, project,
/// worktree and branch.
fn shown_texts(run: &AgentRun) -> Vec<String> {
    let mut shown = vec![card_headline(run), run.project_key.clone()];
    shown.extend(card_goal(run));
    shown.extend(run.worktree.clone());
    shown.extend(run.git_branch.clone());
    shown.into_iter().map(|t| collapse(&t)).collect()
}

/// Runs that hold every word of `query`, best first, at most `limit`; and
/// how many runs match in all. An empty query matches every run, most
/// urgent column first, then latest activity.
pub fn search(
    runs: &[AgentRun],
    docs: &[Doc],
    needs_you: &HashSet<String>,
    query: &str,
    limit: usize,
) -> (Vec<Hit>, usize) {
    let words = query_words(query);
    let mut hits: Vec<(Hit, Vec<Field>, i64)> = runs
        .iter()
        .zip(docs)
        .enumerate()
        .filter_map(|(ix, (run, doc))| {
            let mut score = 0;
            let mut fields = Vec::with_capacity(words.len());
            for w in &words {
                let (s, f) = doc.score(w)?;
                score += s;
                fields.push(f);
            }
            let hit = Hit {
                ix,
                score,
                column: column_for(run, needs_you),
                context: None,
            };
            Some((hit, fields, millis(&run.updated_at)))
        })
        .collect();
    let total = hits.len();
    hits.sort_by(|(a, _, at), (b, _, bt)| {
        b.score
            .cmp(&a.score)
            .then(a.column.index().cmp(&b.column.index()))
            .then(bt.cmp(at))
    });
    hits.truncate(limit);
    let hits = hits
        .into_iter()
        .map(|(mut hit, fields, _)| {
            hit.context = context(&runs[hit.ix], &docs[hit.ix], &fields, &words);
            hit
        })
        .collect();
    (hits, total)
}

/// The highest-weighted matched text that the row does not already show,
/// cut to a snippet around its first match.
fn context(
    run: &AgentRun,
    doc: &Doc,
    fields: &[Field],
    words: &[String],
) -> Option<(Field, String)> {
    let shown = shown_texts(run);
    let mut candidates: Vec<Field> = fields
        .iter()
        .copied()
        .filter(|f| *f != Field::Harness)
        .filter(|f| doc.text(*f).is_some_and(|t| !shown.iter().any(|s| s == t)))
        .collect();
    candidates.sort_by_key(|f| std::cmp::Reverse(f.weight()));
    let field = *candidates.first()?;
    let text = doc.text(field)?;
    Some((field, snippet(text, words)))
}

/// About [`SNIPPET_LEN`] characters of `text` around the first match of
/// any word, with `…` where it was cut.
pub fn snippet(text: &str, words: &[String]) -> String {
    let first = highlight_ranges(text, words)
        .first()
        .map_or(0, |r| text[..r.start].chars().count());
    let chars: Vec<char> = text.chars().collect();
    let start = first.saturating_sub(SNIPPET_BEFORE);
    let end = (start + SNIPPET_LEN).min(chars.len());
    let start = end.saturating_sub(SNIPPET_LEN).min(start);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

/// Byte ranges of `text` that match a word, case-insensitively, sorted and
/// merged. A text whose lowercase form changes its byte length gets none.
pub fn highlight_ranges(text: &str, words: &[String]) -> Vec<Range<usize>> {
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        return Vec::new();
    }
    let mut ranges: Vec<Range<usize>> = words
        .iter()
        .filter(|w| !w.is_empty())
        .flat_map(|w| {
            lower
                .match_indices(w.as_str())
                .map(|(i, m)| i..i + m.len())
                .collect::<Vec<_>>()
        })
        .filter(|r| text.is_char_boundary(r.start) && text.is_char_boundary(r.end))
        .collect();
    ranges.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

/// `text` with every match of `words` in bold amber.
fn marked(text: impl Into<SharedString>, words: &[String]) -> StyledText {
    let text: SharedString = text.into();
    let style = HighlightStyle {
        color: Some(hue::amber()),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let ranges = highlight_ranges(&text, words);
    StyledText::new(text).with_highlights(ranges.into_iter().map(move |r| (r, style)))
}

/// A printable character typed with no command modifier: the keystrokes
/// that open the search from the board.
pub fn typed_char(e: &KeyDownEvent) -> Option<String> {
    let k = &e.keystroke;
    let m = &k.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let s = k.key_char.as_deref()?;
    let mut chars = s.chars();
    let c = chars.next()?;
    (chars.next().is_none() && !c.is_control() && !c.is_whitespace()).then(|| s.to_string())
}

/// The search palette, shown in a dialog over the board.
pub struct SessionSearch {
    board: WeakEntity<AgentsView>,
    query: Entity<InputState>,
    runs: Vec<AgentRun>,
    docs: Vec<Doc>,
    needs_you: HashSet<String>,
    pub hits: Vec<Hit>,
    pub matched: usize,
    pub selected: usize,
    /// Whether `runs` holds every run, stale and headless included.
    pub complete: bool,
    load_error: Option<String>,
    scroll: ScrollHandle,
    _load: Option<Task<()>>,
    _query_changed: Subscription,
}

impl SessionSearch {
    /// A palette over `runs`, the board's current list. Unless `complete`,
    /// it also asks the kernel for the stale and headless runs.
    pub fn new(
        board: WeakEntity<AgentsView>,
        runs: Vec<AgentRun>,
        needs_you: HashSet<String>,
        complete: bool,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Search agent sessions");
            if !initial.is_empty() {
                s.set_value(initial.to_string(), window, cx);
            }
            s
        });
        // ↩ and ⇧↩ arrive as the field's PressEnter; the hosting dialog's
        // own Enter binding is a no-op (see [`AgentsView::open_search`]).
        let sub = cx.subscribe_in(
            &query,
            window,
            |this: &mut Self, _, e: &InputEvent, window, cx| match e {
                InputEvent::Change => {
                    this.refresh(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { shift, .. } => {
                    this.confirm(this.selected, *shift, window, cx)
                }
                _ => {}
            },
        );
        let load = (!complete).then(|| {
            kernel::run(
                cx,
                |k| agents::list(k, true, true),
                |this: &mut Self, result, cx| {
                    match result {
                        Ok(all) => {
                            this.set_runs(all.runs, cx);
                            this.complete = true;
                        }
                        Err(e) => this.load_error = Some(e.message()),
                    }
                    cx.notify();
                },
            )
        });
        let docs = runs.iter().map(Doc::new).collect();
        let mut this = Self {
            board,
            query,
            runs,
            docs,
            needs_you,
            hits: Vec::new(),
            matched: 0,
            selected: 0,
            complete,
            load_error: None,
            scroll: ScrollHandle::new(),
            _load: load,
            _query_changed: sub,
        };
        this.refresh(cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |q, cx| q.focus(window, cx));
    }

    pub fn query(&self, cx: &gpui_kit::App) -> String {
        self.query.read(cx).value().to_string()
    }

    /// Replace the searched runs, keeping the selected run selected.
    fn set_runs(&mut self, runs: Vec<AgentRun>, cx: &mut Context<Self>) {
        let selected = self.selected_run().map(|r| r.id.clone());
        self.docs = runs.iter().map(Doc::new).collect();
        self.runs = runs;
        self.refresh(cx);
        if let Some(id) = selected
            && let Some(i) = self.hits.iter().position(|h| self.runs[h.ix].id == id)
        {
            self.selected = i;
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let (hits, matched) = search(&self.runs, &self.docs, &self.needs_you, &query, MAX_RESULTS);
        self.hits = hits;
        self.matched = matched;
        self.selected = 0;
        self.scroll.scroll_to_item(0);
    }

    /// The shown results' runs, in order.
    pub fn hit_runs(&self) -> impl Iterator<Item = &AgentRun> {
        self.hits.iter().map(|h| &self.runs[h.ix])
    }

    pub fn selected_run(&self) -> Option<&AgentRun> {
        self.hits.get(self.selected).map(|h| &self.runs[h.ix])
    }

    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        let last = self.hits.len() as isize - 1;
        self.selected = (self.selected as isize + step).clamp(0, last) as usize;
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    /// Close the palette, then go to the run's terminal or show its map.
    pub fn confirm(
        &mut self,
        i: usize,
        show_map: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.hits.get(i).map(|h| self.runs[h.ix].clone()) else {
            return;
        };
        window.close_dialog(cx);
        self.board
            .update(cx, |board, cx| {
                if show_map {
                    board.show_run(run, window, cx);
                } else {
                    board.open_run(&run.id, window, cx);
                }
            })
            .ok();
    }

    /// ↑ and ↓: the single-line field binds no action to them.
    fn on_key(&mut self, e: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "down" => self.move_selection(1, cx),
            "up" => self.move_selection(-1, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_hit(
        &self,
        i: usize,
        hit: &Hit,
        words: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let run = &self.runs[hit.ix];
        let now = Utc::now();
        let (mark, mark_color, harness) = harness_mark(run.harness);
        let where_: SharedString = format!("{harness} · {}", shorten_home(&run.cwd)).into();
        let active = i == self.selected;
        let accent = column_accent(hit.column);
        let place = [Some(run.project_key.as_str()), run.git_branch.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let tags = [
            run.stale.then_some("stale"),
            run.headless.then_some("headless"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        v_flex()
            .id(SharedString::from(format!("search-hit-{}", run.id)))
            .test_support()
            .gap(px(2.))
            .px_3()
            .py_1p5()
            .border_l_2()
            .cursor_pointer()
            .border_color(if active {
                hue::emerald()
            } else {
                gpui_kit::transparent_black()
            })
            .when(active, |d| d.bg(hue::zinc(800).opacity(0.6)))
            .hover(|d| d.bg(hue::zinc(900)))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.confirm(i, e.modifiers().shift, window, cx)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .text_size(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(mark_color)
                            .child(mark),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hue::zinc(100))
                            .child(marked(card_headline(run), words)),
                    )
                    .when_some(run.worktree.clone(), |d, wt| {
                        d.child(
                            div()
                                .flex_none()
                                .text_color(hue::zinc(500))
                                .child(marked(format!("[{wt}]"), words)),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(hue::zinc(500))
                            .child(marked(place, words)),
                    )
                    .when(!tags.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(10.))
                                .text_color(hue::zinc(600))
                                .child(tags),
                        )
                    })
                    .child(div().flex_none().size(px(6.)).rounded_full().bg(accent))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.))
                            .text_color(hue::zinc(400))
                            .child(hit.column.label()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.))
                            .text_color(hue::zinc(600))
                            .child(time::relative(&run.updated_at, now)),
                    ),
            )
            .when_some(card_goal(run), |d, goal| {
                d.child(
                    div()
                        .pl(px(22.))
                        .truncate()
                        .text_size(px(11.))
                        .text_color(hue::zinc(300))
                        .child(marked(collapse(&goal), words)),
                )
            })
            .when_some(hit.context.clone(), |d, (field, text)| {
                d.child(
                    h_flex()
                        .pl(px(22.))
                        .gap_2()
                        .min_w_0()
                        .text_size(px(10.))
                        .child(
                            div()
                                .flex_none()
                                .text_color(hue::zinc(600))
                                .child(field.label()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(hue::zinc(400))
                                .child(marked(text, words)),
                        ),
                )
            })
            .tooltip(move |window, cx| Tooltip::new(where_.clone()).build(window, cx))
    }
}

impl Render for SessionSearch {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.query(cx);
        let words = query_words(&query);
        let mut list = v_flex()
            .id("agents-search-results")
            .track_scroll(&self.scroll)
            .max_h(px(440.))
            .overflow_y_scroll();
        let hits = self.hits.clone();
        for (i, hit) in hits.iter().enumerate() {
            list = list.child(self.render_hit(i, hit, &words, cx));
        }
        if hits.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_4()
                    .text_size(px(12.))
                    .text_color(hue::zinc(500))
                    .child(if self.runs.is_empty() {
                        "No runs yet."
                    } else {
                        "No session matches."
                    }),
            );
        }
        let count = if query.trim().is_empty() {
            format!("{} runs", self.runs.len())
        } else if self.matched > self.hits.len() {
            format!(
                "{} of {} matches · {} runs",
                self.hits.len(),
                self.matched,
                self.runs.len()
            )
        } else {
            format!("{} of {} runs match", self.matched, self.runs.len())
        };
        let scope = match (&self.load_error, self.complete) {
            (Some(e), _) => Some(format!("board runs only — {e}")),
            (None, false) => Some("loading stale and headless runs…".to_string()),
            (None, true) => None,
        };
        v_flex()
            .id("agents-search")
            .w_full()
            .gap_2()
            .child(
                div()
                    .capture_key_down(cx.listener(Self::on_key))
                    .child(Input::new(&self.query).id("agents-search-input")),
            )
            .child(list)
            .child(
                h_flex()
                    .gap_3()
                    .pt_2()
                    .border_t_1()
                    .border_color(hue::zinc(800))
                    .text_size(px(10.))
                    .text_color(hue::zinc(600))
                    .child(count)
                    .when_some(scope, |d, s| d.child(s))
                    .child(
                        div()
                            .ml_auto()
                            .child("↑↓ move · ↩ go to session · ⇧↩ show map · esc close"),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::api::agents::{
        Harness, LiveInfo, LiveStatus, MapRef, PrLink, Progress, RunLinks, RunState,
    };

    fn run(id: &str, f: impl FnOnce(&mut AgentRun)) -> AgentRun {
        let mut r = AgentRun {
            id: id.into(),
            harness: Harness::ClaudeCode,
            native_id: id.into(),
            title: format!("title {id}"),
            name: None,
            project_key: "api".into(),
            cwd: "/w/api".into(),
            cwd_exists: true,
            worktree: None,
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
            started_at: "2026-12-01T00:00:00Z".into(),
            updated_at: "2026-12-01T00:00:00Z".into(),
            headless: false,
            archived: false,
            stale: false,
            live: None,
            state: RunState::Resumable,
            resume_command: None,
        };
        f(&mut r);
        r
    }

    fn ids(runs: &[AgentRun], query: &str) -> Vec<String> {
        let docs: Vec<Doc> = runs.iter().map(Doc::new).collect();
        search(runs, &docs, &HashSet::new(), query, MAX_RESULTS)
            .0
            .into_iter()
            .map(|h| runs[h.ix].id.clone())
            .collect()
    }

    fn live(r: &mut AgentRun) {
        r.state = RunState::Idle;
        r.live = Some(LiveInfo {
            pid: 1,
            tty: None,
            status: LiveStatus::Idle,
        });
    }

    #[test]
    fn finds_an_antigravity_run_by_its_harness() {
        let runs = [
            run("claude:a", |_| {}),
            run("antigravity:b", |r| r.harness = Harness::Antigravity),
        ];
        assert_eq!(ids(&runs, "antigravity"), vec!["antigravity:b"]);
    }

    #[test]
    fn every_word_must_occur_in_some_field() {
        let runs = [
            run("a", |r| {
                r.goal = Some("Fix billing rounding".into());
                r.git_branch = Some("fix/rounding".into());
            }),
            run("b", |r| r.last_prompt = Some("why is billing slow".into())),
        ];
        assert_eq!(ids(&runs, "billing"), ["a", "b"]);
        assert_eq!(ids(&runs, "BILLING rounding"), ["a"]);
        assert_eq!(ids(&runs, "billing slow"), ["b"]);
        assert!(ids(&runs, "billing nope").is_empty());
    }

    #[test]
    fn reads_prompts_summaries_steps_paths_links_and_ids() {
        let runs = [
            run("claude:1", |r| {
                r.progress = Some(Progress {
                    summary: Some("waiting on CI".into()),
                    current_step: Some("bump the parser".into()),
                    ..Default::default()
                })
            }),
            run("claude:2", |r| {
                r.cwd = "/w/acme/payments".into();
                r.model = Some("gpt-5.5".into());
            }),
            run("claude:3", |r| {
                r.pr = Some(PrLink {
                    number: 271,
                    url: "https://github.com/o/r/pull/271".into(),
                    repository: Some("o/r".into()),
                });
                r.links = Some(RunLinks {
                    refs: vec![MapRef {
                        kind: "issue".into(),
                        repo: "o/r".into(),
                        number: 9,
                        url: "https://github.com/o/r/issues/9".into(),
                        roles: vec![],
                        title: Some("Flaky gather test".into()),
                        state: None,
                    }],
                    reports: vec![],
                    at: "2026-12-01T00:00:00Z".into(),
                });
            }),
        ];
        assert_eq!(ids(&runs, "waiting ci"), ["claude:1"]);
        assert_eq!(ids(&runs, "parser"), ["claude:1"]);
        assert_eq!(ids(&runs, "payments"), ["claude:2"]);
        assert_eq!(ids(&runs, "gpt"), ["claude:2"]);
        assert_eq!(ids(&runs, "#271"), ["claude:3"]);
        assert_eq!(ids(&runs, "flaky"), ["claude:3"]);
        assert_eq!(ids(&runs, "claude:2"), ["claude:2"]);
        assert_eq!(ids(&runs, "claude code").len(), 3);
    }

    #[test]
    fn ranks_by_field_then_column_then_recency() {
        let runs = [
            run("prompt", |r| {
                r.last_prompt = Some("deploy the worker".into())
            }),
            run("name", |r| r.name = Some("s-deploy".into())),
            run("old", |r| {
                r.goal = Some("deploy".into());
                r.updated_at = "2026-11-01T00:00:00Z".into();
            }),
            run("new", |r| r.goal = Some("deploy".into())),
            run("live", |r| {
                r.goal = Some("deploy".into());
                r.updated_at = "2026-10-01T00:00:00Z".into();
                live(r);
            }),
        ];
        // A goal that starts with the word outranks a name where it follows
        // a dash, which outranks a prompt; a live run leads its tie.
        assert_eq!(
            ids(&runs, "deploy"),
            ["live", "new", "old", "name", "prompt"]
        );
        // Empty: most urgent column, then newest.
        assert_eq!(ids(&runs, ""), ["live", "prompt", "name", "new", "old"]);
    }

    #[test]
    fn a_word_start_beats_a_word_middle() {
        let runs = [
            run("mid", |r| r.title = "redeploy".into()),
            run("start", |r| r.title = "deploy now".into()),
        ];
        assert_eq!(ids(&runs, "deploy"), ["start", "mid"]);
    }

    #[test]
    fn limits_results_but_counts_every_match() {
        let runs: Vec<AgentRun> = (0..60).map(|i| run(&format!("r{i}"), |_| {})).collect();
        let docs: Vec<Doc> = runs.iter().map(Doc::new).collect();
        let (hits, total) = search(&runs, &docs, &HashSet::new(), "title", MAX_RESULTS);
        assert_eq!((hits.len(), total), (MAX_RESULTS, 60));
    }

    #[test]
    fn context_explains_a_match_the_row_does_not_show() {
        let runs = [run("a", |r| {
            r.name = Some("s-billing".into());
            r.last_prompt = Some("look at the flaky rounding test in billing".into());
        })];
        let docs: Vec<Doc> = runs.iter().map(Doc::new).collect();
        let hit = |q: &str| search(&runs, &docs, &HashSet::new(), q, 5).0.remove(0);
        // The headline shows `billing`: no context line.
        assert_eq!(hit("billing").context, None);
        assert_eq!(
            hit("billing flaky").context,
            Some((
                Field::Prompt,
                "look at the flaky rounding test in billing".into()
            ))
        );
    }

    #[test]
    fn snippets_cut_around_the_first_match() {
        let text = format!("{} needle {}", "a".repeat(100), "b".repeat(100));
        let s = snippet(&text, &["needle".into()]);
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert!(s.contains("needle"));
        assert_eq!(s.chars().count(), SNIPPET_LEN + 2);
        assert_eq!(snippet("short text", &["short".into()]), "short text");
    }

    #[test]
    fn highlights_merge_and_skip_unsafe_case_folds() {
        assert_eq!(
            highlight_ranges("Fix Billing bill", &["bill".into(), "billing".into()]),
            vec![4..11, 12..16]
        );
        assert!(highlight_ranges("İstanbul", &["istanbul".into()]).is_empty());
        assert!(highlight_ranges("abc", &[]).is_empty());
    }
}
