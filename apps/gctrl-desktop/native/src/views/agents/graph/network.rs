//! The Network view: run nodes coloured by board column, agent nodes in
//! grey, `message` edges in sky and `handoff` edges in amber, drawn as
//! arrows whose width grows with `count`.

use super::edges::{EdgeDraw, edge_layer};
use super::geometry::bowed;
use super::layout::Rect;
use super::model::{
    NetKind, NetModel, NetNode, Range, network_layout, network_model, network_shape,
};
use super::{cached, scroll_area};
use crate::ui::{self, hue, time};
use crate::views::agents::AgentsView;
use crate::views::agents::board::column_accent;
use chrono::{DateTime, Utc};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::{
    AnyElement, ClickEvent, Context, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};

/// How far an edge curves away from the straight line.
const BOW: f32 = 26.;

fn edge_color(kind: &str) -> Hsla {
    match kind {
        "handoff" => hue::amber(),
        _ => hue::sky(),
    }
}

fn edge_tooltip(e: &crate::kernel::api::agents::GraphEdge, now: DateTime<Utc>) -> String {
    let mut text = format!("{} · {}×", e.kind, e.count);
    if let Some(at) = &e.last_at {
        text.push_str(&format!(" · last {}", time::relative(at, now)));
    }
    if let Some(s) = e.summary.as_ref().filter(|s| !s.is_empty()) {
        text.push('\n');
        text.push_str(s);
    }
    text
}

impl AgentsView {
    pub(super) fn render_network(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let now = Utc::now();
        let Some(resp) = self.graphs.net.as_ref() else {
            return match &self.graphs.net_error {
                Some(e) => ui::error_state(
                    format!("Cannot reach /api/agents/graph: {e}"),
                    cx.listener(|this, _, _, cx| this.load_network(true, cx)),
                )
                .into_any_element(),
                None => ui::loading("Loading agent network…").into_any_element(),
            };
        };
        let (complete, unresolved) = (resp.complete, resp.unresolved);
        let model = network_model(resp, &self.hidden, self.graphs.range, &self.needs_you, now);

        let mut note = h_flex()
            .gap_4()
            .px_4()
            .py_1p5()
            .text_size(px(11.))
            .text_color(hue::zinc(500))
            .border_b_1()
            .border_color(hue::zinc(800))
            .child(legend("message", hue::sky()))
            .child(legend("handoff", hue::amber()));
        if !complete {
            note = note.child(
                div()
                    .id("network-scanning")
                    .text_color(hue::amber())
                    .child("scanning transcripts… edges found so far")
                    .test_support(),
            );
        }
        if unresolved > 0 {
            note = note.child(div().child(format!("{unresolved} messages unresolved")));
        }
        if let Some(e) = &self.graphs.net_error {
            let tip: SharedString = e.clone().into();
            note = note.child(
                div()
                    .id("network-stale")
                    .ml_auto()
                    .text_color(hue::rose())
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child("kernel unreachable — showing last result"),
            );
        }

        let body = if model.nodes.is_empty() {
            ui::empty(match (complete, self.graphs.range) {
                (false, _) => "Scanning transcripts for messages between runs…",
                (true, Range::Week) => "No messages or hand-offs between runs in the last 7 days.",
                (true, Range::All) => "No messages or hand-offs between runs yet.",
            })
            .into_any_element()
        } else {
            let layout = cached(&mut self.graphs.net_layout, network_shape(&model), || {
                network_layout(&model)
            });
            self.render_network_graph(&model, &layout.rects, &layout, now, cx)
        };
        v_flex()
            .size_full()
            .min_w_0()
            .child(note)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn render_network_graph(
        &self,
        model: &NetModel,
        rects: &[Rect],
        layout: &super::layout::Layout,
        now: DateTime<Utc>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut draws = Vec::new();
        let mut hits = Vec::new();
        for (i, e) in model.edges.iter().enumerate() {
            if e.from == e.to {
                continue;
            }
            let color = edge_color(&e.edge.kind);
            let curve = bowed(&rects[e.from], &rects[e.to], BOW);
            let width = super::geometry::edge_width(e.edge.count);
            draws.push(EdgeDraw {
                curve,
                color: color.opacity(0.85),
                width,
            });
            let mid = curve.midpoint();
            let tip: SharedString = edge_tooltip(&e.edge, now).into();
            hits.push(
                div()
                    .id(SharedString::from(format!("net-edge-{i}")))
                    .absolute()
                    .left(px(mid.0 - 9.))
                    .top(px(mid.1 - 9.))
                    .size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(div().size(px(7.)).rounded_full().bg(color))
                    .test_support()
                    .into_any_element(),
            );
        }
        let nodes = model
            .nodes
            .iter()
            .zip(rects)
            .map(|(n, r)| self.render_net_node(n, r, cx));
        let layers = std::iter::once(edge_layer(draws).into_any_element())
            .chain(hits)
            .chain(nodes);
        scroll_area("network-scroll", layout, layers)
    }

    fn render_net_node(&self, node: &NetNode, r: &Rect, cx: &mut Context<Self>) -> AnyElement {
        let id = node.id.clone();
        let base = div()
            .id(SharedString::from(format!("net-node-{id}")))
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h));
        match &node.kind {
            NetKind::Run {
                column,
                project,
                title,
                detail,
            } => {
                let accent = column_accent(*column);
                let shown = self.inspected.as_deref() == Some(id.as_str());
                let tip: SharedString = detail.clone().into();
                base.flex()
                    .bg(hue::zinc(900))
                    .border_1()
                    .border_color(if shown {
                        hue::emerald().opacity(0.7)
                    } else {
                        hue::zinc(800)
                    })
                    .cursor_pointer()
                    .hover(|s| s.border_color(hue::zinc(600)))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        // A double-click shows the run, then opens it.
                        this.show(&id, window, cx);
                        if ev.click_count() >= 2 {
                            this.open_run(&id, window, cx);
                        }
                    }))
                    .child(div().w(px(3.)).flex_none().bg(accent))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .justify_center()
                            .px_2()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(hue::zinc(200))
                                    .child(title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(10.5))
                                    .text_color(hue::zinc(500))
                                    .child(format!("{project} · {}", column.label())),
                            ),
                    )
                    .test_support()
                    .into_any_element()
            }
            NetKind::Agent { label } => base
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(hue::zinc(800))
                .border_1()
                .border_color(hue::zinc(700))
                .text_size(px(11.))
                .text_color(hue::zinc(400))
                .child(label.clone())
                .test_support()
                .into_any_element(),
        }
    }
}

fn legend(label: &'static str, color: Hsla) -> gpui_kit::Div {
    h_flex()
        .gap_1p5()
        .child(div().w(px(14.)).h(px(2.)).mt(px(7.)).bg(color))
        .child(label)
}
