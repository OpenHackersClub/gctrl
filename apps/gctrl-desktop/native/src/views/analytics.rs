//! STUB: replaced by the Analytics view.

use crate::shell::{AnalyticsTab, Nav};
use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Window, div};

pub struct AnalyticsView {
    _nav: Nav,
}

impl AnalyticsView {
    pub fn new(tab: AnalyticsTab, session_id: Option<String>, nav: Nav, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let _ = tab;
        let _ = session_id;
        Self { _nav: nav }
    }
}

impl Render for AnalyticsView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::page_header("Analytics", div()).child(div())
    }
}
