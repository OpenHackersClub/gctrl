//! Node placement for the two graph views, as pure functions of node sizes
//! and edge lists. Both are deterministic: the same input always yields the
//! same positions, so a graph whose shape did not change keeps its layout
//! across polls.
//!
//! - [`layered`] places a directed graph left to right: a node's layer is
//!   its longest path from a source, ignoring back edges; rows inside a
//!   layer follow the barycenter of the neighbours; *pinned* nodes (the
//!   goal and the steps) share the top row, so the step chain reads as one
//!   line in order.
//! - [`force`] places a graph that has cycles: a force-directed layout from
//!   a fixed circular start, then a separation pass that leaves no two
//!   nodes overlapping.

/// Space around the laid-out graph.
pub const MARGIN: f32 = 24.;
/// Horizontal space between layers, where edges run.
const LAYER_GAP: f32 = 72.;
/// Vertical space between rows of one layer.
const ROW_GAP: f32 = 16.;
/// Leaves one layer stacks before it wraps into another column.
const FAN_OUT: usize = 12;
/// Space between the wrapped columns of one layer.
const WRAP_GAP: f32 = 16.;
/// Minimum clear space between two nodes of the force layout.
const NODE_GAP: f32 = 24.;
/// Ideal distance between two linked nodes on the squashed plane; the
/// separation pass adds the room the node sizes need.
const IDEAL_EDGE: f32 = 60.;
/// Nodes are wider than tall: the simulation runs on a squashed plane and
/// its x axis stretches back by this factor.
const X_STRETCH: f32 = 1.6;
const FORCE_ITERATIONS: usize = 300;
const SEPARATION_PASSES: usize = 600;
const SWEEPS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }

    /// The rectangles come closer than `gap` on both axes.
    pub fn overlaps(&self, other: &Rect, gap: f32) -> bool {
        self.x < other.right() + gap
            && other.x < self.right() + gap
            && self.y < other.bottom() + gap
            && other.y < self.bottom() + gap
    }
}

/// Node rectangles in input order, and the size of the area that holds them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    pub rects: Vec<Rect>,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayeredNode {
    pub w: f32,
    pub h: f32,
    /// Sits on the top row of its layer, ahead of every other node.
    pub pinned: bool,
}

/// Edges `(from, to)` of `n` nodes that close a cycle in a depth-first walk
/// from the sources, in input order. Self-loops count.
fn back_edges(n: usize, edges: &[(usize, usize)]) -> Vec<bool> {
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, &(a, _)) in edges.iter().enumerate() {
        out[a].push(i);
    }
    let mut indegree = vec![0usize; n];
    for &(_, b) in edges {
        indegree[b] += 1;
    }
    // 0 unseen, 1 on the stack, 2 done.
    let mut state = vec![0u8; n];
    let mut back = vec![false; edges.len()];
    let roots = (0..n)
        .filter(|&v| indegree[v] == 0)
        .chain(0..n)
        .collect::<Vec<_>>();
    for root in roots {
        if state[root] != 0 {
            continue;
        }
        // (node, next outgoing edge to try)
        let mut stack: Vec<(usize, usize)> = vec![(root, 0)];
        state[root] = 1;
        while let Some(top) = stack.last().copied() {
            let (v, next) = top;
            if next < out[v].len() {
                if let Some(t) = stack.last_mut() {
                    t.1 += 1;
                }
                let e = out[v][next];
                let to = edges[e].1;
                match state[to] {
                    0 => {
                        state[to] = 1;
                        stack.push((to, 0));
                    }
                    1 => back[e] = true,
                    _ => {}
                }
            } else {
                state[v] = 2;
                stack.pop();
            }
        }
    }
    back
}

/// Layer of every node: the longest path from a source over the edges that
/// are not back edges.
pub fn layers(n: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    let back = back_edges(n, edges);
    let forward: Vec<(usize, usize)> = edges
        .iter()
        .zip(&back)
        .filter(|(_, b)| !**b)
        .map(|(e, _)| *e)
        .collect();
    let mut indegree = vec![0usize; n];
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(a, b) in &forward {
        indegree[b] += 1;
        out[a].push(b);
    }
    let mut layer = vec![0usize; n];
    let mut ready: std::collections::BTreeSet<usize> =
        (0..n).filter(|&v| indegree[v] == 0).collect();
    while let Some(v) = ready.pop_first() {
        for &w in &out[v] {
            layer[w] = layer[w].max(layer[v] + 1);
            indegree[w] -= 1;
            if indegree[w] == 0 {
                ready.insert(w);
            }
        }
    }
    layer
}

