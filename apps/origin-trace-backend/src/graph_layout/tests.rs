//! Layouts of awkward and random graphs checked against every invariant the
//! UI relies on, worker faults and cancellation, and request validation.
use super::*;
use super::{
    drawing::{SLACK, parts},
    triskel::rooted,
};
use std::sync::atomic::Ordering::Relaxed;

pub(super) const FAULT_VARIABLE: &str = "REB_GRAPH_LAYOUT_TEST_FAULT";

thread_local! {
    /// The fault the workers a test starts on this thread inject.
    pub(super) static FAULT: std::cell::Cell<Option<&'static str>> =
        const { std::cell::Cell::new(None) };
    /// The process id of the last worker a test on this thread started.
    pub(super) static WORKER: std::cell::Cell<Option<u32>> =
        const { std::cell::Cell::new(None) };
}

/// Test-only faults in the re-executed worker, after the first graph's
/// reply so a test sees both a kept result and the missing ones.
pub(super) fn fault() {
    static GRAPHS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    if GRAPHS.fetch_add(1, Relaxed) == 0 {
        return;
    }
    match std::env::var(FAULT_VARIABLE).as_deref() {
        Ok("hang") => std::thread::sleep(Duration::from_secs(600)),
        // SAFETY: abort ends the worker with SIGABRT, as a C++ crash would.
        Ok("crash") => unsafe { libc::abort() },
        Ok("memory") => {
            MEMORY.store(0, Relaxed);
            std::thread::sleep(Duration::from_secs(600));
        }
        _ => (),
    }
}

fn graph(nodes: &[[f64; 2]], edges: &[[u64; 2]]) -> Graph {
    Graph {
        nodes: nodes.to_vec(),
        edges: edges.to_vec(),
    }
}

fn sized(count: usize) -> Vec<[f64; 2]> {
    (0..count)
        .map(|node| {
            [
                80.0 + (node % 5) as f64 * 30.0,
                24.0 + (node % 3) as f64 * 16.0,
            ]
        })
        .collect()
}

/// A tree with some back and cross edges, the shape of the measured graphs.
fn tree(count: usize) -> Graph {
    let mut edges = (1..count as u64)
        .map(|node| [(node - 1) / 2, node])
        .collect::<Vec<_>>();
    edges.extend((7..count as u64).step_by(7).map(|node| [node, node / 3]));
    Graph {
        nodes: sized(count),
        edges,
    }
}

fn touches(point: (f64, f64), corner: [Coord; 2], size: [f64; 2]) -> bool {
    point.0 >= corner[0].0 - SLACK
        && point.0 <= corner[0].0 + size[0] + SLACK
        && point.1 >= corner[1].0 - SLACK
        && point.1 <= corner[1].0 + size[1] + SLACK
}

/// Whether the segment from `a` to `b` runs more than SLACK inside the
/// box at `corner` (Liang-Barsky clipping).
fn crosses(a: (f64, f64), b: (f64, f64), corner: [Coord; 2], size: [f64; 2]) -> bool {
    let (low_x, low_y) = (corner[0].0 + SLACK, corner[1].0 + SLACK);
    let (high_x, high_y) = (corner[0].0 + size[0] - SLACK, corner[1].0 + size[1] - SLACK);
    if low_x >= high_x || low_y >= high_y {
        return false;
    }
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut enter, mut leave) = (0.0f64, 1.0f64);
    for (toward, room) in [
        (-dx, a.0 - low_x),
        (dx, high_x - a.0),
        (-dy, a.1 - low_y),
        (dy, high_y - a.1),
    ] {
        if toward == 0.0 {
            if room <= 0.0 {
                return false;
            }
        } else if toward < 0.0 {
            enter = enter.max(room / toward);
        } else {
            leave = leave.min(room / toward);
        }
    }
    enter < leave
}

