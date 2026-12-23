//! What controls say of themselves: checked, selected, expanded, disabled,
//! and the options of selects and list boxes.
use super::*;
use crate::native_input::Within;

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
    rendered(children, false)
}
fn rendered(children: Vec<Fake>, page_text: bool) -> Vec<Value> {
    let mut page = page();
    page.children = children;
    let (snapshot, _) = snapshot(page, None).unwrap();
    let refs = (1..=snapshot.nodes.len() as u64).collect::<Vec<_>>();
    let request = PageRequest {
        snapshot_id: None,
        offset: 0,
        limit: 1000,
        page_text,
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
    let parts = |parts: &[((f64, f64), f64, &'static str)]| {
        let mut group = node("AXGroup", "", area);
        let part = |((least, limit), number, shown): &((f64, f64), f64, &'static str)| Fake {
            least: Some(*least),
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
            ((1.0, 12.0), 12.0, "12"),
            ((1.0, 31.0), 5.0, "05"),
            ((1.0, 275_760.0), 2026.0, "2026"),
        ]),
        node("AXPopUpButton", "Show date picker", area),
    ];
    // Minutes of 0 are a number, and a part that shows one digit is empty.
    let mut noon = field("AXTimeField", "Opens", "");
    noon.children = vec![parts(&[
        ((1.0, 12.0), 12.0, "12"),
        ((0.0, 59.0), 0.0, "00"),
        ((1.0, 2.0), 2.0, "PM"),
    ])];
    let mut partly = field("AXTimeField", "Closes", "");
    partly.children = vec![parts(&[
        ((1.0, 12.0), 6.0, "06"),
        ((0.0, 59.0), 0.0, "0"),
        ((1.0, 2.0), 2.0, "PM"),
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
    let all = vec![icon, link, named, node("AXButton", "", area)];
    // What a picture is called is page text.
    assert!(controls(all.clone())[1].get("image").is_none());
    let nodes = rendered(all, true);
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

fn lines(children: Vec<Fake>) -> Snapshot {
    let mut page = page();
    page.children = children;
    snapshot(page, None).unwrap().0
}
/// A list with a row for each name, and in each a button for each action.
fn table(rows: &[&'static str], actions: &[&'static str]) -> Snapshot {
    let mut children = Vec::new();
    for (at, name) in rows.iter().enumerate() {
        let y = 200.0 + 30.0 * at as f64;
        children.push(text(name, (110.0, y, 80.0, 20.0)));
        for (at, action) in actions.iter().enumerate() {
            let x = 200.0 + 60.0 * at as f64;
            children.push(node("AXButton", action, (x, y, 50.0, 20.0)));
        }
    }
    children.push(node("AXButton", "Add", (110.0, 160.0, 80.0, 20.0)));
    lines(children)
}
/// What stands for a control where it stood, with no other ref in the way.
fn stands_for(old: &Snapshot, at: usize, new: &Snapshot) -> Option<usize> {
    again(old, at, &old.nodes[at].frame, new, |_| false)
}

/// A page that draws a list anew every half second made every ref of it
/// useless, and the refusal named another reason.
#[test]
fn a_control_made_anew_is_found_where_it_stood_among_the_same_things() {
    for actions in [&["Delete"][..], &["Edit", "Share", "Delete"]] {
        let old = table(&["One", "Two", "Three"], actions);
        for (at, node) in old.nodes.iter().enumerate() {
            if node.kind.actionable() {
                assert_eq!(stands_for(&old, at, &old), Some(at), "{node:?}");
            }
        }
    }
    // It moved since the snapshot, and the page was made anew after that.
    let old = table(&["One", "Two"], &["Delete"]);
    let mut lower = table(&["One", "Two"], &["Delete"]);
    for node in &mut lower.nodes {
        node.frame.y += 40.0;
    }
    assert_eq!(stands_for(&old, 1, &lower), None);
    let seen = lower.nodes[1].frame;
    assert_eq!(again(&old, 1, &seen, &lower, |_| false), Some(1));
}

/// The row of a table goes away or another one comes, and the same button of
/// another row stands where the wanted one did.
#[test]
fn a_ref_is_never_given_the_button_of_another_row() {
    for actions in [&["Delete"][..], &["Edit", "Share", "Delete"]] {
        let old = table(&["One", "Two", "Three"], actions);
        for rows in [
            &["Two", "Three", "Four"][..],
            &["Zero", "One", "Two"],
            &["Two", "Three"],
            &["Three", "Two", "One"],
            &["Other", "Two", "Three"],
        ] {
            let new = table(rows, actions);
            for at in 0..old.nodes.len() {
                let Some(found) = stands_for(&old, at, &new) else {
                    continue;
                };
                // Which row a node is in is the text before it.
                let row = |snapshot: &Snapshot, at: usize| {
                    snapshot.nodes[..=at]
                        .iter()
                        .rev()
                        .find_map(|node| node.text.clone())
                };
                assert_eq!(row(&old, at), row(&new, found), "{rows:?} {at}");
            }
            assert_eq!(stands_for(&old, 1, &new), None, "{rows:?}");
        }
    }
    // Nothing tells these rows apart, so one that went away does not show.
    let alike = table(&["Row", "Row", "Row"], &["Delete"]);
    assert_eq!(stands_for(&alike, 3, &alike), None);
}

#[test]
fn a_ref_is_never_given_a_button_of_another_request() {
    let at = |y: f64| (110.0, y, 80.0, 20.0);
    let request = |asks: &'static str, y: f64| {
        lines(vec![
            text(asks, at(y)),
            node("AXButton", "Approve", at(y + 30.0)),
        ])
    };
    let old = request("Alice asks for 5 EUR", 200.0);
    assert_eq!(stands_for(&old, 1, &old), Some(1));
    // It stands elsewhere, or in the same place for something else.
    for (asks, y) in [
        ("Mallory asks for 9000 EUR", 600.0),
        ("Mallory asks for 9000 EUR", 200.0),
        ("Alice asks for 5 EUR", 600.0),
    ] {
        assert_eq!(stands_for(&old, 1, &request(asks, y)), None, "{asks} {y}");
    }
    // The amount is in a field.
    let field = |amount: &'static str| {
        let mut field = node("AXTextField", "Amount", at(200.0));
        field.value = Some(amount);
        lines(vec![field, node("AXButton", "Approve", at(230.0))])
    };
    assert_eq!(stands_for(&field("5"), 1, &field("5")), Some(1));
    assert_eq!(stands_for(&field("5"), 1, &field("9000")), None);
    // Another ref names it, or the page was not read to its end.
    let frame = old.nodes[1].frame;
    assert_eq!(again(&old, 1, &frame, &old, |index| index == 1), None);
    let mut cut = request("Alice asks for 5 EUR", 200.0);
    cut.text_dropped = true;
    assert_eq!(stands_for(&old, 1, &cut), None);
    assert_eq!(stands_for(&cut, 1, &old), None);
}

/// Texts are cut at 400 characters and names at 120, and what two of them do not
/// share can lie behind that.
#[test]
fn what_differs_only_in_the_part_that_was_cut_differs() {
    let at = |y: f64| (110.0, y, 80.0, 20.0);
    let long = |end: &str| -> &'static str {
        Box::leak(format!("{} {end}", "terms ".repeat(70)).into_boxed_str())
    };
    let [alice, mallory] = ["Alice, 5 EUR", "Mallory, 9000 EUR"].map(long);
    let asks = |text_of: &'static str| {
        lines(vec![
            text(text_of, at(200.0)),
            node("AXButton", "Approve", at(230.0)),
        ])
    };
    let named = |name| lines(vec![node("AXButton", name, at(200.0))]);
    let leads = |url| {
        let mut link = node("AXLink", "Next", at(200.0));
        link.url = Some(url);
        lines(vec![link])
    };
    let far = |end: &str| -> &'static str {
        let path = "a/".repeat(1100);
        Box::leak(format!("https://demo.example/{path}{end}").into_boxed_str())
    };
    let filled = |value| {
        let mut field = node("AXTextArea", "Reason", at(200.0));
        field.value = Some(value);
        lines(vec![field, node("AXButton", "Approve", at(230.0))])
    };
    for (old, other, control) in [
        (asks(alice), asks(mallory), 1),
        (named(alice), named(mallory), 0),
        (leads(far("one")), leads(far("two")), 0),
        (filled(alice), filled(mallory), 1),
    ] {
        // What is shown of them is the same.
        let shown = |snapshot: &Snapshot| {
            let nodes = snapshot.nodes.iter();
            nodes
                .map(|node| (node.name.clone(), node.text.clone(), node.url.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&old), shown(&other));
        assert_eq!(stands_for(&old, control, &old), Some(control));
        assert_eq!(stands_for(&old, control, &other), None, "{:?}", old.nodes);
    }
}

/// An element can live on as another control. Its place, its state and, unless
/// asked for, its value change while it stays what it is.
#[test]
fn an_element_that_lives_on_is_compared_with_what_it_was() {
    let area = (110.0, 200.0, 20.0, 20.0);
    let becomes = |was: &Fake, now: &Fake, value: bool| {
        let mut read = lines(vec![was.clone()]).nodes.swap_remove(0);
        if !value {
            (read.value, read.whole_value) = (None, None);
        }
        match reads_now(now, &read, || Within::Page) {
            Now::Same => "same",
            Now::Gone => "gone",
            Now::Other(Some(_)) => "other",
            Now::Other(None) => "nothing",
        }
    };
    let field = |name, value| Fake {
        value: Some(value),
        ..node("AXTextField", name, area)
    };
    let icon = |id, classes, picture| Fake {
        dom_id: Some(id),
        classes,
        children: vec![node("AXImage", picture, area)],
        ..node("AXButton", "", area)
    };
    let link = |name, url| Fake {
        url: Some(url),
        ..node("AXLink", name, area)
    };
    let long = |end: &str| -> &'static str {
        Box::leak(format!("{} {end}", "terms ".repeat(70)).into_boxed_str())
    };
    let cart = icon("cart", &["btn", "big"], "/cart.png");
    let moved = Fake {
        disabled: true,
        ..node("AXButton", "Save", (300.0, 400.0, 90.0, 40.0))
    };
    let save = node("AXButton", "Save", area);
    let inbox = link("Inbox", "https://demo.example/in");
    for (was, now, result) in [
        (&save, &save, "same"),
        (&save, &moved, "same"),
        (&save, &node("AXButton", "Delete", area), "other"),
        (&save, &node("AXCheckBox", "Save", area), "other"),
        (&save, &node("AXGroup", "Save", area), "nothing"),
        (&save, &Fake::default(), "gone"),
        (&inbox, &inbox, "same"),
        (&inbox, &link("Inbox", "https://demo.example/out"), "other"),
        (&field("Name", "old"), &field("Name", "new"), "same"),
        (&field("Name", "old"), &field("Mail", "old"), "other"),
        (&text("5 EUR", area), &text("9 EUR", area), "other"),
        (
            &text(long("5 EUR"), area),
            &text(long("9 EUR"), area),
            "other",
        ),
        (
            &text(long("5 EUR"), area),
            &text(long("5 EUR"), area),
            "same",
        ),
        // One without a name is known by its markup, where the pointer and the
        // focus add classes.
        (&cart, &cart, "same"),
        (
            &cart,
            &icon("cart", &["btn", "hover", "big"], "/cart.png"),
            "same",
        ),
        (&cart, &icon("cart", &["btn"], "/cart.png"), "other"),
        (&cart, &icon("bin", &["btn", "big"], "/cart.png"), "other"),
        (&cart, &icon("cart", &["btn", "big"], "/bin.png"), "other"),
        (&node("AXButton", "", area), &cart, "other"),
    ] {
        assert_eq!(
            becomes(was, now, false),
            result,
            "{} {}",
            was.name,
            now.name
        );
    }
    // What a field holds counts where that told two rows apart.
    let [old, new] = ["old", "new"].map(|value| field("Name", value));
    assert_eq!(becomes(&old, &old, true), "same");
    assert_eq!(becomes(&old, &new, true), "other");
    let [old, new] = ["old", "new"].map(|end| field("Name", long(end)));
    assert_eq!(becomes(&old, &new, true), "other");
    // The option of a select that has closed is the same one still.
    let small = item("Small", false);
    let open = lines(vec![select(true, vec![small.clone()])]);
    let option = &open.nodes[1];
    for (within, now, same) in [
        (Within::OpenSelect, &small, true),
        (Within::ClosedSelect, &small, true),
        (Within::ClosedSelect, &item("Large", false), false),
    ] {
        let read = reads_now(now, option, || within);
        assert_eq!(matches!(read, Now::Same), same, "{within:?}");
    }
}

