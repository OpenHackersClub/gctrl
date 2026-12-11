//! What the kanban and Gantt pages share, from the SPA's `App.tsx`,
//! `useProjects`, `useIssues`, `useProjectRoute` and `ProjectSelector`: the
//! project list and selection, the selected project's issues, the header
//! (project selector, kanban/gantt switch, issue count, New issue), the
//! create-issue dialog and the issue detail sheet.

use super::create::{CreateIssueForm, IssueDraft};
use super::detail::IssueDetail;
use crate::kernel::api::board::{self, Issue, NewIssue, Project};
use crate::kernel::{self, KernelError};
use crate::shell::{BoardView, Nav, toast};
use crate::ui::{self, hue};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{
    Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use std::rc::Rc;

/// `/projects/KEY` or `/projects/KEY/gantt`.
pub fn project_path(key: &str, view: BoardView) -> String {
    match view {
        BoardView::Kanban => format!("/projects/{key}"),
        BoardView::Gantt => format!("/projects/{key}/gantt"),
    }
}

/// The selector's create-project inputs.
pub struct NewProjectInputs {
    pub name: Entity<InputState>,
    pub key: Entity<InputState>,
    _enter: Subscription,
}

pub struct BoardState {
    pub nav: Nav,
    pub view: BoardView,
    /// The project key from the route; resolved once projects load.
    pub route_key: Option<String>,
    /// `None` until the first successful load.
    pub projects: Option<Vec<Project>>,
    /// The first load's error, shown while there is no list.
    pub projects_error: Option<KernelError>,
    pub project: Option<Project>,
    /// The selected project's issues; `None` until they load.
    pub issues: Option<Vec<Issue>>,
    pub issues_error: Option<KernelError>,
    pub selector_open: bool,
    pub new_project: Option<NewProjectInputs>,
    /// The open create-issue form.
    pub create_form: Option<Entity<CreateIssueForm>>,
    /// The open detail sheet.
    pub detail: Option<Entity<IssueDetail>>,
    projects_task: Option<Task<()>>,
    issues_task: Option<Task<()>>,
}

impl BoardState {
    pub fn new(route_key: Option<String>, view: BoardView, nav: Nav) -> Self {
        Self {
            nav,
            view,
            route_key,
            projects: None,
            projects_error: None,
            project: None,
            issues: None,
            issues_error: None,
            selector_open: false,
            new_project: None,
            create_form: None,
            detail: None,
            projects_task: None,
            issues_task: None,
        }
    }

    pub fn issue(&self, id: &str) -> Option<&Issue> {
        self.issues.as_ref()?.iter().find(|i| i.id == id)
    }
}

/// A page that shows the board chrome: the kanban board or the Gantt view.
pub trait BoardPage: Sized + 'static {
    fn board(&self) -> &BoardState;
    fn board_mut(&mut self) -> &mut BoardState;

    /// The selected project changed: load the page's own data.
    fn project_changed(&mut self, window: &mut Window, cx: &mut Context<Self>);

    /// The selected project's issues loaded.
    fn issues_loaded(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// An issue was created and appended to the list.
    fn issue_created(&mut self, _issue: &Issue, _window: &mut Window, _cx: &mut Context<Self>) {}
}

/// `GET /projects`, then resolve the route's key to a project.
pub fn load_projects<P: BoardPage>(this: &mut P, window: &mut Window, cx: &mut Context<P>) {
    let task = kernel::run_in(
        window,
        cx,
        board::projects,
        |this: &mut P, result, window, cx| {
            match result {
                Ok(projects) => {
                    let b = this.board_mut();
                    b.projects_error = None;
                    let current = b.project.as_ref().map(|p| p.id.clone());
                    let resolved = match (&current, &b.route_key) {
                        (Some(id), _) => projects.iter().find(|p| &p.id == id).cloned(),
                        (None, Some(key)) => projects.iter().find(|p| &p.key == key).cloned(),
                        (None, None) => None,
                    };
                    let changed = resolved.as_ref().map(|p| &p.id) != current.as_ref();
                    b.projects = Some(projects);
                    b.project = resolved;
                    if changed {
                        project_selected(this, window, cx);
                    }
                }
                Err(e) => {
                    let b = this.board_mut();
                    if b.projects.is_none() {
                        b.projects_error = Some(e);
                    } else {
                        toast::kernel_error(window, cx, &e);
                    }
                }
            }
            cx.notify();
        },
    );
    this.board_mut().projects_task = Some(task);
}

fn project_selected<P: BoardPage>(this: &mut P, window: &mut Window, cx: &mut Context<P>) {
    let b = this.board_mut();
    b.issues = None;
    b.issues_error = None;
    b.issues_task = None;
    load_issues(this, window, cx);
    this.project_changed(window, cx);
}

/// Choose `project`: record `/projects/KEY[/gantt]` as the window's route
/// and load its issues.
pub fn select_project<P: BoardPage>(
    this: &mut P,
    project: Project,
    window: &mut Window,
    cx: &mut Context<P>,
) {
    let b = this.board_mut();
    b.selector_open = false;
    b.new_project = None;
    b.nav
        .set_route(&project_path(&project.key, b.view), window, cx);
    b.route_key = Some(project.key.clone());
    let same = b.project.as_ref().is_some_and(|p| p.id == project.id);
    b.project = Some(project);
    if !same {
        project_selected(this, window, cx);
    }
    cx.notify();
}

/// `GET /issues?project_id=` for the selected project. A failure keeps the
/// last list and shows a toast; with no list yet the page shows the error.
pub fn load_issues<P: BoardPage>(this: &mut P, window: &mut Window, cx: &mut Context<P>) {
    let Some(project_id) = this.board().project.as_ref().map(|p| p.id.clone()) else {
        return;
    };
    let wanted = project_id.clone();
    let task = kernel::run_in(
        window,
        cx,
        move |k| board::issues(k, &project_id),
        move |this: &mut P, result, window, cx| {
            let b = this.board_mut();
            if b.project.as_ref().map(|p| &p.id) != Some(&wanted) {
                return;
            }
            match result {
                Ok(issues) => {
                    if let Some(detail) = b.detail.clone() {
                        let id = detail.read(cx).issue.id.clone();
                        if let Some(fresh) = issues.iter().find(|i| i.id == id) {
                            detail.update(cx, |d, cx| d.refresh_issue(fresh, cx));
                        }
                    }
                    b.issues = Some(issues);
                    b.issues_error = None;
                    this.issues_loaded(window, cx);
                }
                Err(e) => {
                    if b.issues.is_none() {
                        b.issues_error = Some(e);
                    } else {
                        toast::kernel_error(window, cx, &e);
                    }
                }
            }
            cx.notify();
        },
    );
    this.board_mut().issues_task = Some(task);
}

/// Open the create-issue dialog for the selected project.
pub fn open_create_dialog<P: BoardPage>(this: &mut P, window: &mut Window, cx: &mut Context<P>) {
    if this.board().project.is_none() {
        return;
    }
    let page = cx.weak_entity();
    let on_submit = Rc::new(
        move |draft: IssueDraft, window: &mut Window, cx: &mut App| {
            page.update(cx, |this, cx| create_issue(this, draft, window, cx))
                .ok();
        },
    );
    let page = cx.weak_entity();
    let on_close = Rc::new(move |window: &mut Window, cx: &mut App| {
        window.close_dialog(cx);
        page.update(cx, |this, cx| {
            this.board_mut().create_form = None;
            cx.notify();
        })
        .ok();
    });
    let form = cx.new(|cx| CreateIssueForm::new(on_submit, on_close, window, cx));
    this.board_mut().create_form = Some(form.clone());
    let page = cx.weak_entity();
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let handle = form.read(cx).title.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        let page = page.clone();
        dialog
            .title("New issue")
            .w(px(448.))
            .child(form.clone())
            .on_close(move |_, _, cx| {
                page.update(cx, |this, cx| {
                    this.board_mut().create_form = None;
                    cx.notify();
                })
                .ok();
            })
    });
}

