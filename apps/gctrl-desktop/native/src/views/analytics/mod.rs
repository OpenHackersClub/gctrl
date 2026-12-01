//! `/analytics`, `/analytics/:tab` and `/analytics/sessions/:id`: the port of
//! the board SPA's `AnalyticsPage`. A tab bar, the provenance filter that
//! every tab applies, and one entity per tab. The shown tab owns its loads
//! and stream subscriptions, so switching tabs drops them.

mod charts;
mod contributions;
mod evals;
pub mod format;
mod overview;
mod sessions;
mod usage;
mod widgets;

#[cfg(test)]
mod tests;

pub use charts::HeatMode;
pub use contributions::{ContributionsTab, OpenSession, Since};
pub use evals::{EvalsTab, Lookup};
pub use overview::{OverviewData, OverviewTab};
pub use sessions::{DetailTab, Mode as SessionsMode, SessionsTab, SpanRow, flatten};
pub use usage::{NetWindow, UsageTab};

use crate::kernel::api::analytics::SessionKind;
use crate::shell::{AnalyticsTab, Nav, Route};
use crate::ui::{self, hue};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

/// The shown tab.
pub enum Body {
    Overview(Entity<OverviewTab>),
    Sessions(Entity<SessionsTab>),
    Usage(Entity<UsageTab>),
    Evals(Entity<EvalsTab>),
    Contributions(Entity<ContributionsTab>),
}

pub struct AnalyticsView {
    nav: Nav,
    tab: AnalyticsTab,
    kind: SessionKind,
    body: Body,
    _body_events: Option<Subscription>,
}

impl AnalyticsView {
    pub fn new(
        tab: AnalyticsTab,
        session_id: Option<String>,
        nav: Nav,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kind = SessionKind::default();
        let (body, events) = build(tab, kind, session_id, &nav, window, cx);
        Self {
            nav,
            tab,
            kind,
            body,
            _body_events: events,
        }
    }

    pub fn tab(&self) -> AnalyticsTab {
        self.tab
    }

    pub fn kind(&self) -> SessionKind {
        self.kind
    }

    pub fn body(&self) -> &Body {
        &self.body
    }

    /// Show `tab` and record its route. The current tab is dropped.
    pub fn select_tab(&mut self, tab: AnalyticsTab, window: &mut Window, cx: &mut Context<Self>) {
        if tab == self.tab {
            return;
        }
        self.show(tab, None, window, cx);
        let route = Route::Analytics {
            tab,
            session_id: None,
        };
        self.nav.set_route(&route.path(), window, cx);
    }

    /// Open the Sessions tab on session `id` and record its route.
    pub fn show_session(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        match &self.body {
            Body::Sessions(s) => {
                s.update(cx, |s, cx| s.select(Some(id), window, cx));
                return;
            }
            _ => self.show(AnalyticsTab::Sessions, Some(id.clone()), window, cx),
        }
        let route = Route::Analytics {
            tab: AnalyticsTab::Sessions,
            session_id: Some(id),
        };
        self.nav.set_route(&route.path(), window, cx);
    }

    fn show(
        &mut self,
        tab: AnalyticsTab,
        session_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (body, events) = build(tab, self.kind, session_id, &self.nav, window, cx);
        self.tab = tab;
        self.body = body;
        self._body_events = events;
        cx.notify();
    }

    /// Apply the provenance filter to the shown tab.
    pub fn set_kind(&mut self, kind: SessionKind, cx: &mut Context<Self>) {
        if kind == self.kind {
            return;
        }
        self.kind = kind;
        match &self.body {
            Body::Overview(e) => e.update(cx, |t, cx| t.set_kind(kind, cx)),
            Body::Sessions(e) => e.update(cx, |t, cx| t.set_kind(kind, cx)),
            Body::Usage(e) => e.update(cx, |t, cx| t.set_kind(kind, cx)),
            Body::Contributions(e) => e.update(cx, |t, cx| t.set_kind(kind, cx)),
            Body::Evals(_) => {}
        }
        cx.notify();
    }
}

fn build(
    tab: AnalyticsTab,
    kind: SessionKind,
    session_id: Option<String>,
    nav: &Nav,
    window: &mut Window,
    cx: &mut Context<AnalyticsView>,
) -> (Body, Option<Subscription>) {
    match tab {
        AnalyticsTab::Overview => (
            Body::Overview(cx.new(|cx| OverviewTab::new(kind, window, cx))),
            None,
        ),
        AnalyticsTab::Sessions => {
            let nav = nav.clone();
            (
                Body::Sessions(cx.new(|cx| SessionsTab::new(kind, session_id, nav, window, cx))),
                None,
            )
        }
        AnalyticsTab::Usage => (
            Body::Usage(cx.new(|cx| UsageTab::new(kind, window, cx))),
            None,
        ),
        AnalyticsTab::Evals => (Body::Evals(cx.new(|cx| EvalsTab::new(window, cx))), None),
        AnalyticsTab::Contributions => {
            let entity = cx.new(|cx| ContributionsTab::new(kind, window, cx));
            let sub = cx.subscribe_in(&entity, window, |this, _, ev: &OpenSession, window, cx| {
                this.show_session(ev.0.clone(), window, cx)
            });
            (Body::Contributions(entity), Some(sub))
        }
    }
}

impl Render for AnalyticsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = AnalyticsTab::ALL
            .iter()
            .position(|t| *t == self.tab)
            .unwrap_or(0);
        let tabs = TabBar::new("analytics-tabs")
            .underline()
            .small()
            .selected_index(selected)
            .children(AnalyticsTab::ALL.map(|t| {
                Tab::new()
                    .label(t.label())
                    .debug_selector(move || format!("analytics-tab-{}", t.slug()))
            }))
            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                if let Some(tab) = AnalyticsTab::ALL.get(*ix) {
                    this.select_tab(*tab, window, cx);
                }
            }));

        let entity = cx.entity().downgrade();
        let kinds: Vec<(SessionKind, &'static str)> =
            SessionKind::ALL.iter().map(|k| (*k, k.label())).collect();
        let kind_filter = div()
            .id("analytics-kind")
            .tooltip(|window, cx| {
                Tooltip::new(
                    "internal = scheduler+api, external = otel-ingested. See analytics spec §1.",
                )
                .build(window, cx)
            })
            .child(widgets::segmented(
                "analytics-kind-toggle",
                &kinds,
                self.kind,
                move |k, _, cx| {
                    entity.update(cx, |this, cx| this.set_kind(k, cx)).ok();
                },
            ));
        let live = div()
            .id("analytics-live")
            .ml_3()
            .tooltip(|window, cx| {
                Tooltip::new("Live updates stream from /api/sessions/stream — no polling.")
                    .build(window, cx)
            })
            .child(ui::pill("● live", hue::emerald()));

        let body = match &self.body {
            Body::Overview(e) => e.clone().into_any_element(),
            Body::Sessions(e) => e.clone().into_any_element(),
            Body::Usage(e) => e.clone().into_any_element(),
            Body::Evals(e) => e.clone().into_any_element(),
            Body::Contributions(e) => e.clone().into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(40.))
                    .px_4()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(hue::zinc(800))
                    .child(div().flex_1().min_w_0().child(tabs))
                    .child(kind_filter)
                    .child(live),
            )
            .child(div().flex_1().min_h_0().child(body))
    }
}