/// Left-to-right layered layout.
pub fn layered(nodes: &[LayeredNode], edges: &[(usize, usize)]) -> Layout {
    let n = nodes.len();
    if n == 0 {
        return Layout::default();
    }
    let edges: Vec<(usize, usize)> = edges
        .iter()
        .copied()
        .filter(|&(a, b)| a < n && b < n)
        .collect();
    let layer = layers(n, &edges);
    let back = back_edges(n, &edges);
    let depth = layer.iter().copied().max().unwrap_or(0) + 1;
    let mut columns: Vec<Vec<usize>> = vec![Vec::new(); depth];
    for v in 0..n {
        columns[layer[v]].push(v);
    }
    // Neighbours over forward edges only.
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (&(a, b), &is_back) in edges.iter().zip(&back) {
        if !is_back && layer[a] != layer[b] {
            succs[a].push(b);
            preds[b].push(a);
        }
    }

    let mut row = vec![0usize; n];
    let renumber = |columns: &Vec<Vec<usize>>, row: &mut Vec<usize>| {
        for col in columns {
            for (r, &v) in col.iter().enumerate() {
                row[v] = r;
            }
        }
    };
    renumber(&columns, &mut row);
    let reorder = |col: &mut Vec<usize>, row: &[usize], neighbours: &[Vec<usize>]| {
        let key = |v: usize| -> f32 {
            let ns = &neighbours[v];
            if ns.is_empty() {
                row[v] as f32
            } else {
                ns.iter().map(|&u| row[u] as f32).sum::<f32>() / ns.len() as f32
            }
        };
        let mut keyed: Vec<(bool, f32, usize)> =
            col.iter().map(|&v| (!nodes[v].pinned, key(v), v)).collect();
        keyed.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                .then(a.2.cmp(&b.2))
        });
        *col = keyed.into_iter().map(|(_, _, v)| v).collect();
    };
    for _ in 0..SWEEPS {
        for l in 1..depth {
            let mut col = std::mem::take(&mut columns[l]);
            reorder(&mut col, &row, &preds);
            columns[l] = col;
            renumber(&columns, &mut row);
        }
        for l in (0..depth.saturating_sub(1)).rev() {
            let mut col = std::mem::take(&mut columns[l]);
            reorder(&mut col, &row, &succs);
            columns[l] = col;
            renumber(&columns, &mut row);
        }
    }

    let mut rects = vec![Rect::default(); n];
    let mut x = MARGIN;
    let (mut width, mut height) = (0f32, 0f32);
    for col in &columns {
        // A layer with a wide fan-out of leaves wraps into extra columns.
        let leaves = col
            .iter()
            .filter(|&&v| !nodes[v].pinned && succs[v].is_empty())
            .count();
        let per_column = if leaves > FAN_OUT {
            FAN_OUT
        } else {
            col.len().max(1)
        };
        for chunk in col.chunks(per_column) {
            let col_w = chunk.iter().map(|&v| nodes[v].w).fold(0., f32::max);
            let mut y = MARGIN;
            for &v in chunk {
                rects[v] = Rect {
                    x,
                    y,
                    w: nodes[v].w,
                    h: nodes[v].h,
                };
                y += nodes[v].h + ROW_GAP;
                height = height.max(y - ROW_GAP);
            }
            x += col_w + WRAP_GAP;
        }
        x += LAYER_GAP - WRAP_GAP;
        width = width.max(x - LAYER_GAP);
    }
    Layout {
        rects,
        width: width + MARGIN,
        height: height + MARGIN,
    }
}

