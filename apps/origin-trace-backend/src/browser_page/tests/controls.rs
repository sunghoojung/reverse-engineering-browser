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
fn fields_of_numbers_dates_and_colors_have_refs_and_values() {
    let area = (110.0, 200.0, 120.0, 20.0);
    let field = |role, name, value| Fake {
        value: Some(value),
        ..node(role, name, area)
    };
    // The parts of a date are its value, whatever the field itself still says,
    // and its button is a control.
    let parts = |parts: &[(f64, f64, &'static str)]| {
        let mut group = node("AXGroup", "", area);
        let part = |(limit, number, shown): &(f64, f64, &'static str)| Fake {
            limit: Some(*limit),
            number: Some(*number),
            shown: Some(*shown),
            ..node("AXIncrementor", "Part", area)
        };
        group.children = parts.iter().map(part).collect();
        group
    };
    let mut date = field("AXDateField", "Birthday", "1999-01-01");
    date.children = vec![
        parts(&[
            (12.0, 12.0, "12"),
            (31.0, 5.0, "05"),
            (275_760.0, 2026.0, "2026"),
        ]),
        node("AXPopUpButton", "Show date picker", area),
    ];
    // Minutes of 0 are a number, and a part that shows one digit is empty.
    let mut noon = field("AXTimeField", "Opens", "");
    noon.children = vec![parts(&[
        (12.0, 12.0, "12"),
        (59.0, 0.0, "00"),
        (2.0, 2.0, "PM"),
    ])];
    let mut partly = field("AXTimeField", "Closes", "");
    partly.children = vec![parts(&[
        (12.0, 6.0, "06"),
        (59.0, 0.0, "0"),
        (2.0, 2.0, "PM"),
    ])];
    let stepper = Fake {
        number: Some(7.0),
        ..node("AXIncrementor", "Seats", area)
    };
    let mut page = page();
    page.children = vec![
        field("AXIncrementor", "Amount", "123456789012.50"),
        stepper,
        date,
        field("AXTimeField", "Starts", "09:30"),
        noon,
        partly,
        field("AXColorWell", "Tint", "rgb 1.00000 0.00000 0.00000 1"),
    ];
    let (snapshot, _) = snapshot(page, None).unwrap();
    let read = snapshot
        .nodes
        .iter()
        .map(|node| (node.kind.role(), node.name.as_str(), node.value.as_deref()))
        .collect::<Vec<_>>();
    assert_eq!(
        read,
        [
            ("spinbutton", "Amount", Some("123456789012.50")),
            ("spinbutton", "Seats", Some("7")),
            ("datefield", "Birthday", Some("2026-12-05")),
            ("popup", "Show date picker", None),
            ("timefield", "Starts", Some("09:30")),
            ("timefield", "Opens", Some("12:00")),
            ("timefield", "Closes", Some("")),
            ("color", "Tint", Some("#ff0000")),
        ]
    );
}

#[test]
fn a_control_without_a_name_says_what_the_markup_knows_of_it() {
    let area = (110.0, 200.0, 20.0, 20.0);
    let icon = Fake {
        dom_id: Some("open-cart"),
        classes: &["btn", "icon-cart"],
        ..node("AXButton", "", area)
    };
    let mut link = node("AXLink", "", area);
    link.url = Some("https://demo.example/cart");
    link.children = vec![node("AXImage", "/img/cart.png", area)];
    let named = Fake {
        classes: &["btn"],
        ..node("AXButton", "Buy", area)
    };
    let nodes = controls(vec![icon, link, named, node("AXButton", "", area)]);
    assert_eq!(nodes[0]["dom_id"], "open-cart");
    assert_eq!(nodes[0]["dom_class"], "btn icon-cart");
    assert!(nodes[0].get("name").is_none());
    assert_eq!(nodes[1]["image"], "/img/cart.png");
    // One with a name needs no more, and of the last nothing is known.
    for node in &nodes[2..] {
        for key in ["dom_id", "dom_class", "image"] {
            assert!(node.get(key).is_none(), "{node}");
        }
    }
}

/// What a pointer that rests on something opened, and nothing the page only
/// drew again or scrolled.
#[test]
fn a_menu_that_opened_under_the_pointer_is_what_appeared() {
    let at = |y: f64| (110.0, y, 80.0, 20.0);
    let nodes = |children: Vec<Fake>, first: u64| {
        let mut page = page();
        page.children = children;
        let nodes = snapshot(page, None).unwrap().0.nodes;
        (first..).zip(nodes).collect::<Vec<_>>()
    };
    let bar = || {
        vec![
            node("AXButton", "Products", at(160.0)),
            text("Hello", at(300.0)),
        ]
    };
    let before = nodes(bar(), 1);
    assert!(appeared(&before, &before).is_empty());
    // Made anew, and the same to look at.
    assert!(appeared(&before, &nodes(bar(), 10)).is_empty());
    let mut open = bar();
    open.push(node("AXLink", "Router", at(180.0)));
    open.push(text("Two new ones", at(200.0)));
    let new = appeared(&before, &nodes(open, 1));
    assert_eq!(
        new.iter()
            .map(|(number, node)| (*number, node.kind))
            .collect::<Vec<_>>(),
        [(3, Kind::Link), (4, Kind::Text)]
    );
}

/// A page that draws a list anew every half second made every ref of it
/// useless, and the refusal named another reason.
#[test]
fn a_control_made_anew_is_found_by_its_name_and_its_neighbours() {
    let row = |name: &'static str, y: f64| {
        let area = (110.0, y, 80.0, 20.0);
        [text(name, area), node("AXButton", "Delete", area)]
    };
    let nodes = |rows: &[&'static str]| {
        let mut page = page();
        page.children = rows
            .iter()
            .enumerate()
            .flat_map(|(at, name)| row(name, 200.0 + 30.0 * at as f64))
            .collect();
        page.children
            .push(node("AXButton", "Add", (110.0, 160.0, 80.0, 20.0)));
        snapshot(page, None).unwrap().0.nodes
    };
    let old = nodes(&["One", "Two", "Three"]);
    // Drawn again as it was, and with a row before it.
    assert_eq!(again(&old, 3, &old), Some(3));
    let longer = nodes(&["Zero", "One", "Two", "Three"]);
    assert_eq!(again(&old, 3, &longer), Some(5));
    assert_eq!(longer[4].text.as_deref(), Some("Two"));
    assert_eq!(again(&old, 6, &longer), Some(8));
    // The row is gone. The button of another one is never taken for it.
    let shorter = nodes(&["One", "Three"]);
    assert_eq!(again(&old, 3, &shorter), None);
    assert_eq!(again(&old, 5, &shorter), Some(3));
    // Rows that all read alike keep their places while nothing else changed.
    let alike = nodes(&["Row", "Row", "Row"]);
    assert_eq!(again(&alike, 3, &alike), Some(3));
    assert_eq!(again(&alike, 3, &nodes(&["Row", "Row"])), None);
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
