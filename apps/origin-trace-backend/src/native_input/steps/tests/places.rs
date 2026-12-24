//! What is pressed when a control is hidden, partly covered, or holds another.
use super::*;

/// Adds a hidden box with a group of its own around it, and gives it ref 20.
fn hidden_box(world: &mut World, group: (f64, f64, f64, f64)) -> (usize, usize) {
    let group = world.add(PAGE, element("AXGroup", "", group));
    let hidden = Thing {
        number: Some(0.0),
        ..element("AXCheckBox", "Choose this row", (20.0, 400.0, 1.0, 1.0))
    };
    let ticked = world.add(group, hidden);
    world.refs.insert(20, ticked);
    (group, ticked)
}

/// A card that leads somewhere, with a button of its own at `area`.
fn card(area: (f64, f64, f64, f64)) -> (Shared, usize, usize) {
    let world = page();
    let (card, buy) = {
        let mut world = world.0.borrow_mut();
        let card = Thing {
            url: Some("https://demo.example/item"),
            ..element("AXLink", "Blue shirt", (20.0, 400.0, 200.0, 100.0))
        };
        let card = world.add(PAGE, card);
        let buy = world.add(card, element("AXButton", "Add to cart", area));
        world.refs.extend([(20, card), (21, buy)]);
        (card, buy)
    };
    (world, card, buy)
}

/// The button lies over the middle of the card, and took its clicks.
#[test]
fn a_control_inside_the_named_one_does_not_get_its_click() {
    let by_name = Input::Click {
        target: Target::Element {
            role: Some("link".into()),
            name: Some("Blue shirt".into()),
            nth: None,
        },
        count: 1,
    };
    for input in [click(20), by_name.clone()] {
        let (world, card, _) = card((70.0, 430.0, 100.0, 40.0));
        let ran = run(&world, input);
        assert_eq!(ran.pressed(), [Some(card)], "{:?}", ran.said);
        assert_eq!(ran.answer()["confirmed"], true);
        assert!(ran.answer().get("note").is_none(), "{:?}", ran.said);
    }
    // It covers the whole card, so the click is refused and says for what.
    let whole = (20.0, 400.0, 200.0, 100.0);
    let ran = run(&card(whole).0, click(20));
    let said = ran.unsent(Code::TargetUnavailable);
    assert!(
        said.contains("e20 has another control inside it (e21, role button)"),
        "{said}"
    );
    let ran = run(&card(whole).0, by_name);
    let said = ran.unsent(Code::TargetUnavailable);
    assert!(said.contains("that control has another control"), "{said}");
    // The snapshot does not have it, and the card's own ref is not its.
    let (world, card_of_it, _) = card(whole);
    world.take_snapshot();
    let late = element("AXCheckBox", "Compare", whole);
    world.0.borrow_mut().add(card_of_it, late);
    let ran = act(&world, click(20));
    let said = ran.unsent(Code::TargetUnavailable);
    assert!(said.contains("inside it (role checkbox)"), "{said}");
    // The button itself is pressed as any other.
    let (world, _, buy) = card(whole);
    assert_eq!(run(&world, click(21)).pressed(), [Some(buy)]);
}

#[test]
fn a_button_that_comes_up_inside_the_named_control_gets_no_click() {
    let area = (70.0, 430.0, 100.0, 40.0);
    let bare = || {
        let (world, card, buy) = card(area);
        world.0.borrow_mut().elements[buy].gone = true;
        (world, card, buy)
    };
    let (questions, _) = run(&bare().0, click(20)).questions();
    for at in 1..=questions {
        let (world, card, buy) = bare();
        world.change_at(at, move |world| world.elements[buy].gone = false);
        let ran = run(&world, click(20));
        assert_eq!(ran.pressed(), [Some(card)], "{at}: {:?}", ran.said);
    }
}

/// A heading, a text and a frame are clicked for what is in them.
#[test]
fn what_a_heading_holds_gets_the_click_on_it() {
    let world = page();
    let link = {
        let mut world = world.0.borrow_mut();
        let area = (20.0, 400.0, 200.0, 20.0);
        let heading = world.add(PAGE, element("AXHeading", "News", area));
        world.refs.insert(20, heading);
        let link = Thing {
            url: Some("https://demo.example/news"),
            ..element("AXLink", "News", area)
        };
        world.add(heading, link)
    };
    assert_eq!(run(&world, click(20)).pressed(), [Some(link)]);
    // So does whatever lies at a point.
    let point = Input::Click {
        target: Target::Point(30.0, 310.0),
        count: 1,
    };
    world.0.borrow_mut().busy = false;
    assert_eq!(run(&world, point).pressed(), [Some(link)]);
}