/// `POST /issues` with the draft. On success the issue joins the list, the
/// dialog closes and a toast names it.
pub fn create_issue<P: BoardPage>(
    this: &mut P,
    draft: IssueDraft,
    window: &mut Window,
    cx: &mut Context<P>,
) {
    let Some(project) = this.board().project.clone() else {
        return;
    };
    let body = NewIssue::by_user(
        &project.id,
        &draft.title,
        draft.description,
        draft.priority.as_str(),
        draft.labels,
    );
    kernel::run_in(
        window,
        cx,
        move |k| board::create_issue(k, &body),
        move |this: &mut P, result, window, cx| {
            match result {
                Ok(issue) => {
                    toast::success(window, cx, format!("Created {}", issue.id));
                    let b = this.board_mut();
                    if b.project.as_ref().is_some_and(|p| p.id == issue.project_id)
                        && let Some(list) = b.issues.as_mut()
                    {
                        list.push(issue.clone());
                    }
                    if b.create_form.take().is_some() {
                        window.close_dialog(cx);
                    }
                    this.issue_created(&issue, window, cx);
                }
                Err(e) => {
                    toast::kernel_error(window, cx, &e);
                    if let Some(form) = this.board().create_form.clone() {
                        form.update(cx, |f, cx| f.set_submitting(false, cx));
                    }
                }
            }
            cx.notify();
        },
    )
    .detach();
}

