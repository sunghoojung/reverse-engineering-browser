//! The graph layout route: ordered layouts and refused bodies.
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use std::process::Command;

#[tokio::test]
async fn graph_layout_lays_out_in_order_and_refuses_bad_bodies() {
    const ROUTE: &str = "/api/graph-layout";
    let server = Server::start_with_helper_canaries(true).await;
    let raw = |body: String| {
        server
            .client
            .post(format!("{}{ROUTE}", server.url))
            .header("content-type", "application/json")
            .body(body)
            .send()
    };
    // A diamond with a back edge, a graph past the former 2000-node limit,
    // an empty graph and a lone node, in that order.
    let diamond = json!({
        "nodes": [[120, 40], [80.5, 30], [80, 30], [120, 40]],
        "edges": [[0, 1], [0, 2], [1, 3], [2, 3], [3, 0]]
    });
    let large = json!({"nodes": vec![json!([10, 10]); 2001], "edges": []});
    let request = json!({"graphs": [
        diamond,
        large,
        {"nodes": [], "edges": []},
        {"nodes": [[64, 24]], "edges": []}
    ]});
    let bytes =
        assert_contract_response(server.action(ROUTE, request).await, "post", ROUTE, 200).await;
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["schema"], "graph-layout-v1");
    assert_eq!(
        result["engine"],
        json!({"name": "triskel", "revision": "196ba112eba992c1460af3097c038defcf7a7e45"})
    );
    let graphs = result["graphs"].as_array().unwrap();
    assert_eq!(graphs.len(), 4);
    assert_eq!(graphs[0]["status"], "laid_out", "{}", graphs[0]);
    let nodes = graphs[0]["nodes"].as_array().unwrap();
    let edges = graphs[0]["edges"].as_array().unwrap();
    assert_eq!((nodes.len(), edges.len()), (4, 5));
    // Geometry is the unit tests' (graph_layout::tests::assert_sound).
    assert_eq!(graphs[1]["status"], "laid_out", "{}", graphs[1]["status"]);
    assert_eq!(graphs[1]["nodes"].as_array().map(Vec::len), Some(2001));
    assert_eq!(
        graphs[2],
        json!({"status": "laid_out", "nodes": [], "edges": [], "width": 0, "height": 0, "elapsed_ms": 0})
    );
    assert_eq!(graphs[3]["nodes"].as_array().map(Vec::len), Some(1));

    let response = server
        .client
        .post(format!("{}{ROUTE}", server.url))
        .send()
        .await
        .unwrap();
    assert_contract_response(response, "post", ROUTE, 400).await;
    // Each body rule is the unit tests' (requests_are_validated_before_any_layout).
    let body = r#"{"graphs":[{"nodes":[[1,1]],"edges":[[0,1]]}]}"#.to_owned();
    let bytes = assert_contract_response(raw(body).await.unwrap(), "post", ROUTE, 400).await;
    let error: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("outside the graph"),
        "{error}"
    );
    assert_eq!(error["code"], "invalid_request");
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );

    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["describe", "post_graph_layout"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let description: Value = serde_json::from_slice(&output.stdout).unwrap();
    // A contained worker process, like the JavaScript formatter: listed only
    // with --allow-effects.
    assert_eq!(
        description["x-reb-execution"]["effects"],
        json!(["analysis", "process-launch"])
    );
}
