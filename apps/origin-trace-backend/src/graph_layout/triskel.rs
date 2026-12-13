//! The vendored Triskel engine behind its C ABI: the rooted graph it needs,
//! the call, and its raw result turned into a drawing.
use super::{Graph, drawing::Drawing};

/// Triskel's SESE analysis needs a graph it can close into one cycle: a
/// root, node 0, that reaches every node, and a path from every node to a
/// node with no out-edge, which it links back to the root. Without either it
/// throws "EMPTY BL". So node 0 is a virtual root of size 0 with an edge to
/// every node no other node enters, then to one node of each part still
/// unreached (a cycle with no entry). When some part reaches no node without
/// out-edges (a cycle with no exit, a lone self loop), one more virtual node
/// of size 0 after the real ones takes an edge from the deepest node of each
/// such part. Input node `i` is Triskel node `i + 1`; input edge `j` keeps
/// index `j`, and the virtual edges follow.
pub(super) fn rooted(graph: &Graph) -> (Vec<f32>, Vec<u32>) {
    let count = graph.nodes.len();
    let mut sizes = Vec::with_capacity(2 * (count + 2));
    sizes.extend([0.0, 0.0]);
    for &[width, height] in &graph.nodes {
        sizes.extend([width as f32, height as f32]);
    }
    let mut endpoints = Vec::with_capacity(2 * (graph.edges.len() + 2 * count));
    let mut successors = vec![Vec::new(); count];
    let mut predecessors = vec![Vec::new(); count];
    let mut entered = vec![false; count];
    for &[from, to] in &graph.edges {
        let (from, to) = (from as usize, to as usize);
        endpoints.extend([from as u32 + 1, to as u32 + 1]);
        successors[from].push(to);
        predecessors[to].push(from);
        entered[to] |= from != to;
    }
    // Marks every node `links` leads to from `start`, in discovery order.
    let walk = |links: &[Vec<usize>], start: usize, seen: &mut [bool], order: &mut Vec<usize>| {
        seen[start] = true;
        order.push(start);
        let mut stack = vec![start];
        while let Some(node) = stack.pop() {
            for &next in &links[node] {
                if !seen[next] {
                    seen[next] = true;
                    order.push(next);
                    stack.push(next);
                }
            }
        }
    };
    let mut reached = vec![false; count];
    let mut order = Vec::with_capacity(count);
    let starts = (0..count).filter(|&node| !entered[node]).chain(0..count);
    for start in starts {
        if !reached[start] {
            endpoints.extend([0, start as u32 + 1]);
            walk(&successors, start, &mut reached, &mut order);
        }
    }
    // Triskel links only nodes without any out-edge, self loops included, to
    // its own exit.
    let mut exits = vec![false; count];
    let mut ignored = Vec::new();
    for node in 0..count {
        if successors[node].is_empty() && !exits[node] {
            walk(&predecessors, node, &mut exits, &mut ignored);
        }
    }
    let sink = count as u32 + 1;
    for &node in order.iter().rev() {
        if !exits[node] {
            endpoints.extend([node as u32 + 1, sink]);
            walk(&predecessors, node, &mut exits, &mut ignored);
        }
    }
    if endpoints
        .as_chunks::<2>()
        .0
        .iter()
        .any(|pair| pair[1] == sink)
    {
        sizes.extend([0.0, 0.0]);
    }
    (sizes, endpoints)
}

#[repr(C)]
struct View {
    nodes: *const f32,
    node_count: usize,
    edge_offsets: *const usize,
    edge_count: usize,
    points: *const f32,
    point_count: usize,
    error: *const std::ffi::c_char,
}

// cpp/triskel_bridge.cpp, compiled by build.rs.
unsafe extern "C" {
    fn reb_graph_layout(
        node_count: usize,
        sizes: *const f32,
        edge_count: usize,
        endpoints: *const u32,
        view: *mut View,
    ) -> *mut std::ffi::c_void;
    fn reb_graph_layout_free(layout: *mut std::ffi::c_void);
}

/// Triskel's raw result for the rooted graph: x, y per node; edge `i` is
/// `points[2 * offsets[i]..2 * offsets[i + 1]]`.
pub(super) struct Raw {
    nodes: Vec<f32>,
    offsets: Vec<usize>,
    points: Vec<f32>,
}