/// The day of a date, the option a select shows and the text of a combobox have
/// the role of a control, and are no other one.
#[test]
fn a_field_is_clicked_where_a_part_of_it_lies() {
    let world = page();
    // The middle of the field, where the year is.
    let year = world.0.borrow().elements[DATE].children[2];
    let ran = run(&world, click(DATE as u64));
    assert_eq!(ran.pressed(), [Some(year)], "{:?}", ran.said);
    for (role, part) in [
        ("AXPopUpButton", "AXMenuItem"),
        ("AXComboBox", "AXTextField"),
    ] {
        let world = page();
        let part = {
            let area = (20.0, 400.0, 200.0, 20.0);
            let mut world = world.0.borrow_mut();
            let whole = world.add(PAGE, element(role, "Size", area));
            world.refs.insert(20, whole);
            world.add(whole, element(part, "Small", area))
        };
        let ran = run(&world, click(20));
        assert_eq!(ran.pressed(), [Some(part)], "{role}: {:?}", ran.said);
    }
}

/// Chromium leaves the words of a plain label out of its tree and answers with
/// the box where they are.
#[test]
fn a_label_that_the_tree_does_not_have_is_found_by_asking_beside_the_box() {
    let world = page();
    let (words, ticked) = {
        let mut world = world.0.borrow_mut();
        // As wide as a page, so that nothing but the words is left.
        let (group, ticked) = hidden_box(&mut world, (0.0, 390.0, 800.0, 40.0));
        let words = Thing {
            text: Some("Choose this row".to_owned()),
            untold: true,
            ticks: Some(ticked),
            ..element("AXStaticText", "", (26.0, 392.0, 120.0, 16.0))
        };
        (world.add(group, words), ticked)
    };
    let ran = run(&world, click(20));
    assert_eq!(ran.pressed(), [Some(words)], "{:?}", ran.said);
    assert_eq!(ran.element(ticked).number, Some(1.0));
    assert_eq!(ran.answer()["confirmed"], true);
    let note = ran.answer()["note"].as_str().unwrap();
    assert!(note.contains("its label was used"), "{note}");
}

/// Accessibility calls a word with a click of its own no control.
#[test]
fn a_hidden_box_is_changed_by_its_key_before_the_area_around_it_is_pressed() {
    let build = |unfocusable: bool, area: (f64, f64, f64, f64)| {
        let world = page();
        let (word, ticked) = {
            let mut world = world.0.borrow_mut();
            let (group, ticked) = hidden_box(&mut world, area);
            world.elements[ticked].unfocusable = unfocusable;
            let word = Thing {
                text: Some("remove".to_owned()),
                ..element("AXStaticText", "", (30.0, 400.0, 80.0, 20.0))
            };
            (world.add(group, word), ticked)
        };
        (world, word, ticked)
    };
    let small = (20.0, 400.0, 100.0, 20.0);
    let (world, _, ticked) = build(false, small);
    let ran = run(&world, click(20));
    assert!(ran.pressed().is_empty(), "{:?}", ran.events());
    assert_eq!(ran.typed(), [(Some(ticked), SPACE)]);
    assert_eq!(ran.element(ticked).number, Some(1.0));
    let note = ran.answer()["note"].as_str().unwrap();
    assert!(note.contains("Space key"), "{note}");
    // One that takes no focus leaves only the area, and the answer claims no
    // label.
    let (world, word, _) = build(true, small);
    let ran = run(&world, click(20));
    assert_eq!(ran.pressed(), [Some(word)], "{:?}", ran.said);
    assert_eq!(ran.answer()["ok"], false);
    let note = ran.answer()["note"].as_str().unwrap();
    assert!(note.contains("the area around it was pressed"), "{note}");
    assert!(!note.contains("its label was used"), "{note}");
    // An area as large as a part of the page can be anything.
    let (world, ..) = build(true, (20.0, 400.0, 700.0, 200.0));
    let ran = run(&world, click(20));
    let said = ran.unsent(Code::TargetUnavailable);
    assert!(
        said.contains("no label of it that shows was found"),
        "{said}"
    );
}

