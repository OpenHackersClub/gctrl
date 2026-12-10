//! Paints edges with GPUI's path API: a stroked cubic curve and a filled
//! arrowhead per edge, on a canvas that covers the graph's content area.

use super::geometry::{Curve, Pt, arrow};
use gpui_kit::{Hsla, IntoElement, PathBuilder, Pixels, Point, Styled as _, canvas, point, px};

/// One edge to paint, in the content area's coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeDraw {
    pub curve: Curve,
    pub color: Hsla,
    pub width: f32,
}

/// A canvas that fills its (relatively positioned) parent and paints
/// `edges` at the parent's origin.
pub fn edge_layer(edges: Vec<EdgeDraw>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let at = |p: Pt| -> Point<Pixels> {
                point(bounds.origin.x + px(p.0), bounds.origin.y + px(p.1))
            };
            for e in &edges {
                let mut line = PathBuilder::stroke(px(e.width));
                line.move_to(at(e.curve.from));
                line.cubic_bezier_to(at(e.curve.to), at(e.curve.c1), at(e.curve.c2));
                if let Ok(path) = line.build() {
                    window.paint_path(path, e.color);
                }
                let [tip, left, right] = arrow(&e.curve, e.width);
                let mut head = PathBuilder::fill();
                head.move_to(at(tip));
                head.line_to(at(left));
                head.line_to(at(right));
                head.close();
                if let Ok(path) = head.build() {
                    window.paint_path(path, e.color);
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