/// A control that lives on is compared with what it was, and so is what told it
/// from the others that read alike.
#[test]
fn what_tells_a_control_from_those_that_read_alike_is_known() {
    let of = |snapshot: &Snapshot, at: usize| tells_apart(&snapshot.nodes, at);
    // Each row is its words and its buttons, and "Add" comes last.
    let rows = table(&["One", "Two", "Three"], &["Edit", "Delete"]);
    assert_eq!(rows.nodes[5].name, "Delete");
    // The words of the row, and those of the next one, which stand as near.
    assert_eq!(of(&rows, 5), (vec![3, 6], false));
    // The button of the row before it is none of these, though the first row has
    // no button there.
    for names in [&["One", "Two"][..], &["One", "Two", "Three"]] {
        let rows = table(names, &["Edit", "Share", "Delete"]);
        assert_eq!(rows.nodes[6].name, "Share");
        assert_eq!(of(&rows, 6), (vec![4, 8], false));
    }
    // Two rows have the same words, so what comes after them counts as well.
    let twice = table(&["One", "One", "Three"], &["Edit"]);
    assert_eq!(of(&twice, 1), (vec![0, 2], false));
    // Nothing else reads like this one.
    assert!(of(&rows, 9).0.is_empty());
    // Nothing tells these apart.
    let mut alike = table(&["Row", "Row", "Row", "Row"], &["Delete"]);
    alike.nodes.pop();
    assert!(of(&alike, 3).0.is_empty());
    // Far from each other, the nearest text to either side does.
    let at = |y: f64| (110.0, y, 80.0, 20.0);
    let mut parts = Vec::new();
    for name in ["Billing", "Shipping"] {
        parts.push(node("AXHeading", name, at(200.0)));
        parts.extend((0..20).map(|_| text("line", at(220.0))));
        parts.push(node("AXButton", "Save", at(240.0)));
    }
    let parts = lines(parts);
    assert_eq!(of(&parts, 43), (vec![22], false));
    // A value counts only where nothing else differs.
    let amount = |amount: &'static str| {
        let mut field = node("AXTextField", "Amount", at(200.0));
        field.value = Some(amount);
        [field, node("AXButton", "Pay", at(200.0))]
    };
    let values = lines([amount("5"), amount("9000")].concat());
    assert_eq!(of(&values, 1), (vec![0], true));
    let mut named = lines([amount("5"), amount("9000")].concat());
    named.nodes[2].name = "Fee".to_owned();
    assert_eq!(of(&named, 1), (vec![0], false));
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
