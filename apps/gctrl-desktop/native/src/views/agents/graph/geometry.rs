//! Edge shapes: cubic curves between node rectangles, with the arrowhead
//! that ends them. Pure, so the shapes are unit-tested apart from painting.

use super::layout::Rect;

pub type Pt = (f32, f32);

/// A cubic Bézier from `from` to `to`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve {
    pub from: Pt,
    pub c1: Pt,
    pub c2: Pt,
    pub to: Pt,
}

impl Curve {
    /// The point halfway along the parameter range.
    pub fn midpoint(&self) -> Pt {
        (
            (self.from.0 + 3. * self.c1.0 + 3. * self.c2.0 + self.to.0) / 8.,
            (self.from.1 + 3. * self.c1.1 + 3. * self.c2.1 + self.to.1) / 8.,
        )
    }

    /// Unit direction the curve arrives with.
    pub fn end_direction(&self) -> Pt {
        let d = unit((self.to.0 - self.c2.0, self.to.1 - self.c2.1));
        if d == (0., 0.) {
            unit((self.to.0 - self.from.0, self.to.1 - self.from.1))
        } else {
            d
        }
    }
}

fn unit(v: Pt) -> Pt {
    let len = (v.0 * v.0 + v.1 * v.1).sqrt();
    if len < 1e-4 {
        (0., 0.)
    } else {
        (v.0 / len, v.1 / len)
    }
}

/// Where the ray from the centre of `r` toward `target` leaves `r`.
pub fn border_point(r: &Rect, target: Pt) -> Pt {
    let (cx, cy) = r.center();
    let (dx, dy) = (target.0 - cx, target.1 - cy);
    if dx.abs() < 1e-4 && dy.abs() < 1e-4 {
        return (cx, cy);
    }
    let tx = if dx.abs() < 1e-4 {
        f32::MAX
    } else {
        r.w / 2. / dx.abs()
    };
    let ty = if dy.abs() < 1e-4 {
        f32::MAX
    } else {
        r.h / 2. / dy.abs()
    };
    let t = tx.min(ty);
    (cx + dx * t, cy + dy * t)
}

/// A curve between two rectangles of the network. It bows to the left of
/// the direction of travel, so the two directions between a pair of nodes
/// take different paths.
pub fn bowed(a: &Rect, b: &Rect, bow: f32) -> Curve {
    let (ca, cb) = (a.center(), b.center());
    let mid = ((ca.0 + cb.0) / 2., (ca.1 + cb.1) / 2.);
    let d = unit((cb.0 - ca.0, cb.1 - ca.1));
    let q = (mid.0 - d.1 * bow, mid.1 + d.0 * bow);
    let from = border_point(a, q);
    let to = border_point(b, q);
    // The quadratic with control point `q`, as a cubic.
    Curve {
        from,
        c1: (
            from.0 + 2. / 3. * (q.0 - from.0),
            from.1 + 2. / 3. * (q.1 - from.1),
        ),
        c2: (to.0 + 2. / 3. * (q.0 - to.0), to.1 + 2. / 3. * (q.1 - to.1)),
        to,
    }
}

/// A curve from the right edge of `a` to the left edge of `b`, for the
/// left-to-right task graph.
pub fn horizontal(a: &Rect, b: &Rect) -> Curve {
    let from = (a.right(), a.y + a.h / 2.);
    let to = (b.x, b.y + b.h / 2.);
    let reach = ((to.0 - from.0).abs() / 2.).max(40.);
    Curve {
        from,
        c1: (from.0 + reach, from.1),
        c2: (to.0 - reach, to.1),
        to,
    }
}

/// Stroke width of a network edge: grows with the message count.
pub fn edge_width(count: u32) -> f32 {
    (1. + (count.max(1) as f32).ln() * 1.2).min(6.)
}

/// The three corners of the arrowhead that ends `curve`, tip first.
pub fn arrow(curve: &Curve, width: f32) -> [Pt; 3] {
    let len = 8. + width * 1.5;
    let d = curve.end_direction();
    let n = (-d.1, d.0);
    let tip = curve.to;
    let base = (tip.0 - d.0 * len, tip.1 - d.1 * len);
    let half = len * 0.45;
    [
        tip,
        (base.0 + n.0 * half, base.1 + n.1 * half),
        (base.0 - n.0 * half, base.1 - n.1 * half),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32) -> Rect {
        Rect {
            x,
            y,
            w: 100.,
            h: 40.,
        }
    }

    #[test]
    fn border_point_lies_on_the_rectangle_edge() {
        let r = rect(0., 0.);
        assert_eq!(border_point(&r, (300., 20.)), (100., 20.));
        assert_eq!(border_point(&r, (50., -200.)), (50., 0.));
        let (x, y) = border_point(&r, (250., 120.));
        assert!((x - 100.).abs() < 1e-3 || (y - 40.).abs() < 1e-3);
    }

    #[test]
    fn bowed_curves_leave_and_arrive_at_the_borders() {
        let (a, b) = (rect(0., 0.), rect(400., 0.));
        let c = bowed(&a, &b, 28.);
        assert!(c.from.0 >= a.x - 0.01 && c.from.0 <= a.right() + 0.01);
        assert!(c.to.0 >= b.x - 0.01 && c.to.0 <= b.right() + 0.01);
    }

    #[test]
    fn the_two_directions_between_nodes_take_opposite_sides() {
        let (a, b) = (rect(0., 0.), rect(400., 0.));
        let ab = bowed(&a, &b, 28.).midpoint();
        let ba = bowed(&b, &a, 28.).midpoint();
        assert!((ab.1 - 20.) * (ba.1 - 20.) < 0.);
    }

    #[test]
    fn horizontal_curves_run_between_the_facing_sides() {
        let (a, b) = (rect(0., 0.), rect(300., 100.));
        let c = horizontal(&a, &b);
        assert_eq!(c.from, (100., 20.));
        assert_eq!(c.to, (300., 120.));
        assert_eq!(c.end_direction(), (1., 0.));
    }

    #[test]
    fn arrowhead_tip_is_the_curve_end() {
        let c = horizontal(&rect(0., 0.), &rect(300., 0.));
        let [tip, p, q] = arrow(&c, 2.);
        assert_eq!(tip, c.to);
        assert!(p.0 < tip.0 && q.0 < tip.0);
        assert!((p.1 - 20.) * (q.1 - 20.) < 0.);
    }

    #[test]
    fn edge_width_grows_with_count_and_is_capped() {
        assert_eq!(edge_width(0), 1.);
        assert_eq!(edge_width(1), 1.);
        assert!(edge_width(12) > edge_width(2));
        assert_eq!(edge_width(u32::MAX), 6.);
    }
}
