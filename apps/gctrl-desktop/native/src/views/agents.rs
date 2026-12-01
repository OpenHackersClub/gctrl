//! STUB: replaced by the Agents view.

use crate::shell::Nav;
use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Window, div};

pub struct AgentsView {
    _nav: Nav,
}

impl AgentsView {
    pub fn new(nav: Nav, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { _nav: nav }
    }
}

impl Render for AgentsView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::page_header("Agents", div()).child(div())
    }
}