/// Deterministic force-directed layout of nodes of the given `(w, h)`
/// sizes. Start positions are a circle in input order, so callers that
/// sort nodes by group keep a group's nodes next to each other.
pub fn force(sizes: &[(f32, f32)], edges: &[(usize, usize)]) -> Layout {
    let n = sizes.len();
    if n == 0 {
        return Layout::default();
    }
    let edges: Vec<(usize, usize)> = edges
        .iter()
        .copied()
        .filter(|&(a, b)| a < n && b < n && a != b)
        .collect();
    // Connected components, in order of their first node.
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut v: usize) -> usize {
        while parent[v] != v {
            parent[v] = parent[parent[v]];
            v = parent[v];
        }
        v
    }
    for &(a, b) in &edges {
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
        parent[ra.max(rb)] = ra.min(rb);
    }
    let mut members: Vec<Vec<usize>> = Vec::new();
    let mut slot = vec![usize::MAX; n];
    let mut comp = vec![0usize; n];
    for (v, c) in comp.iter_mut().enumerate() {
        let r = find(&mut parent, v);
        if slot[r] == usize::MAX {
            slot[r] = members.len();
            members.push(Vec::new());
        }
        *c = slot[r];
        members[slot[r]].push(v);
    }
    let mut local = vec![0usize; n];
    for m in &members {
        for (i, &v) in m.iter().enumerate() {
            local[v] = i;
        }
    }
    // Each component settles alone, so unrelated components do not push
    // one another apart.
    let parts: Vec<Layout> = members
        .iter()
        .enumerate()
        .map(|(c, m)| {
            let sub_sizes: Vec<(f32, f32)> = m.iter().map(|&v| sizes[v]).collect();
            let sub_edges: Vec<(usize, usize)> = edges
                .iter()
                .filter(|&&(a, _)| comp[a] == c)
                .map(|&(a, b)| (local[a], local[b]))
                .collect();
            force_component(&sub_sizes, &sub_edges)
        })
        .collect();
    pack(&members, &parts, n)
}

/// Rows of components, tallest first, as wide as the widest component or
/// 1.6 times the side of a square of the components' total area.
fn pack(members: &[Vec<usize>], parts: &[Layout], n: usize) -> Layout {
    let dims: Vec<(f32, f32)> = parts
        .iter()
        .map(|p| (p.width - 2. * MARGIN, p.height - 2. * MARGIN))
        .collect();
    let area: f32 = dims
        .iter()
        .map(|d| (d.0 + 2. * NODE_GAP) * (d.1 + 2. * NODE_GAP))
        .sum();
    let widest = dims.iter().map(|d| d.0).fold(0., f32::max);
    let row_w = widest.max(1.6 * area.sqrt());
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by(|&a, &b| {
        dims[b]
            .1
            .partial_cmp(&dims[a].1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.cmp(&b))
    });
    let mut rects = vec![Rect::default(); n];
    let (mut x, mut y, mut row_h) = (0f32, 0f32, 0f32);
    for c in order {
        let (w, h) = dims[c];
        if x > 0. && x + w > row_w {
            x = 0.;
            y += row_h + NODE_GAP * 2.;
            row_h = 0.;
        }
        for (i, &v) in members[c].iter().enumerate() {
            let r = parts[c].rects[i];
            rects[v] = Rect {
                x: x + r.x - MARGIN,
                y: y + r.y - MARGIN,
                ..r
            };
        }
        x += w + NODE_GAP * 2.;
        row_h = row_h.max(h);
    }
    normalize(rects)
}