/// Open the detail sheet for `issue`.
pub fn open_detail<P: BoardPage>(
    this: &mut P,
    issue: Issue,
    window: &mut Window,
    cx: &mut Context<P>,
) {
    let page = cx.weak_entity();
    let on_update = Rc::new(move |window: &mut Window, cx: &mut App| {
        page.update(cx, |this, cx| load_issues(this, window, cx))
            .ok();
    });
    let detail = cx.new(|cx| IssueDetail::new(issue, on_update, window, cx));
    this.board_mut().detail = Some(detail.clone());
    let page = cx.weak_entity();
    window.open_sheet(cx, move |sheet, _, cx| {
        let page = page.clone();
        sheet
            .size(px(512.))
            .title(detail.read(cx).title())
            .child(detail.clone())
            .on_close(move |_, _, cx| {
                page.update(cx, |this, cx| {
                    this.board_mut().detail = None;
                    cx.notify();
                })
                .ok();
            })
    });
    cx.notify();
}

fn create_project<P: BoardPage>(this: &mut P, window: &mut Window, cx: &mut Context<P>) {
    let Some(inputs) = this.board().new_project.as_ref() else {
        return;
    };
    let name = inputs.name.read(cx).value().trim().to_string();
    let key = inputs.key.read(cx).value().trim().to_uppercase();
    if name.is_empty() || key.is_empty() {
        return;
    }
    kernel::run_in(
        window,
        cx,
        move |k| board::create_project(k, &name, &key),
        |this: &mut P, result, window, cx| match result {
            Ok(project) => {
                if let Some(list) = this.board_mut().projects.as_mut() {
                    list.push(project.clone());
                }
                select_project(this, project, window, cx);
            }
            Err(e) => toast::kernel_error(window, cx, &e),
        },
    )
    .detach();
}

fn start_new_project<P: BoardPage>(this: &mut P, window: &mut Window, cx: &mut Context<P>) {
    let name = cx.new(|cx| InputState::new(window, cx).placeholder("Project name"));
    let key = cx.new(|cx| InputState::new(window, cx).placeholder("KEY (e.g. BACK)"));
    let enter = cx.subscribe_in(
        &key,
        window,
        |this: &mut P, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                create_project(this, window, cx);
            }
        },
    );
    let focus = name.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
    this.board_mut().new_project = Some(NewProjectInputs {
        name,
        key,
        _enter: enter,
    });
    cx.notify();
}

// ── Rendering ──────────────────────────────────────────────────────────

