//! STUB: replaced by the New agent view.

use crate::shell::Nav;
use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Window, div};

pub struct NewAgentView {
    _nav: Nav,
}

impl NewAgentView {
    pub fn new(nav: Nav, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { _nav: nav }
    }
}

impl Render for NewAgentView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::page_header("New agent", div()).child(div())
    }
}