/// Every invariant the UI relies on.
fn assert_sound(graph: &Graph, outcome: &Outcome, label: &str) {
    let Outcome::LaidOut {
        nodes,
        edges,
        width,
        height,
        ..
    } = outcome
    else {
        panic!("{label}: {outcome:?}");
    };
    assert_eq!(
        nodes.len(),
        graph.nodes.len(),
        "{label}: the root never shows"
    );
    assert_eq!(edges.len(), graph.edges.len(), "{label}: nor do its edges");
    for value in nodes.iter().flatten().chain(edges.iter().flatten()) {
        assert!(value.0.is_finite() && value.0 >= 0.0, "{label}: {value:?}");
        assert_eq!(value.0, Coord::rounded(value.0).0, "{label}: 2 decimals");
    }
    for (node, (corner, size)) in nodes.iter().zip(&graph.nodes).enumerate() {
        assert!(
            corner[0].0 + size[0] <= width.0 + 0.02 && corner[1].0 + size[1] <= height.0 + 0.02,
            "{label}: node {node} lies outside {width:?} x {height:?}"
        );
        for (other, (corner2, size2)) in nodes.iter().zip(&graph.nodes).enumerate().skip(node + 1) {
            let apart = corner[0].0 + size[0] <= corner2[0].0 + 0.02
                || corner2[0].0 + size2[0] <= corner[0].0 + 0.02
                || corner[1].0 + size[1] <= corner2[1].0 + 0.02
                || corner2[1].0 + size2[1] <= corner[1].0 + 0.02;
            assert!(apart, "{label}: nodes {node} and {other} overlap");
        }
    }
    // The drawing, waypoints included, starts at 0, 0.
    for axis in 0..2 {
        let low = nodes
            .iter()
            .map(|corner| corner[axis].0)
            .chain(
                edges
                    .iter()
                    .flat_map(|points| points.iter().skip(axis).step_by(2).map(|value| value.0)),
            )
            .fold(f64::INFINITY, f64::min);
        assert!(
            nodes.is_empty() || low == 0.0,
            "{label}: axis {axis} starts at {low}"
        );
    }
    for (edge, (points, &[from, to])) in edges.iter().zip(&graph.edges).enumerate() {
        assert!(
            points.len() >= 4 && points.len() % 2 == 0,
            "{label}: edge {edge} {points:?}"
        );
        let first = (points[0].0, points[1].0);
        let last = (points[points.len() - 2].0, points[points.len() - 1].0);
        let (from, to) = (from as usize, to as usize);
        assert!(
            touches(first, nodes[from], graph.nodes[from]),
            "{label}: edge {edge} starts at {first:?}, away from node {from} at {:?}",
            nodes[from]
        );
        assert!(
            touches(last, nodes[to], graph.nodes[to]),
            "{label}: edge {edge} ends at {last:?}, away from node {to} at {:?}",
            nodes[to]
        );
        let points = points
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| (x.0, y.0))
            .collect::<Vec<_>>();
        for segment in points.windows(2) {
            for (node, (&corner, &size)) in nodes.iter().zip(&graph.nodes).enumerate() {
                assert!(
                    !crosses(segment[0], segment[1], corner, size),
                    "{label}: edge {edge} runs through node {node} at {corner:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn shapes_lay_out_without_overlap_or_the_virtual_root() {
    let shapes = [
        (
            "diamond",
            graph(&sized(4), &[[0, 1], [0, 2], [1, 3], [2, 3]]),
        ),
        ("two roots", graph(&sized(3), &[[0, 2], [1, 2]])),
        (
            "cycle with no entry",
            graph(&sized(3), &[[0, 1], [1, 2], [2, 0]]),
        ),
        ("self loop", graph(&sized(2), &[[0, 1], [1, 1]])),
        ("lone self loop", graph(&sized(1), &[[0, 0]])),
        (
            "duplicate edges",
            graph(&sized(3), &[[0, 1], [0, 1], [1, 2], [1, 2]]),
        ),
        (
            "two components",
            graph(&sized(5), &[[0, 1], [2, 3], [3, 4], [4, 2]]),
        ),
        ("tree with back edges", tree(60)),
        ("empty", graph(&[], &[])),
        ("single node", graph(&[[120.0, 40.0]], &[])),
    ];
    let graphs = shapes.iter().map(|(_, shape)| shape.clone()).collect();
    let outcomes = lay_out_all(graphs).await;
    for ((label, shape), outcome) in shapes.iter().zip(&outcomes) {
        assert_sound(shape, outcome, label);
    }
    let Outcome::LaidOut {
        nodes,
        width,
        height,
        ..
    } = &outcomes[9]
    else {
        unreachable!()
    };
    // Only the real node sets the origin and the extent.
    assert_eq!(nodes, &vec![[Coord(0.0), Coord(0.0)]]);
    assert_eq!((width.0, height.0), (120.0, 40.0));
    let Outcome::LaidOut { width, height, .. } = &outcomes[8] else {
        unreachable!()
    };
    assert_eq!((width.0, height.0), (0.0, 0.0));
}

#[tokio::test]
async fn separate_parts_are_packed_in_rows_without_overlap() {
    // 90 small trees and isolated nodes, the shape of a sparse flow
    // graph; one virtual root over all of them made Triskel overlap nodes.
    let mut edges = Vec::new();
    let mut start = 0u64;
    for part in 0..90u64 {
        let size = 1 + part % 5;
        edges.extend((start + 1..start + size).map(|node| [start + (node - start - 1) / 2, node]));
        start += size;
    }
    let forest = graph(&sized(start as usize), &edges);
    let parts = parts(&forest);
    assert_eq!(parts.len(), 90);
    assert_eq!(parts[0].0.len(), 5, "largest part first");
    let outcomes = lay_out_all(vec![forest.clone()]).await;
    assert_sound(&forest, &outcomes[0], "forest");
    let Outcome::LaidOut { width, height, .. } = &outcomes[0] else {
        unreachable!()
    };
    assert!(
        width.0 < 4.0 * height.0 && height.0 < 4.0 * width.0,
        "{width:?} x {height:?}"
    );
}

/// Past the former 2,000-node, 8,000-edge and 8,000-nodes-per-request
/// limits: every graph is laid out.
#[tokio::test]
async fn graphs_of_any_size_are_laid_out() {
    let graphs = vec![
        graph(&sized(8_001), &[]),
        graph(&sized(2), &vec![[0, 1]; 8_001]),
    ];
    let outcomes = lay_out_all(graphs.clone()).await;
    for (index, (graph, outcome)) in graphs.iter().zip(&outcomes).enumerate() {
        assert_sound(graph, outcome, &format!("large graph {index}"));
    }
}

#[tokio::test]
async fn a_stopped_graph_costs_only_itself() {
    let small = || graph(&sized(3), &[[0, 1], [1, 2]]);
    for (fault, words) in [
        ("crash", "signal 6 while laying out this graph"),
        ("memory", "2 GiB memory limit on this graph"),
    ] {
        FAULT.set(Some(fault));
        let outcomes = lay_out_all(vec![small(), small(), small()]).await;
        assert_sound(&small(), &outcomes[0], fault);
        let Outcome::Failed { reason } = &outcomes[1] else {
            panic!("{fault}: {:?}", outcomes[1]);
        };
        assert!(reason.contains(words), "{fault}: {reason}");
        // A new worker lays out the graphs after the stopped one.
        assert_sound(&small(), &outcomes[2], fault);
    }
}

/// A small connected graph on which upstream Triskel never returns: two
/// entries meet at 3, and the SESE pass roots the region {0, 4, 5, 6} at
/// its exit node 0, so cycle removal misses the loop 6 -> 4 -> 5 -> 6 and
/// layer assignment spins. `build.rs` makes that pass fail (see
/// vendor/README.md), and the graph after it is laid out.
#[tokio::test]
async fn a_graph_triskel_would_never_finish_fails_alone() {
    let looping = graph(
        &sized(7),
        &[[0, 3], [6, 0], [4, 5], [2, 6], [6, 4], [5, 6], [1, 3]],
    );
    let diamond = graph(&sized(4), &[[0, 1], [0, 2], [1, 3], [2, 3]]);
    let started = Instant::now();
    let outcomes = lay_out_all(vec![looping, diamond.clone()]).await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    let Outcome::Failed { reason } = &outcomes[0] else {
        panic!("{:?}", outcomes[0]);
    };
    assert!(reason.contains("met a loop"), "{reason}");
    assert_sound(&diamond, &outcomes[1], "after a looping graph");
}

/// A part of one 10,000-node flow graph realm, reduced until no node or
/// edge can go, with every card 184 by 84. One Sugiyama layer holds 24
/// entries, cards and edge waypoints, and with upstream Triskel's
/// unstable priority sort (see `build.rs`) cards 8 and 37 of it overlap.
#[tokio::test]
async fn a_wide_layer_lays_out_without_overlap() {
    // Edge `i` runs from `edges[2 * i]` to `edges[2 * i + 1]`.
    let edges: [u64; 112] = [
        0, 1, 1, 2, 3, 4, 4, 5, 5, 6, 7, 8, 8, 9, 9, 10, 11, 12, 12, 13, 17, 21, 21, 22, 22, 23,
        23, 19, 19, 24, 28, 19, 9, 20, 34, 35, 35, 20, 36, 37, 36, 15, 28, 38, 38, 13, 30, 19, 40,
        41, 41, 0, 42, 15, 33, 43, 43, 16, 7, 19, 40, 8, 9, 16, 26, 17, 29, 24, 14, 15, 25, 15, 36,
        31, 31, 44, 44, 45, 46, 47, 47, 19, 32, 5, 37, 48, 48, 49, 50, 49, 39, 9, 9, 6, 26, 51, 51,
        52, 52, 18, 27, 13, 21, 15, 52, 53, 7, 11, 35, 5, 41, 0,
    ];
    let wide = graph(&[[184.0, 84.0]; 54], edges.as_chunks::<2>().0);
    let outcomes = lay_out_all(vec![wide.clone()]).await;
    assert_sound(&wide, &outcomes[0], "a layer of 24 entries");
}

/// A request has no deadline: the client that goes away drops its
/// future, and that stops the worker laying out its graphs.
#[tokio::test]
async fn a_dropped_request_stops_its_worker() {
    FAULT.set(Some("hang"));
    WORKER.set(None);
    let small = || graph(&sized(3), &[[0, 1], [1, 2]]);
    // The worker hangs after the first reply. Another test may hold both
    // worker slots for a while, so wait for this request's worker, see
    // that the request is still waiting, then drop it.
    let mut layout = Box::pin(lay_out_all(vec![small(), small()]));
    let waited = Instant::now();
    let pid = loop {
        if let Ok(outcomes) = tokio::time::timeout(Duration::from_millis(20), &mut layout).await {
            panic!("the layout finished: {outcomes:?}");
        }
        if let Some(pid) = WORKER.get() {
            break pid;
        }
        assert!(
            waited.elapsed() < Duration::from_secs(60),
            "no worker started"
        );
    };
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut layout)
            .await
            .is_err()
    );
    drop(layout);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&state.stdout);
        if state.trim().is_empty() || state.trim_start().starts_with('Z') {
            break;
        }
        assert!(Instant::now() < deadline, "worker {pid} survived: {state}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_third_request_waits_for_a_worker_slot() {
    let small = || vec![graph(&sized(3), &[[0, 1], [1, 2]])];
    let (first, second, third) = tokio::join!(
        lay_out_all(small()),
        lay_out_all(small()),
        lay_out_all(small())
    );
    for outcomes in [first, second, third] {
        assert_sound(&graph(&sized(3), &[[0, 1], [1, 2]]), &outcomes[0], "queued");
    }
}

/// Seeded random graphs, most without CFG structure: every layout that
/// comes back keeps every invariant, and the rest say why they did not.
#[tokio::test]
async fn random_graphs_never_return_an_unsound_layout() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move |bound: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % bound
    };
    let graphs = (0..64)
        .map(|_| {
            let count = 1 + next(60);
            let edges = (0..count * (1 + next(3)) / 2)
                .map(|_| [next(count), next(count)])
                .collect::<Vec<_>>();
            graph(&sized(count as usize), &edges)
        })
        .collect::<Vec<_>>();
    let outcomes = lay_out_all(graphs.clone()).await;
    let mut laid_out = 0;
    for (index, (graph, outcome)) in graphs.iter().zip(&outcomes).enumerate() {
        match outcome {
            Outcome::LaidOut { .. } => {
                assert_sound(graph, outcome, &format!("random graph {index}"));
                laid_out += 1;
            }
            Outcome::Failed { reason } => {
                assert!(reason.contains("Triskel"), "{reason}");
            }
        }
    }
    assert!(laid_out >= 60, "{laid_out} of 64 laid out");
}