/// [`force`] for one connected component.
fn force_component(sizes: &[(f32, f32)], edges: &[(usize, usize)]) -> Layout {
    let n = sizes.len();
    let edges: Vec<(usize, usize)> = edges
        .iter()
        .copied()
        .filter(|&(a, b)| a < n && b < n && a != b)
        .collect();
    let radius = (IDEAL_EDGE * n as f32 / std::f32::consts::TAU).max(IDEAL_EDGE * 0.6);
    let mut pos: Vec<(f32, f32)> = (0..n)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / n as f32;
            (radius * a.cos(), radius * a.sin())
        })
        .collect();

    if n > 1 {
        for it in 0..FORCE_ITERATIONS {
            let temp = IDEAL_EDGE * 0.1 * (1. - it as f32 / FORCE_ITERATIONS as f32) + 1.;
            let mut disp = vec![(0f32, 0f32); n];
            for i in 0..n {
                for j in (i + 1)..n {
                    let (mut dx, mut dy) = (pos[i].0 - pos[j].0, pos[i].1 - pos[j].1);
                    let mut dist = (dx * dx + dy * dy).sqrt();
                    if dist < 0.01 {
                        // Coincident nodes separate along an axis fixed by index.
                        (dx, dy, dist) = (((j - i) as f32) * 0.01, 0.01, 0.02);
                    }
                    let f = IDEAL_EDGE * IDEAL_EDGE / dist;
                    let (fx, fy) = (dx / dist * f, dy / dist * f);
                    disp[i].0 += fx;
                    disp[i].1 += fy;
                    disp[j].0 -= fx;
                    disp[j].1 -= fy;
                }
            }
            for &(a, b) in &edges {
                let (dx, dy) = (pos[a].0 - pos[b].0, pos[a].1 - pos[b].1);
                let dist = (dx * dx + dy * dy).sqrt().max(0.01);
                let f = dist * dist / IDEAL_EDGE;
                let (fx, fy) = (dx / dist * f, dy / dist * f);
                disp[a].0 -= fx;
                disp[a].1 -= fy;
                disp[b].0 += fx;
                disp[b].1 += fy;
            }
            for i in 0..n {
                // A weak pull to the centre keeps separate clusters together.
                disp[i].0 -= pos[i].0 * 0.05;
                disp[i].1 -= pos[i].1 * 0.05;
                let len = (disp[i].0 * disp[i].0 + disp[i].1 * disp[i].1).sqrt();
                if len > 0. {
                    let step = len.min(temp);
                    pos[i].0 += disp[i].0 / len * step;
                    pos[i].1 += disp[i].1 / len * step;
                }
            }
        }
    }

    let mut rects: Vec<Rect> = pos
        .iter()
        .zip(sizes)
        .map(|(p, s)| Rect {
            x: p.0 * X_STRETCH - s.0 / 2.,
            y: p.1 - s.1 / 2.,
            w: s.0,
            h: s.1,
        })
        .collect();
    if !separate(&mut rects) {
        rects = grid(sizes);
    }
    normalize(rects)
}

/// Push overlapping rectangles apart along the axis of least penetration
/// until none is within [`NODE_GAP`]. Returns false when it does not settle.
fn separate(rects: &mut [Rect]) -> bool {
    for _ in 0..SEPARATION_PASSES {
        let mut moved = false;
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                if !rects[i].overlaps(&rects[j], NODE_GAP) {
                    continue;
                }
                moved = true;
                let (ci, cj) = (rects[i].center(), rects[j].center());
                let pen_x = (rects[i].w + rects[j].w) / 2. + NODE_GAP - (ci.0 - cj.0).abs();
                let pen_y = (rects[i].h + rects[j].h) / 2. + NODE_GAP - (ci.1 - cj.1).abs();
                if pen_x <= pen_y {
                    let s = if ci.0 < cj.0 || (ci.0 == cj.0 && i < j) {
                        -1.
                    } else {
                        1.
                    };
                    rects[i].x += s * pen_x / 2. + s * 0.5;
                    rects[j].x -= s * pen_x / 2. + s * 0.5;
                } else {
                    let s = if ci.1 < cj.1 || (ci.1 == cj.1 && i < j) {
                        -1.
                    } else {
                        1.
                    };
                    rects[i].y += s * pen_y / 2. + s * 0.5;
                    rects[j].y -= s * pen_y / 2. + s * 0.5;
                }
            }
        }
        if !moved {
            return true;
        }
    }
    false
}

/// Row-major grid, the fallback that cannot overlap.
fn grid(sizes: &[(f32, f32)]) -> Vec<Rect> {
    let cols = (sizes.len() as f32).sqrt().ceil().max(1.) as usize;
    let cell_w = sizes.iter().map(|s| s.0).fold(0., f32::max) + NODE_GAP * 2.;
    let cell_h = sizes.iter().map(|s| s.1).fold(0., f32::max) + NODE_GAP * 2.;
    sizes
        .iter()
        .enumerate()
        .map(|(i, s)| Rect {
            x: (i % cols) as f32 * cell_w,
            y: (i / cols) as f32 * cell_h,
            w: s.0,
            h: s.1,
        })
        .collect()
}

