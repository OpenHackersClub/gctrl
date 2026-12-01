//! STUB: replaced by the Settings view.

use crate::shell::Nav;
use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Window, div};

pub struct SettingsView {
    _nav: Nav,
}

impl SettingsView {
    pub fn new(nav: Nav, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { _nav: nav }
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::page_header("Settings", div()).child(div())
    }
}
