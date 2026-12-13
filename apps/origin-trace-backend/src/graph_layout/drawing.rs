//! The layout a worker computes: each weakly connected part drawn on its
//! own, the parts packed in rows, and the check of what Triskel computed.
use super::{
    Coord, Graph, Outcome, empty, millis,
    triskel::{place, rooted, triskel},
};
use std::time::Instant;

/// Lays out each weakly connected part on its own and packs the parts in
/// rows, largest first. Under one virtual root Triskel lays many separate
/// parts out side by side in a few very wide layers; one part at a time they
/// pack into rows, and Triskel is faster, since its cost grows faster than
/// the node count.
pub(super) fn lay_out(graph: &Graph) -> Outcome {
    let started = Instant::now();
    if graph.nodes.is_empty() {
        return empty();
    }
    let parts = parts(graph);
    let drawings = parts
        .iter()
        .map(|(nodes, edges)| draw(&subgraph(graph, nodes, edges)))
        .collect::<std::result::Result<Vec<_>, _>>();
    let drawings = match drawings {
        Ok(drawings) => drawings,
        Err(reason) => return Outcome::Failed { reason },
    };
    let outcome = packed(graph, &parts, &drawings, started);
    match defect(graph, &outcome) {
        Some(reason) => Outcome::Failed { reason },
        None => outcome,
    }
}

/// One part as a graph of its own. Its nodes are in index order, so a node's
/// number in the part is its position there.
fn subgraph(graph: &Graph, nodes: &[usize], edges: &[usize]) -> Graph {
    let local = |node: u64| {
        nodes
            .binary_search(&(node as usize))
            .expect("an edge joins nodes of one part") as u64
    };
    Graph {
        nodes: nodes.iter().map(|&node| graph.nodes[node]).collect(),
        edges: edges
            .iter()
            .map(|&edge| {
                let [from, to] = graph.edges[edge];
                [local(from), local(to)]
            })
            .collect(),
    }
}

/// The parts' drawings packed in rows and rounded into one layout.
fn packed(
    graph: &Graph,
    parts: &[(Vec<usize>, Vec<usize>)],
    drawings: &[Drawing],
    started: Instant,
) -> Outcome {
    let offsets = pack(drawings);
    let mut corners = vec![[Coord(0.0); 2]; graph.nodes.len()];
    let mut routes = vec![Vec::new(); graph.edges.len()];
    let (mut width, mut height) = (0.0f64, 0.0f64);
    for (((nodes, edges), drawing), &(dx, dy)) in parts.iter().zip(drawings).zip(&offsets) {
        for (&node, &(x, y)) in nodes.iter().zip(&drawing.nodes) {
            corners[node] = [Coord::rounded(x + dx), Coord::rounded(y + dy)];
        }
        for (&edge, points) in edges.iter().zip(&drawing.edges) {
            routes[edge] = points
                .iter()
                .flat_map(|&(x, y)| [Coord::rounded(x + dx), Coord::rounded(y + dy)])
                .collect();
        }
        (width, height) = (
            width.max(dx + drawing.width),
            height.max(dy + drawing.height),
        );
    }
    Outcome::LaidOut {
        nodes: corners,
        edges: routes,
        width: Coord::rounded(width),
        height: Coord::rounded(height),
        elapsed_ms: millis(started.elapsed()),
    }
}

/// The weakly connected parts of a graph: their nodes in index order and the
/// edges between them in input order, largest part first, then by first node.
pub(super) fn parts(graph: &Graph) -> Vec<(Vec<usize>, Vec<usize>)> {
    fn find(parent: &mut [usize], mut node: usize) -> usize {
        while parent[node] != node {
            parent[node] = parent[parent[node]];
            node = parent[node];
        }
        node
    }
    let mut parent = (0..graph.nodes.len()).collect::<Vec<_>>();
    for &[from, to] in &graph.edges {
        let (a, b) = (
            find(&mut parent, from as usize),
            find(&mut parent, to as usize),
        );
        parent[a.max(b)] = a.min(b);
    }
    let mut part_of = vec![usize::MAX; graph.nodes.len()];
    let mut parts = Vec::<(Vec<usize>, Vec<usize>)>::new();
    for node in 0..graph.nodes.len() {
        let root = find(&mut parent, node);
        if part_of[root] == usize::MAX {
            part_of[root] = parts.len();
            parts.push((Vec::new(), Vec::new()));
        }
        parts[part_of[root]].0.push(node);
    }
    for (edge, &[from, _]) in graph.edges.iter().enumerate() {
        let root = find(&mut parent, from as usize);
        parts[part_of[root]].1.push(edge);
    }
    // Stable, so equal sizes keep the order of their first nodes.
    parts.sort_by_key(|(nodes, _)| std::cmp::Reverse(nodes.len()));
    parts
}