fn divider() -> Div {
    div().w(px(1.)).h(px(20.)).bg(hue::zinc(800))
}

fn selector<P: BoardPage>(this: &P, cx: &mut Context<P>) -> impl IntoElement {
    let b = this.board();
    let trigger = Button::new("project-selector")
        .small()
        .outline()
        .dropdown_caret(true)
        .min_w(px(160.))
        .map(|btn| match (&b.projects, &b.project) {
            (None, _) => btn.label("loading..."),
            (Some(_), Some(p)) => btn.child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(hue::emerald().opacity(0.8))
                            .child(p.key.clone()),
                    )
                    .child(div().text_color(hue::zinc(300)).child(p.name.clone())),
            ),
            (Some(_), None) => btn.label("Select project"),
        });

    let projects = b.projects.clone().unwrap_or_default();
    let selected = b.project.as_ref().map(|p| p.id.clone());
    let rows = projects.into_iter().enumerate().map(|(ix, p)| {
        let active = selected.as_ref() == Some(&p.id);
        let key = p.key.clone();
        let has_repo = p.github_repo.is_some();
        let pick = p.clone();
        h_flex()
            .id(("project-row", ix))
            .w_full()
            .gap_2p5()
            .px_2()
            .py_1p5()
            .rounded_sm()
            .cursor_pointer()
            .when(active, |el| el.bg(hue::zinc(800).opacity(0.5)))
            .hover(|s| s.bg(hue::zinc(800)))
            .on_click(cx.listener(move |this, _, window, cx| {
                select_project(this, pick.clone(), window, cx)
            }))
            .child(
                div()
                    .w(px(48.))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(hue::emerald().opacity(0.7))
                    .child(p.key.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(hue::zinc(300))
                    .child(p.name.clone()),
            )
            .when(has_repo, |el| {
                el.child(
                    div()
                        .text_size(px(10.))
                        .text_color(hue::zinc(600))
                        .child("GH"),
                )
            })
            .child(
                Button::new(("open-window", ix))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::ExternalLink))
                    .tooltip("Open in new window")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let b = this.board_mut();
                        b.selector_open = false;
                        b.nav
                            .open_window(&project_path(&key, BoardView::Kanban), cx);
                        cx.notify();
                    })),
            )
    });

    let footer: AnyElement = match &b.new_project {
        Some(inputs) => v_flex()
            .gap_2()
            .pt_2()
            .child(Input::new(&inputs.name).small())
            .child(Input::new(&inputs.key).small())
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("create-project")
                            .label("Create")
                            .primary()
                            .xsmall()
                            .flex_1()
                            .on_click(
                                cx.listener(|this, _, window, cx| create_project(this, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("cancel-project")
                            .label("Cancel")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.board_mut().new_project = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element(),
        None => Button::new("new-project")
            .label("+ Create project")
            .ghost()
            .small()
            .w_full()
            .on_click(cx.listener(|this, _, window, cx| start_new_project(this, window, cx)))
            .into_any_element(),
    };

    let empty = b.projects.as_ref().is_some_and(|p| p.is_empty()) && b.new_project.is_none();
    Popover::new("project-popover")
        .trigger(trigger)
        .open(b.selector_open)
        .on_open_change(cx.listener(|this, open: &bool, _, cx| {
            let b = this.board_mut();
            b.selector_open = *open;
            if !*open {
                b.new_project = None;
            }
            cx.notify();
        }))
        .w(px(256.))
        .p_1()
        .child(
            v_flex()
                .id("project-list")
                .max_h(px(320.))
                .overflow_y_scroll()
                .when(empty, |el| {
                    el.child(
                        div()
                            .px_3()
                            .py_4()
                            .text_sm()
                            .text_color(hue::zinc(500))
                            .child("No projects yet"),
                    )
                })
                .children(rows),
        )
        .child(
            div()
                .mt_1()
                .pt_1()
                .border_t_1()
                .border_color(hue::zinc(800))
                .child(footer),
        )
}

fn view_switch<P: BoardPage>(b: &BoardState, key: &str, cx: &mut Context<P>) -> impl IntoElement {
    let button = |view: BoardView, label: &'static str| {
        let path = project_path(key, view);
        Button::new(label)
            .label(label)
            .xsmall()
            .ghost()
            .selected(b.view == view)
            .on_click(cx.listener(move |this: &mut P, _, window, cx| {
                if this.board().view != view {
                    this.board().nav.go(&path, window, cx);
                }
            }))
    };
    h_flex()
        .gap_px()
        .p_px()
        .bg(hue::zinc(800).opacity(0.6))
        .child(button(BoardView::Kanban, "kanban"))
        .child(button(BoardView::Gantt, "gantt"))
}

/// The page header: title, project selector and view switch on the left;
/// `KEY / N issues` and New issue on the right.
pub fn header<P: BoardPage>(this: &P, cx: &mut Context<P>) -> impl IntoElement {
    let b = this.board();
    let project = b.project.clone();
    let count = b.issues.as_ref().map_or(0, Vec::len);
    h_flex()
        .h(px(48.))
        .flex_shrink_0()
        .px_4()
        .justify_between()
        .border_b_1()
        .border_color(hue::zinc(800))
        .child(
            h_flex()
                .gap_3()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hue::zinc(100))
                        .child("Board"),
                )
                .child(divider())
                .child(selector(this, cx))
                .when_some(project.clone(), |el, p| {
                    el.child(divider()).child(view_switch(b, &p.key, cx))
                }),
        )
        .child(
            h_flex()
                .gap_4()
                .when_some(project.clone(), |el, p| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(hue::zinc(500))
                            .child(format!("{} / {count} issues", p.key)),
                    )
                })
                .child(
                    Button::new("new-issue")
                        .label("New issue")
                        .icon(Icon::new(IconName::Plus))
                        .small()
                        .outline()
                        .disabled(project.is_none())
                        .on_click(
                            cx.listener(|this, _, window, cx| open_create_dialog(this, window, cx)),
                        ),
                ),
        )
}

