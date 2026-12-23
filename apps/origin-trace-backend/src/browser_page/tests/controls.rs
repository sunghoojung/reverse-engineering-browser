//! What controls say of themselves: checked, selected, expanded, disabled,
//! and the options of selects and list boxes.
use super::*;

fn item(name: &'static str, selected: bool) -> Fake {
    Fake {
        value: Some(name),
        selected: Some(selected),
        ..node("AXMenuItem", "", (110.0, 220.0, 80.0, 18.0))
    }
}
fn select(expanded: bool, options: Vec<Fake>) -> Fake {
    let mut popup = node("AXPopUpButton", "Color", (110.0, 200.0, 80.0, 20.0));
    popup.value = Some("Green");
    popup.expanded = Some(expanded);
    popup.children = options;
    popup
}
/// The controls of a page, without page text, by role.
fn controls(children: Vec<Fake>) -> Vec<Value> {
    let mut page = page();
    page.children = children;
    let (snapshot, _) = snapshot(page, None).unwrap();
    let refs = (1..=snapshot.nodes.len() as u64).collect::<Vec<_>>();
    let request = PageRequest {
        snapshot_id: None,
        offset: 0,
        limit: 1000,
        page_text: false,
    };
    render_page(&snapshot, &refs, 1, &request)["nodes"]
        .as_array()
        .unwrap()
        .clone()
}
fn states(node: &Value) -> Value {
    let mut states = json!({});
    for key in ["checked", "mixed", "selected", "expanded", "disabled"] {
        if let Some(value) = node.get(key) {
            states[key] = value.clone();
        }
    }
    states
}

#[test]
fn controls_report_checked_selected_expanded_and_disabled() {
    let area = (110.0, 200.0, 20.0, 20.0);
    let checkbox = |number| Fake {
        number,
        ..node("AXCheckBox", "Box", area)
    };
    let radio = Fake {
        number: Some(1.0),
        disabled: true,
        ..node("AXRadioButton", "Radio", area)
    };
    let tab = Fake {
        subrole: Some("AXTabButton"),
        number: Some(0.0),
        selected: Some(false),
        ..node("AXRadioButton", "Tab", area)
    };
    let menu = Fake {
        expanded: Some(false),
        ..node("AXButton", "More", area)
    };
    let nodes = controls(vec![
        checkbox(Some(0.0)),
        checkbox(Some(1.0)),
        checkbox(Some(2.0)),
        checkbox(None),
        radio,
        tab,
        menu,
        node("AXButton", "Plain", area),
    ]);
    assert_eq!(
        nodes.iter().map(states).collect::<Vec<_>>(),
        [
            json!({"checked": false}),
            json!({"checked": true}),
            json!({"checked": false, "mixed": true}),
            // Unknown is said, never given as unchecked.
            json!({"checked": null}),
            json!({"checked": true, "disabled": true}),
            json!({"checked": false, "selected": false}),
            json!({"expanded": false}),
            json!({}),
        ]
    );
}

#[test]
fn the_options_of_an_open_select_and_a_list_box_have_names_and_refs() {
    // Open, with a group of options and one that cannot be chosen.
    let area = (110.0, 220.0, 80.0, 60.0);
    let mut group = node("AXGroup", "Cold", area);
    group.children = vec![Fake {
        disabled: true,
        ..item("Blue", false)
    }];
    let mut menu = node("AXMenu", "", area);
    menu.children = vec![item("Red", false), item("Green", true), group];
    let nodes = controls(vec![select(true, vec![menu])]);
    let named = nodes
        .iter()
        .map(|node| {
            (
                node["role"].as_str().unwrap(),
                node["name"].as_str(),
                states(node),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        named,
        [
            ("popup", Some("Color"), json!({"expanded": true})),
            ("menuitem", Some("Red"), json!({"selected": false})),
            ("menuitem", Some("Green"), json!({"selected": true})),
            (
                "menuitem",
                Some("Blue"),
                json!({"selected": false, "disabled": true})
            ),
        ]
    );
    // macOS draws them apart from the page, so no screenshot labels them.
    let mut page = page();
    let mut menu = node("AXMenu", "", area);
    menu.children = vec![item("Red", false)];
    page.children = vec![select(true, vec![menu]), node("AXMenuItem", "Copy", area)];
    let (snapshot, _) = snapshot(page, None).unwrap();
    assert_eq!(
        snapshot
            .nodes
            .iter()
            .map(PageNode::drawn)
            .collect::<Vec<_>>(),
        [true, false, true]
    );
    // Closed, its one child is its value and not something to click.
    let nodes = controls(vec![select(false, vec![item("Green", true)])]);
    assert_eq!(nodes.len(), 1);
    assert_eq!(states(&nodes[0]), json!({"expanded": false}));

    // A list box's options are plain text to the browser. A list of content
    // has a subrole, and its text stays text.
    let option = |name, selected| Fake {
        selected: Some(selected),
        ..text(name, area)
    };
    let mut list_box = node("AXList", "Size", area);
    list_box.children = vec![option("Small", true), option("Large", false)];
    let mut content = node("AXList", "", area);
    content.subrole = Some("AXContentList");
    content.children = vec![text("Just words", area)];
    let nodes = controls(vec![list_box, content]);
    assert_eq!(nodes.len(), 2, "{nodes:?}");
    assert_eq!(nodes[0]["role"], "option");
    assert_eq!(nodes[0]["name"], "Small");
    assert_eq!(states(&nodes[0]), json!({"selected": true}));
    assert_eq!(states(&nodes[1]), json!({"selected": false}));
}