/// Space between packed parts: Triskel's own gutter between nodes.
const PART_GAP: f64 = 50.0;

/// Top-left offsets that put the parts in rows about 1.6 times as wide as
/// they are tall, never narrower than the widest part.
fn pack(drawings: &[Drawing]) -> Vec<(f64, f64)> {
    let widest = drawings
        .iter()
        .map(|drawing| drawing.width)
        .fold(0.0, f64::max);
    let area = drawings
        .iter()
        .map(|drawing| (drawing.width + PART_GAP) * (drawing.height + PART_GAP))
        .sum::<f64>();
    let limit = widest.max((area * 1.6).sqrt());
    let (mut x, mut y, mut row) = (0.0f64, 0.0f64, 0.0f64);
    drawings
        .iter()
        .map(|drawing| {
            if x > 0.0 && x + drawing.width > limit {
                (x, y, row) = (0.0, y + row + PART_GAP, 0.0);
            }
            let at = (x, y);
            x += drawing.width + PART_GAP;
            row = row.max(drawing.height);
            at
        })
        .collect()
}

/// One connected part laid out, before rounding, with its smallest x and y
/// at 0.
pub(super) struct Drawing {
    pub(super) nodes: Vec<(f64, f64)>,
    pub(super) edges: Vec<Vec<(f64, f64)>>,
    pub(super) width: f64,
    pub(super) height: f64,
}

fn draw(part: &Graph) -> std::result::Result<Drawing, String> {
    if part.edges.is_empty() {
        // A part without edges is one node; Triskel adds nothing to it.
        let [width, height] = part.nodes[0];
        return Ok(Drawing {
            nodes: vec![(0.0, 0.0)],
            edges: Vec::new(),
            width,
            height,
        });
    }
    let (sizes, endpoints) = rooted(part);
    let raw = triskel(&sizes, &endpoints)?;
    place(part, &raw).ok_or_else(|| "Triskel returned a non-finite or incomplete layout".to_owned())
}

/// How far a rounded coordinate may sit past a box it should touch.
pub(super) const SLACK: f64 = 1.0;

/// Upstream Triskel places nodes on top of each other in wide Sugiyama
/// layers, which `build.rs` fixes. The server still checks what Triskel
/// computed: a drawing the UI cannot read is reported as failed, so the
/// caller can lay that graph out another way.
fn defect(graph: &Graph, outcome: &Outcome) -> Option<String> {
    let Outcome::LaidOut { nodes, edges, .. } = outcome else {
        return None;
    };
    let span = |node: usize| {
        let ([x, y], [width, height]) = (nodes[node], graph.nodes[node]);
        (x.0, y.0, x.0 + width, y.0 + height)
    };
    // Sorted by left edge, each node is compared only with the nodes that
    // start before it ends.
    let mut order = (0..nodes.len()).collect::<Vec<_>>();
    order.sort_by(|&a, &b| span(a).0.total_cmp(&span(b).0));
    for (index, &a) in order.iter().enumerate() {
        let (_, top, right, bottom) = span(a);
        for &b in &order[index + 1..] {
            let (left, top_b, _, bottom_b) = span(b);
            if left >= right - 0.02 {
                break;
            }
            if top < bottom_b - 0.02 && top_b < bottom - 0.02 {
                return Some(format!(
                    "Triskel placed nodes {} and {} on top of each other",
                    a.min(b),
                    a.max(b)
                ));
            }
        }
    }
    let touches = |x: f64, y: f64, node: usize| {
        let (left, top, right, bottom) = span(node);
        x >= left - SLACK && x <= right + SLACK && y >= top - SLACK && y <= bottom + SLACK
    };
    for (index, (points, &[from, to])) in edges.iter().zip(&graph.edges).enumerate() {
        let ends = points.len() >= 4
            && touches(points[0].0, points[1].0, from as usize)
            && touches(
                points[points.len() - 2].0,
                points[points.len() - 1].0,
                to as usize,
            );
        if !ends {
            return Some(format!("Triskel routed edge {index} away from its nodes"));
        }
    }
    None
}