/// The box of a switch can be as wide as what the page draws over it, and only
/// a few points high.
#[test]
fn a_box_under_its_own_drawing_is_changed_by_its_key() {
    let build = |row: (f64, f64, f64, f64), over: (f64, f64, f64, f64)| {
        let world = page();
        let ticked = {
            let mut world = world.0.borrow_mut();
            let (group, ticked) = hidden_box(&mut world, row);
            *world.frame(ticked) = element("", "", (20.0, 400.0, 43.0, 4.0)).frame.unwrap();
            world.add(group, element("AXGroup", "", over));
            ticked
        };
        (world, ticked)
    };
    let drawing = (18.0, 385.0, 47.0, 26.0);
    let (world, ticked) = build((15.0, 380.0, 52.0, 32.0), drawing);
    let ran = run(&world, click(20));
    assert!(ran.pressed().is_empty(), "{:?}", ran.events());
    assert_eq!(ran.typed(), [(Some(ticked), SPACE)], "{:?}", ran.said);
    assert_eq!(ran.answer()["checked"], true);
    // A dialog that the page keeps in the same part of itself is no drawing.
    for frame in [(20.0, 400.0, 43.0, 4.0), (20.0, 400.0, 1.0, 1.0)] {
        let (world, ticked) = build((0.0, 0.0, 800.0, 600.0), (0.0, 350.0, 500.0, 200.0));
        *world.0.borrow_mut().frame(ticked) = element("", "", frame).frame.unwrap();
        let ran = run(&world, click(20));
        let said = ran.unsent(Code::TargetUnavailable);
        assert!(said.contains("covers e20"), "{said}");
    }
}

#[test]
fn a_hidden_box_under_an_overlay_is_covered_as_a_button_is() {
    for (what, name) in [(SAVE, "e1"), (HIDDEN, "e5")] {
        let world = page();
        let over = element("AXGroup", "Cookies", (0.0, 100.0, 800.0, 600.0));
        world.0.borrow_mut().add(PAGE, over);
        let ran = run(&world, click(what as u64));
        let said = ran.unsent(Code::TargetUnavailable);
        assert!(said.contains(&format!("covers {name}")), "{said}");
        assert_eq!(ran.element(HIDDEN).number, Some(0.0));
    }
    // What lies right over the box is a short text of the overlay.
    let world = page();
    {
        let mut world = world.0.borrow_mut();
        let over = world.add(
            PAGE,
            element("AXGroup", "Cookies", (0.0, 100.0, 800.0, 600.0)),
        );
        let words = Thing {
            text: Some("We use cookies".to_owned()),
            ..element("AXStaticText", "", (0.0, 270.0, 120.0, 20.0))
        };
        world.add(over, words);
    }
    let ran = run(&world, click(HIDDEN as u64));
    let said = ran.unsent(Code::TargetUnavailable);
    assert!(said.contains("covers e5"), "{said}");
    // What a page draws beside the box and over it is what it shows for it.
    let world = page();
    let drawn = Thing {
        text: Some("Yes".to_owned()),
        ..element("AXStaticText", "", (15.0, 275.0, 30.0, 16.0))
    };
    world.0.borrow_mut().add(PAGE, drawn);
    let ran = run(&world, click(HIDDEN as u64));
    assert_eq!(ran.answer()["checked"], true, "{:?}", ran.said);
}

#[test]
fn a_control_half_under_a_bar_is_pressed_where_it_shows() {
    for (y, height) in [(100.0, 32.0), (128.0, 200.0)] {
        let world = page();
        let bar = element("AXGroup", "Bar", (0.0, y, 800.0, height));
        world.0.borrow_mut().add(PAGE, bar);
        let ran = run(&world, click(SAVE as u64));
        assert_eq!(ran.pressed(), [Some(SAVE)], "{y}: {:?}", ran.said);
    }
}

/// The page puts another box at the point after the first one was read.
#[test]
fn a_click_at_a_point_is_judged_by_what_got_it() {
    let make = || {
        let world = page();
        let boxes = [("First", 400.0), ("Second", 440.0)].map(|(name, y)| {
            let row = Thing {
                number: Some(0.0),
                ..element("AXCheckBox", name, (20.0, y, 20.0, 20.0))
            };
            world.0.borrow_mut().add(PAGE, row)
        });
        (world, boxes)
    };
    let input = Input::Click {
        target: Target::Point(30.0, 310.0),
        count: 1,
    };
    let (questions, _) = run(&make().0, input.clone()).questions();
    for at in 1..=questions {
        let (world, [first, second]) = make();
        world.change_at(at, move |world| {
            world.frame(first).y = 440.0;
            world.frame(second).y = 400.0;
        });
        let ran = run(&world, input.clone());
        assert_eq!(ran.pressed(), [Some(second)], "{at}");
        let answer = ran.answer();
        assert_eq!(
            (&answer["ok"], &answer["confirmed"], &answer["checked"]),
            (&json!(true), &json!(true), &json!(true)),
            "{at} of {questions}: {answer}"
        );
    }
}
