//! Frame kinds and each child frame's relation to the top document, derived
//! from the listing alone.
use super::*;
use crate::native_console::frames::{annotate_frames, frame_relation};

#[test]
fn frames_name_their_kind_and_relation_to_the_top_document() {
    for (child, top, relation) in [
        (
            "http://localhost:8001",
            "http://localhost:8001",
            "same_origin",
        ),
        (
            "http://localhost:8002",
            "http://localhost:8001",
            "same_site",
        ),
        (
            "http://127.0.0.1:8003",
            "http://localhost:8001",
            "cross_site",
        ),
        (
            "http://127.0.0.1:8003",
            "http://127.0.0.1:8001",
            "same_site",
        ),
        ("http://10.0.0.1", "http://127.0.0.1", "cross_site"),
        (
            "https://localhost:8001",
            "http://localhost:8001",
            "cross_site",
        ),
        (
            "https://assets.widget.test",
            "https://shop.example",
            "cross_site",
        ),
        (
            "https://a.example.com",
            "https://b.example.com",
            "undetermined",
        ),
        ("https://a.github.io", "https://b.github.io", "undetermined"),
        ("http://[::1]:8002", "http://[::1]:8001", "same_site"),
        ("null", "null", "undetermined"),
        ("null", "http://localhost:8001", "undetermined"),
    ] {
        assert_eq!(frame_relation(child, top), relation, "{child} in {top}");
    }
    let target = |id: &str, origin: &str, top: bool| json!({"id":id,"origin":origin,"label":"","url":"","main_frame":top});
    let mut listing = vec![
        target("1", "http://localhost:8001", true),
        target("2", "http://localhost:8002", false),
        target("3", "http://127.0.0.1:8003", false),
        target("4", "http://localhost:8001", false),
    ];
    annotate_frames(&mut listing);
    assert_eq!(listing[0]["frame"], "top");
    assert!(listing[0].get("top_relation").is_none());
    assert_eq!(
        (&listing[1]["top_relation"], &listing[1]["out_of_process"]),
        (&json!("same_site"), &Value::Null)
    );
    assert_eq!(
        (&listing[2]["top_relation"], &listing[2]["out_of_process"]),
        (&json!("cross_site"), &json!(true))
    );
    assert_eq!(
        (&listing[3]["top_relation"], &listing[3]["out_of_process"]),
        (&json!("same_origin"), &json!(false))
    );
    // Two tabs whose top documents disagree leave a child undetermined:
    // the listing has no parent link to choose between them.
    listing.push(target("5", "http://127.0.0.1:8003", true));
    annotate_frames(&mut listing);
    assert_eq!(listing[2]["top_relation"], "undetermined");
    assert_eq!(listing[2]["out_of_process"], Value::Null);
    // No top document listed: nothing to compare with.
    let mut orphan = vec![target("6", "http://127.0.0.1:8003", false)];
    annotate_frames(&mut orphan);
    assert_eq!(orphan[0]["top_relation"], "undetermined");
}