#[test]
fn requests_are_validated_before_any_layout() {
    let bad = |body: &str| parse(body.as_bytes()).err().map(|error| error.message);
    assert!(bad(r#"{"graphs":[{"nodes":[[1,2]],"edges":[]}]}"#).is_none());
    for (body, words) in [
        ("{", "malformed JSON"),
        ("[]", "must be"),
        (r#"{"graphs":[],"extra":1}"#, "must be"),
        (r#"{"graphs":[{"nodes":[[1]],"edges":[]}]}"#, "must be"),
        (
            r#"{"graphs":[{"nodes":[[1,2]],"edges":[[0,0.5]]}]}"#,
            "must be",
        ),
        (
            r#"{"graphs":[{"nodes":[[1,2]],"edges":[[0,-1]]}]}"#,
            "must be",
        ),
        (
            r#"{"graphs":[{"nodes":[[1,2]],"edges":[[0,1]]}]}"#,
            "edge 0 names a node outside",
        ),
        (
            r#"{"graphs":[{"nodes":[[0,2]],"edges":[]}]}"#,
            "node 0 needs",
        ),
        (
            r#"{"graphs":[{"nodes":[[-3,2]],"edges":[]}]}"#,
            "node 0 needs",
        ),
        (
            r#"{"graphs":[{"nodes":[[1,100001]],"edges":[]}]}"#,
            "node 0 needs",
        ),
        (
            r#"{"graphs":[{"nodes":[[1,NaN]],"edges":[]}]}"#,
            "malformed JSON",
        ),
        (
            r#"{"graphs":[{"nodes":[[1,1e999]],"edges":[]}]}"#,
            "malformed JSON",
        ),
    ] {
        let message = bad(body).unwrap_or_else(|| panic!("{body} was accepted"));
        assert!(message.contains(words), "{body}: {message}");
    }
    let graphs = |count: usize, nodes: usize| {
        let one = json(nodes);
        format!("{{\"graphs\":[{}]}}", vec![one; count].join(","))
    };
    fn json(nodes: usize) -> String {
        format!(
            "{{\"nodes\":[{}],\"edges\":[]}}",
            vec!["[1,1]"; nodes].join(",")
        )
    }
    // No count limit: past the former 64 graphs and 8,000 nodes in all.
    assert!(bad(&graphs(65, 1)).is_none());
    assert!(bad(&graphs(5, 2_001)).is_none());
}

#[test]
fn the_virtual_root_and_exit_close_every_part_once() {
    // 0 -> 1, a cycle 2 -> 3 -> 2 with no entry or exit, 4 entered and
    // left only by itself.
    let (sizes, endpoints) = rooted(&graph(&sized(5), &[[0, 1], [2, 3], [3, 2], [4, 4]]));
    assert_eq!(&sizes[..2], &[0.0, 0.0]);
    assert_eq!(sizes.len(), 14);
    assert_eq!(&sizes[12..], &[0.0, 0.0]);
    let virtual_edges = endpoints[8..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[from, to]| (from, to))
        .collect::<Vec<_>>();
    // The root enters 0, 4 and the cycle; the cycle's deepest node and 4
    // leave to the exit, node 6. 0 -> 1 already ends at a node with no
    // out-edge.
    assert_eq!(virtual_edges, vec![(0, 1), (0, 5), (0, 3), (4, 6), (5, 6)]);
    let (sizes, endpoints) = rooted(&graph(&sized(3), &[[0, 1], [1, 2]]));
    assert_eq!(sizes.len(), 8, "no exit node when every part has one");
    assert_eq!(&endpoints[4..], &[0, 1]);
}

#[test]
fn the_crossing_check_sees_an_edge_through_a_box() {
    let (corner, size) = ([Coord(10.0), Coord(10.0)], [20.0, 20.0]);
    assert!(crosses((20.0, 0.0), (20.0, 40.0), corner, size));
    assert!(crosses((0.0, 20.0), (40.0, 20.0), corner, size));
    assert!(
        !crosses((20.0, 0.0), (20.0, 10.0), corner, size),
        "ends on it"
    );
    assert!(
        !crosses((10.0, 0.0), (10.0, 40.0), corner, size),
        "runs along it"
    );
    assert!(!crosses((0.0, 0.0), (5.0, 40.0), corner, size), "passes by");
}

#[test]
fn coordinates_round_to_two_decimals_without_negative_zero() {
    assert_eq!(
        serde_json::to_string(&Coord::rounded(12.345_6)).unwrap(),
        "12.35"
    );
    assert_eq!(serde_json::to_string(&Coord::rounded(40.0)).unwrap(), "40");
    assert_eq!(serde_json::to_string(&Coord::rounded(-0.001)).unwrap(), "0");
    assert_eq!(
        serde_json::to_string(&Coord::rounded(0.1 + 0.2)).unwrap(),
        "0.3"
    );
}
