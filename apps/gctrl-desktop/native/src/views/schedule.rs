//! STUB: replaced by the Schedule view.

use crate::shell::Nav;
use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Window, div};

pub struct ScheduleView {
    _nav: Nav,
}

impl ScheduleView {
    pub fn new(name: Option<String>, run_id: Option<String>, nav: Nav, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let _ = name;
        let _ = run_id;
        Self { _nav: nav }
    }
}

impl Render for ScheduleView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::page_header("Schedule", div()).child(div())
    }
}
