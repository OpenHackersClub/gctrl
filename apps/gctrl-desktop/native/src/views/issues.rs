//! STUB: replaced by the Board view.

use crate::shell::Nav;
use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Window, div};

pub struct IssueBoard {
    _nav: Nav,
}

impl IssueBoard {
    pub fn new(project: Option<String>, nav: Nav, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let _ = project;
        Self { _nav: nav }
    }
}

impl Render for IssueBoard {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::page_header("Board", div()).child(div())
    }
}
