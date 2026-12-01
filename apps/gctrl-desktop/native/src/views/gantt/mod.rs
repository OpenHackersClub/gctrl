//! STUB: replaced by the Gantt view.

pub mod geom;

use crate::shell::Nav;
use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Window, div};

pub struct GanttView {
    _nav: Nav,
}

impl GanttView {
    pub fn new(project: Option<String>, nav: Nav, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let _ = project;
        Self { _nav: nav }
    }
}

impl Render for GanttView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::page_header("Gantt", div()).child(div())
    }
}