/// Wrap a page state in an observable element named `id`.
pub fn state(id: &'static str, body: impl IntoElement) -> AnyElement {
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .size_full()
        .child(body)
        .test_support()
        .into_any_element()
}

/// The page body before a project's data can show: "Kernel starting…"
/// before projects load (`board-starting`), the load error with retry
/// (`board-error`), or "no project selected" (`board-no-project`). `None`
/// once a project is selected.
pub fn gate<P: BoardPage>(this: &P, hint: &'static str, cx: &mut Context<P>) -> Option<AnyElement> {
    let b = this.board();
    if b.projects.is_none() {
        return Some(match &b.projects_error {
            Some(e) => state(
                "board-error",
                ui::error_state(
                    e.message(),
                    cx.listener(|this: &mut P, _, window, cx| {
                        this.board_mut().projects_error = None;
                        load_projects(this, window, cx);
                        cx.notify();
                    }),
                ),
            ),
            None => state("board-starting", ui::kernel_starting()),
        });
    }
    if b.project.is_none() {
        return Some(state("board-no-project", no_project(hint)));
    }
    None
}

/// The empty state when no project is selected.
pub fn no_project(hint: &'static str) -> Div {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_3()
        .child(
            div()
                .text_sm()
                .text_color(hue::zinc(600))
                .child("> no project selected"),
        )
        .child(div().text_xs().text_color(hue::zinc(600)).child(hint))
}

/// The error state for a failed first load (`load-error`), with retry.
pub fn load_error<P: 'static>(
    e: &KernelError,
    cx: &mut Context<P>,
    retry: impl Fn(&mut P, &mut Window, &mut Context<P>) + 'static,
) -> AnyElement {
    state(
        "load-error",
        ui::error_state(
            e.message(),
            cx.listener(move |this, _, window, cx| retry(this, window, cx)),
        ),
    )
}

/// A stable element id from text.
pub fn id(prefix: &str, key: &str) -> SharedString {
    SharedString::from(format!("{prefix}-{key}"))
}