pub(super) fn triskel(sizes: &[f32], endpoints: &[u32]) -> std::result::Result<Raw, String> {
    // SAFETY: an empty vector's pointer may be null; a zero-length slice
    // needs a non-null pointer, so only nonempty views are dereferenced.
    unsafe fn slice<'a, T>(pointer: *const T, length: usize) -> &'a [T] {
        if length == 0 || pointer.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(pointer, length) }
        }
    }
    let (node_count, edge_count) = (sizes.len() / 2, endpoints.len() / 2);
    let mut view = View {
        nodes: std::ptr::null(),
        node_count: 0,
        edge_offsets: std::ptr::null(),
        edge_count: 0,
        points: std::ptr::null(),
        point_count: 0,
        error: std::ptr::null(),
    };
    // SAFETY: sizes holds node_count pairs and endpoints edge_count pairs of
    // indexes below node_count; the bridge catches every C++ exception.
    let handle = unsafe {
        reb_graph_layout(
            node_count,
            sizes.as_ptr(),
            edge_count,
            endpoints.as_ptr(),
            &mut view,
        )
    };
    if handle.is_null() {
        return Err("Triskel could not allocate its result".to_owned());
    }
    // SAFETY: the view points into the live handle until it is freed below.
    let result = unsafe {
        if !view.error.is_null() {
            let reason = std::ffi::CStr::from_ptr(view.error).to_string_lossy();
            let reason = reason
                .chars()
                .filter(|character| character.is_ascii_graphic() || *character == ' ')
                .take(200)
                .collect::<String>();
            Err(format!("Triskel could not lay out this graph: {reason}"))
        } else if view.node_count != node_count || view.edge_count != edge_count {
            Err("Triskel returned an incomplete layout".to_owned())
        } else {
            let offsets = slice(view.edge_offsets, edge_count + 1).to_vec();
            let monotonic = offsets.first() == Some(&0)
                && offsets.windows(2).all(|pair| pair[0] <= pair[1])
                && offsets.last() == Some(&view.point_count);
            if monotonic {
                Ok(Raw {
                    nodes: slice(view.nodes, 2 * node_count).to_vec(),
                    offsets,
                    points: slice(view.points, 2 * view.point_count).to_vec(),
                })
            } else {
                Err("Triskel returned an inconsistent layout".to_owned())
            }
        }
    };
    // SAFETY: handle came from reb_graph_layout and is freed once.
    unsafe { reb_graph_layout_free(handle) };
    result
}

/// Drops the virtual nodes and their edges, then moves the drawing so its
/// smallest x and y are 0 (Triskel puts the first node at a negative y).
/// The extent covers the real nodes and the waypoints of the input edges.
/// Triskel returns some edges it reversed to break a cycle target first, so
/// a list whose ends sit on the wrong nodes is turned around: every edge runs
/// from its source to its target.
pub(super) fn place(graph: &Graph, raw: &Raw) -> Option<Drawing> {
    let corner = |node: usize| {
        (
            f64::from(raw.nodes[2 * (node + 1)]),
            f64::from(raw.nodes[2 * (node + 1) + 1]),
        )
    };
    let points = |edge: usize| &raw.points[2 * raw.offsets[edge]..2 * raw.offsets[edge + 1]];
    let (mut low_x, mut low_y) = (f64::INFINITY, f64::INFINITY);
    let (mut high_x, mut high_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (node, &[width, height]) in graph.nodes.iter().enumerate() {
        let (x, y) = corner(node);
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        (low_x, low_y) = (low_x.min(x), low_y.min(y));
        (high_x, high_y) = (high_x.max(x + width), high_y.max(y + height));
    }
    for edge in 0..graph.edges.len() {
        for &[x, y] in points(edge).as_chunks::<2>().0 {
            let (x, y) = (f64::from(x), f64::from(y));
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            (low_x, low_y) = (low_x.min(x), low_y.min(y));
            (high_x, high_y) = (high_x.max(x), high_y.max(y));
        }
    }
    // Manhattan distance from a point to a node's box, 0 on or inside it.
    let away = |point: &[f32; 2], node: usize| {
        let ((x, y), [width, height]) = (corner(node), graph.nodes[node]);
        let (px, py) = (f64::from(point[0]), f64::from(point[1]));
        (x - px).max(px - x - width).max(0.0) + (y - py).max(py - y - height).max(0.0)
    };
    let edges = graph
        .edges
        .iter()
        .enumerate()
        .map(|(edge, &[from, to])| {
            let (from, to) = (from as usize, to as usize);
            let mut pairs = points(edge).as_chunks::<2>().0.to_vec();
            if let (Some(first), Some(last)) = (pairs.first(), pairs.last())
                && away(first, to) + away(last, from) < away(first, from) + away(last, to)
            {
                pairs.reverse();
            }
            pairs
                .into_iter()
                .map(|point| (f64::from(point[0]) - low_x, f64::from(point[1]) - low_y))
                .collect()
        })
        .collect();
    Some(Drawing {
        nodes: (0..graph.nodes.len())
            .map(|node| {
                let (x, y) = corner(node);
                (x - low_x, y - low_y)
            })
            .collect(),
        edges,
        width: high_x - low_x,
        height: high_y - low_y,
    })
}