/// Shift so the top-left node sits at [`MARGIN`], and size the area.
fn normalize(mut rects: Vec<Rect>) -> Layout {
    let min_x = rects.iter().map(|r| r.x).fold(f32::MAX, f32::min);
    let min_y = rects.iter().map(|r| r.y).fold(f32::MAX, f32::min);
    for r in &mut rects {
        r.x += MARGIN - min_x;
        r.y += MARGIN - min_y;
    }
    let width = rects.iter().map(Rect::right).fold(0., f32::max) + MARGIN;
    let height = rects.iter().map(Rect::bottom).fold(0., f32::max) + MARGIN;
    Layout {
        rects,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(pinned: bool) -> LayeredNode {
        LayeredNode {
            w: 100.,
            h: 40.,
            pinned,
        }
    }

    fn no_overlap(rects: &[Rect]) -> bool {
        (0..rects.len()).all(|i| ((i + 1)..rects.len()).all(|j| !rects[i].overlaps(&rects[j], 0.)))
    }

    #[test]
    fn layers_follow_the_longest_path_and_ignore_back_edges() {
        // 0 → 1 → 2, 0 → 2, and 2 → 0 closes a cycle.
        let l = layers(3, &[(0, 1), (1, 2), (0, 2), (2, 0)]);
        assert_eq!(l, vec![0, 1, 2]);
    }

    #[test]
    fn layers_handle_self_loops_and_unreachable_cycles() {
        assert_eq!(layers(2, &[(0, 0)]), vec![0, 0]);
        // A pure cycle has no source: the walk still breaks it once.
        let l = layers(3, &[(0, 1), (1, 2), (2, 0)]);
        assert_eq!(l.iter().copied().max(), Some(2));
    }

    #[test]
    fn step_chain_stays_in_order_on_one_row() {
        // goal(0), steps 1..=4, attachments 5..=7 hung off steps.
        let mut nodes = vec![node(true); 5];
        nodes.extend([node(false); 3]);
        let edges = [
            (0, 1),
            (0, 2),
            (0, 3),
            (0, 4),
            (1, 2),
            (2, 3),
            (3, 4),
            (3, 5),
            (1, 6),
            (2, 7),
            (0, 5),
        ];
        let layout = layered(&nodes, &edges);
        let xs: Vec<f32> = layout.rects[..5].iter().map(|r| r.x).collect();
        assert!(xs.windows(2).all(|w| w[0] < w[1]), "{xs:?}");
        assert!(layout.rects[..5].iter().all(|r| r.y == layout.rects[0].y));
        assert!(no_overlap(&layout.rects));
    }

    #[test]
    fn an_attachment_sits_in_the_column_after_its_step() {
        let nodes = [node(true), node(true), node(true), node(false)];
        let layout = layered(&nodes, &[(0, 1), (1, 2), (1, 3)]);
        assert!(layout.rects[3].x > layout.rects[1].x);
        assert!(layout.rects[3].x <= layout.rects[2].x);
    }

    #[test]
    fn layered_is_deterministic_and_sizes_the_area() {
        let nodes: Vec<_> = (0..9).map(|i| node(i < 3)).collect();
        let edges = [
            (0, 1),
            (1, 2),
            (1, 3),
            (1, 4),
            (2, 5),
            (2, 6),
            (0, 7),
            (6, 8),
        ];
        let a = layered(&nodes, &edges);
        let b = layered(&nodes, &edges);
        assert_eq!(a, b);
        assert!(a.rects.iter().all(|r| r.right() <= a.width));
        assert!(a.rects.iter().all(|r| r.bottom() <= a.height));
        assert!(no_overlap(&a.rects));
    }

    #[test]
    fn layered_ignores_edges_to_missing_nodes_and_handles_empty_input() {
        assert_eq!(layered(&[], &[]), Layout::default());
        let l = layered(&[node(true)], &[(0, 5)]);
        assert_eq!(l.rects.len(), 1);
    }

    fn sizes(n: usize) -> Vec<(f32, f32)> {
        (0..n)
            .map(|i| if i % 3 == 0 { (120., 30.) } else { (200., 56.) })
            .collect()
    }

    #[test]
    fn force_never_overlaps_nodes_even_on_dense_cyclic_graphs() {
        for n in [1usize, 2, 5, 12, 40] {
            let edges: Vec<(usize, usize)> = (0..n)
                .flat_map(|i| [(i, (i + 1) % n), (i, (i * 7 + 3) % n)])
                .collect();
            let layout = force(&sizes(n), &edges);
            assert_eq!(layout.rects.len(), n);
            assert!(no_overlap(&layout.rects), "n = {n}");
            assert!(layout.rects.iter().all(|r| r.x >= 0. && r.y >= 0.));
            assert!(layout.rects.iter().all(|r| r.right() <= layout.width));
            assert!(layout.rects.iter().all(|r| r.bottom() <= layout.height));
        }
    }

    #[test]
    fn force_is_deterministic() {
        let edges = [(0, 1), (1, 2), (2, 0), (2, 3), (3, 4), (4, 2)];
        assert_eq!(force(&sizes(5), &edges), force(&sizes(5), &edges));
    }

    #[test]
    fn force_pulls_linked_nodes_closer_than_unlinked_ones() {
        let layout = force(&sizes(4), &[(0, 1), (2, 3)]);
        let d = |a: usize, b: usize| {
            let (p, q) = (layout.rects[a].center(), layout.rects[b].center());
            ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt()
        };
        assert!(d(0, 1) < d(0, 2));
    }

    #[test]
    fn separate_components_pack_into_a_compact_area() {
        // 12 pairs, 3 stars of 6 and one 10-node ring: 52 nodes.
        let mut edges = Vec::new();
        let mut n = 0;
        for _ in 0..12 {
            edges.push((n, n + 1));
            n += 2;
        }
        for _ in 0..3 {
            edges.extend((1..6).map(|i| (n, n + i)));
            n += 6;
        }
        edges.extend((0..10).map(|i| (n + i, n + (i + 1) % 10)));
        n += 10;
        let layout = force(&vec![(204., 56.); n], &edges);
        assert!(no_overlap(&layout.rects));
        assert!(
            layout.width < 3000. && layout.height < 2000.,
            "{}x{}",
            layout.width,
            layout.height
        );
        // Components keep their nodes together: each pair stays close.
        for p in 0..12 {
            let (a, b) = (
                layout.rects[2 * p].center(),
                layout.rects[2 * p + 1].center(),
            );
            assert!((a.0 - b.0).abs() < 600. && (a.1 - b.1).abs() < 300.);
        }
    }

    #[test]
    fn a_wide_leaf_fan_out_wraps_into_columns_of_twelve() {
        // goal → step → 82 leaves, as a run with many sub-agents.
        let mut nodes = vec![node(true), node(true)];
        nodes.extend((0..82).map(|_| node(false)));
        let mut edges = vec![(0, 1)];
        edges.extend((0..82).map(|i| (1, i + 2)));
        let layout = layered(&nodes, &edges);
        assert!(layout.height < 1200., "{}", layout.height);
        assert!(no_overlap(&layout.rects));
        let mut xs: Vec<i32> = layout.rects[2..].iter().map(|r| r.x as i32).collect();
        xs.dedup();
        xs.sort();
        xs.dedup();
        assert_eq!(xs.len(), 7, "82 leaves in columns of at most 12");
    }

    #[test]
    fn twelve_leaves_stay_in_one_column() {
        let mut nodes = vec![node(true)];
        nodes.extend((0..12).map(|_| node(false)));
        let edges: Vec<_> = (1..13).map(|i| (0, i)).collect();
        let layout = layered(&nodes, &edges);
        assert!(layout.rects[1..].iter().all(|r| r.x == layout.rects[1].x));
    }

    #[test]
    fn coincident_input_still_separates() {
        let layout = force(&[(100., 40.); 6], &[]);
        assert!(no_overlap(&layout.rects));
    }
}
