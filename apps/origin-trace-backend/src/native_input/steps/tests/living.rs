//! A ref whose element lives on, but is another control by now, and one whose
//! element the page has made anew.
use super::*;

/// What a page makes of "Save" while it keeps the element.
fn rename(world: &mut World) {
    world.elements[SAVE].name = "Delete account".into();
}
fn hover(number: u64) -> Input {
    Input::Hover {
        target: Target::Ref(number),
    }
}
fn by_name(name: &str) -> Input {
    Input::Click {
        target: Target::Element {
            role: Some("button".into()),
            name: Some(name.into()),
            nth: None,
        },
        count: 1,
    }
}
/// Changes the page once its snapshot is taken, and then does what `input` asks.
fn after(world: &Shared, change: impl FnOnce(&mut World), input: Input) -> Ran {
    world.take_snapshot();
    change(&mut world.0.borrow_mut());
    act(world, input)
}

#[test]
fn a_ref_is_not_used_for_what_its_element_has_become() {
    let world = page();
    let ran = after(&world, rename, click(SAVE as u64));
    let said = ran.unsent(Code::StateConflict);
    assert!(
        said.contains("e1 was the button \"Save\" and is the button \"Delete account\" now"),
        "{said}"
    );
    assert!(said.contains("name the control by role and name"), "{said}");
    // Nothing else of an input goes first: no pointer, no focus, no choice.
    for (id, input) in [
        (SAVE, hover(1)),
        (HIDDEN, click(HIDDEN as u64)),
        (NAME, typing(NAME as u64, "new")),
        (DATE, typing(DATE as u64, "2026-12-05")),
    ] {
        let world = page();
        world.0.borrow_mut().showing = vec![(Vec::new(), false)];
        let change = move |world: &mut World| world.elements[id].name = "Other".into();
        let ran = after(&world, change, input.clone());
        let said = ran.unsent(Code::StateConflict);
        assert!(said.contains("\"Other\" now"), "{input:?}: {said}");
        let world = ran.world.0.borrow();
        assert_eq!((world.pointer, world.focus), ((0.0, 0.0), Some(PAGE)));
    }
    // A name that only counts up is another one as well, and so are another
    // role and another address.
    type Edit = fn(&mut Thing);
    let changes: [(Edit, &str); 3] = [
        (
            |link| link.name = "Inbox 4".into(),
            "is the link \"Inbox 4\"",
        ),
        (|link| link.role = "AXButton", "is the button \"Inbox 3\""),
        (
            |link| link.url = Some("https://demo.example/leave"),
            "leads to another address",
        ),
    ];
    for (change, reason) in changes {
        let world = page();
        let link = Thing {
            url: Some("https://demo.example/inbox"),
            ..element("AXLink", "Inbox 3", (20.0, 400.0, 60.0, 16.0))
        };
        let link = world.0.borrow_mut().add(PAGE, link);
        world.0.borrow_mut().refs.insert(20, link);
        let ran = after(&world, |world| change(&mut world.elements[link]), click(20));
        let said = ran.unsent(Code::StateConflict);
        assert!(said.contains(reason), "{said}");
    }
}

/// Only the names of controls are read at every level.
#[test]
fn a_refusal_never_holds_other_text_of_the_page() {
    let world = page();
    let heading = element("AXHeading", "Balance 5 EUR", (20.0, 400.0, 200.0, 20.0));
    let heading = world.0.borrow_mut().add(PAGE, heading);
    world.0.borrow_mut().refs.insert(20, heading);
    let change = |world: &mut World| world.elements[heading].name = "Balance 9 EUR".into();
    let ran = after(&world, change, click(20));
    let said = ran.unsent(Code::StateConflict).to_owned();
    assert!(
        said.contains("e20 is still a heading, but says something else now"),
        "{said}"
    );
    // It became a control, whose name can be told.
    let change = |world: &mut World| world.elements[heading].role = "AXButton";
    let other = after(&world, change, click(20));
    let other = other.unsent(Code::StateConflict);
    assert!(
        other.contains("e20 was a heading and is the button"),
        "{other}"
    );
    assert!(
        !said.contains("Balance") && !other.contains("5 EUR"),
        "{other}"
    );
}

/// The page can do it at any moment on the way.
#[test]
fn a_control_that_is_renamed_on_the_way_is_not_used() {
    at_every_question(&click(SAVE as u64), rename, |at, ran| {
        let questions = ran.asked_before(|did| matches!(did, Did::Pressed(_)));
        // Between the last read of the name and the click lie only these: does
        // it live, and what is under the pointer.
        let too_late = ran.said.is_ok() && questions - at < 2;
        assert!(
            too_late || ran.events().is_empty(),
            "{at} of {questions}: {:?}",
            ran.said
        );
        if !too_late {
            ran.unsent(Code::StateConflict);
        }
    });
    // Its field gets no text either, however late that is: the first key comes
    // after the click.
    let rename = |world: &mut World| world.elements[NAME].name = "Search all".into();
    let whole = run(&page(), typing(NAME as u64, "new"));
    let first = whole.asked_before(|did| matches!(did, Did::Typed(..)));
    for at in 1..=first {
        let world = page();
        world.change_at(at, rename);
        let ran = run(&world, typing(NAME as u64, "new"));
        // The first key clears the field, and the text after it needs another
        // look at the name.
        let cleared = first - at < 8 && ran.typed() == [(Some(NAME), BACKSPACE)];
        assert!(
            cleared || ran.typed().is_empty(),
            "{at} of {first}: {:?} {:?}",
            ran.said,
            ran.events()
        );
    }
    // The click itself is what changes it.
    let world = page();
    world.0.borrow_mut().clicked = Some(Box::new(rename));
    let ran = run(&world, typing(NAME as u64, "new"));
    assert!(ran.typed().is_empty(), "{:?}", ran.events());
    let said = &ran.refusal().message;
    assert!(said.contains("\"Search all\" now"), "{said}");
    assert!(said.contains("had been clicked before that"), "{said}");
    // But a field may lose the placeholder that was all of its name.
    let world = page();
    world.0.borrow_mut().clicked = Some(Box::new(|world: &mut World| {
        world.elements[NAME].name.clear();
    }));
    let ran = run(&world, typing(NAME as u64, "new"));
    assert_eq!(ran.answer()["confirmed"], true, "{:?}", ran.said);
}

/// A hidden box gets no click but a key, for which it is compared as well.
#[test]
fn a_hidden_box_that_is_renamed_on_the_way_is_not_ticked() {
    let rename = |world: &mut World| world.elements[HIDDEN].name = "Delete all".into();
    let whole = run(&page(), click(HIDDEN as u64));
    let first = whole.asked_before(|did| matches!(did, Did::Typed(..)));
    assert_eq!(whole.answer()["checked"], true);
    for at in 1..=first {
        let world = page();
        world.change_at(at, rename);
        let ran = run(&world, click(HIDDEN as u64));
        // After the name lie: does it live, and what has the focus.
        let too_late = ran.said.is_ok() && first - at < 6;
        assert!(
            too_late || ran.typed().is_empty() && ran.pressed().is_empty(),
            "{at} of {first}: {:?}",
            ran.said
        );
    }
}

/// The pointer alone can open a menu or a hint, so a hover does not go to what
/// the control has become either.
#[test]
fn a_control_that_is_renamed_on_the_way_gets_no_pointer() {
    let ready = || {
        let world = page();
        world.0.borrow_mut().showing = vec![(Vec::new(), false)];
        world
    };
    let whole = run(&ready(), hover(SAVE as u64));
    let listed = |did: &Did| *did == Did::Asked("showing");
    // The page is read once before the pointer moves.
    let first = whole.asked_before(listed);
    assert_eq!(whole.answer()["ok"], true);
    for at in 1..=first {
        let world = ready();
        world.change_at(at, rename);
        let ran = run(&world, hover(SAVE as u64));
        ran.unsent(Code::StateConflict);
        assert_eq!(world.0.borrow().pointer, (0.0, 0.0), "{at}");
    }
}

/// Two names change places: the click goes to the one that has the name.
#[test]
fn a_role_and_a_name_reach_the_control_that_has_them_then() {
    let swap_names = |world: &mut World| {
        world.elements[SAVE].name = "Delete".into();
        world.elements[DELETE].name = "Save".into();
    };
    at_every_question(&by_name("Save"), swap_names, |at, ran| {
        let questions = ran.asked_before(|did| matches!(did, Did::Pressed(_)));
        let late = questions - at < 2;
        let wanted = if late { SAVE } else { DELETE };
        // Read half before and half after, the list has two of that name.
        let twice = ran
            .said
            .as_ref()
            .is_err_and(|error| error.message.contains("2 visible"));
        assert!(
            twice && ran.events().is_empty() || ran.pressed() == [Some(wanted)],
            "{at}: {:?}",
            ran.said
        );
    });
}

/// A list that keeps its rows and writes other words into them, as lists with
/// index keys do.
fn rows(names: &[&str]) -> (Shared, Vec<usize>) {
    let world = page();
    let buttons = {
        let mut world = world.0.borrow_mut();
        let mut add = |(row, name): (usize, &&str)| {
            let y = 400.0 + 30.0 * row as f64;
            let group = world.add(PAGE, element("AXGroup", "", (20.0, y, 300.0, 20.0)));
            let text = Thing {
                text: Some((*name).to_owned()),
                ..element("AXStaticText", "", (20.0, y, 60.0, 16.0))
            };
            world.add(group, text);
            let amount = Thing {
                text: Some("5".to_owned()),
                ..element("AXTextField", "Amount", (100.0, y, 60.0, 16.0))
            };
            world.add(group, amount);
            let button = world.add(group, element("AXButton", "Remove", (200.0, y, 60.0, 16.0)));
            world.refs.insert(20 + row as u64, button);
            button
        };
        names.iter().enumerate().map(&mut add).collect::<Vec<_>>()
    };
    (world, buttons)
}
/// The parts of the row a button is in: its words, its field and itself.
fn row_of(world: &World, button: usize) -> Vec<usize> {
    world.elements[world.elements[button].parent.unwrap()]
        .children
        .clone()
}
fn say(world: &mut World, button: usize, words: &str) {
    let text = row_of(world, button)[0];
    world.elements[text].text = Some(words.to_owned());
}

#[test]
fn a_button_of_a_row_is_not_used_once_the_row_is_about_something_else() {
    let names = ["Alice", "Bob", "Carol", "Dave"];
    let (world, buttons) = rows(&names);
    let ran = run(&world, click(21));
    assert_eq!(ran.pressed(), [Some(buttons[1])], "{:?}", ran.said);
    // Alice left, and everyone after moved up.
    let (world, buttons) = rows(&names);
    let up = |world: &mut World| {
        for (button, words) in buttons.iter().zip(&names[1..]) {
            say(world, *button, words);
        }
    };
    let said = after(&world, up, click(21));
    let said = said.unsent(Code::StateConflict);
    assert!(said.contains("Several controls read like e21"), "{said}");
    assert!(!said.contains("Bob") && !said.contains("Carol"), "{said}");
    // It happens on the way.
    let (questions, _) = run(&rows(&names).0, click(21)).questions();
    for at in 1..=questions {
        let (world, buttons) = rows(&names);
        let button = buttons[1];
        world.change_at(at, move |world| say(world, button, "Mallory"));
        let ran = run(&world, click(21));
        // The browser reads its page again for a hit test. The words are read
        // after the last but one of these.
        let hits = ran.log.iter().filter(|did| matches!(did, Did::Asked(_)));
        let hits = hits.skip(at).take(questions - at);
        assert!(
            ran.events().is_empty() || hits.filter(|did| **did == Did::Asked("hit")).count() < 2,
            "{at} of {questions}: {:?}",
            ran.said
        );
    }
    // What a row far from it says is no concern of it, nor what the agent has
    // typed into the row's own field.
    let (world, buttons) = rows(&names);
    let change = |world: &mut World| {
        say(world, buttons[3], "Mallory");
        let field = row_of(world, buttons[1])[1];
        world.elements[field].text = Some("9".to_owned());
    };
    let ran = after(&world, change, click(21));
    assert_eq!(ran.pressed(), [Some(buttons[1])], "{:?}", ran.said);
    // Only the values of the fields tell these rows apart.
    let (world, buttons) = rows(&["Pay", "Pay"]);
    let field = row_of(&world.0.borrow(), buttons[1])[1];
    let amount = |amount: &'static str| {
        move |world: &mut World| world.elements[field].text = Some(amount.to_owned())
    };
    amount("9000")(&mut world.0.borrow_mut());
    assert_eq!(run(&world, click(21)).pressed(), [Some(buttons[1])]);
    after(&world, amount("5"), click(21)).unsent(Code::StateConflict);
}

/// The click into the field is what makes the row another one, as a page does
/// that sorts its rows then.
#[test]
fn a_field_of_a_row_gets_no_text_once_the_row_is_about_something_else() {
    let make = || {
        let (world, buttons) = rows(&["Alice", "Bob", "Carol"]);
        let field = row_of(&world.0.borrow(), buttons[1])[1];
        world.0.borrow_mut().refs.insert(30, field);
        (world, buttons[1], field)
    };
    let (world, _, field) = make();
    let ran = run(&world, typing(30, "9"));
    assert_eq!(ran.answer()["confirmed"], true, "{:?}", ran.said);
    assert!(ran.typed().iter().all(|(to, _)| *to == Some(field)));
    // The row before it goes away, with its button that stood beside this field.
    let (world, _, field) = make();
    let first = world.0.borrow().refs[&20];
    let ran = after(
        &world,
        |world| {
            for part in row_of(world, first) {
                world.elements[part].gone = true;
            }
        },
        typing(30, "9"),
    );
    assert_eq!(ran.answer()["confirmed"], true, "{:?}", ran.said);
    assert!(ran.typed().iter().all(|(to, _)| *to == Some(field)));
    let (world, button, _) = make();
    world.0.borrow_mut().clicked = Some(Box::new(move |world| say(world, button, "Mallory")));
    let ran = run(&world, typing(30, "9"));
    assert!(ran.typed().is_empty(), "{:?}", ran.events());
    let said = &ran.refusal().message;
    assert!(said.contains("Several controls read like e30"), "{said}");
}

/// The page writes the control anew, and all that is around it stays.
#[test]
fn a_control_made_anew_is_used_whenever_it_was() {
    for input in [click(SAVE as u64), by_name("Save")] {
        let anew = |world: &mut World| {
            world.remake(SAVE);
        };
        at_every_question(&input, anew, |at, ran| {
            // A name is looked for once, and what was listed just before it was
            // made anew is not there.
            let missed = |error: &Error| error.message.contains("No visible control matches");
            if at < 12 && ran.said.as_ref().is_err_and(missed) {
                assert!(ran.events().is_empty());
                return;
            }
            let [Some(on)] = ran.pressed()[..] else {
                panic!("{input:?} {at}: {:?}", ran.said);
            };
            let on = ran.element(on);
            assert_eq!((on.name.as_str(), on.gone), ("Save", false), "{at}");
            assert_eq!(ran.answer()["ok"], true, "{at}: {:?}", ran.said);
        });
    }
    let anew = |world: &mut World| {
        world.remake(SAVE);
    };
    let ran = after(&page(), anew, click(SAVE as u64));
    let note = ran.answer()["note"].as_str().unwrap();
    assert!(note.contains("made this control anew"), "{note}");
    // A row is made anew with its button, and so is only what tells it from the
    // others.
    for whole in [true, false] {
        let (world, buttons) = rows(&["Alice", "Bob", "Carol"]);
        let anew = |world: &mut World| {
            let row = world.elements[buttons[1]].parent.unwrap();
            let part = if whole {
                row
            } else {
                row_of(world, buttons[1])[0]
            };
            world.remake(part);
        };
        let ran = after(&world, anew, click(21));
        let [Some(on)] = ran.pressed()[..] else {
            panic!("{whole}: {:?}", ran.said);
        };
        assert_eq!((on == buttons[1], ran.element(on).gone), (!whole, false));
        // It names the new one from then on.
        assert_eq!(act(&world, click(21)).pressed(), [Some(on)]);
    }
}

/// A list moves its rows, and Chromium makes the words of a moved row anew while
/// the button stays the same element.
#[test]
fn a_button_that_moved_with_its_row_is_still_the_one_of_that_row() {
    let names = ["Alice", "Bob", "Carol"];
    let moved = |words: Option<&'static str>| {
        let (world, buttons) = rows(&names);
        let change = |world: &mut World| {
            let old = row_of(world, buttons[1]);
            world.remake(old[0]);
            for part in row_of(world, buttons[1]) {
                world.frame(part).y += 200.0;
            }
            if let Some(words) = words {
                say(world, buttons[1], words);
            }
        };
        let ran = after(&world, change, click(21));
        (ran, buttons[1])
    };
    let (ran, button) = moved(None);
    assert_eq!(ran.pressed(), [Some(button)], "{:?}", ran.said);
    // Neither the button nor what tells it apart is another one.
    assert!(ran.answer().get("note").is_none(), "{:?}", ran.said);
    let (ran, _) = moved(Some("Mallory"));
    let said = ran.unsent(Code::StateConflict);
    assert!(said.contains("Several controls read like e21"), "{said}");
    // The words are gone, and another row's stand there.
    let (world, buttons) = rows(&names);
    let bare = |world: &mut World| {
        let words = row_of(world, buttons[1])[0];
        world.elements[words].gone = true;
    };
    after(&world, bare, click(21)).unsent(Code::StateConflict);
    // No two refs name the same element now.
    let refs = world.1.borrow();
    let handles = &refs.as_ref().unwrap().handles;
    for (at, one) in handles.iter().enumerate() {
        assert!(!handles[at + 1..].iter().any(|other| other.same(one)));
    }
}

/// A clock beside it goes on whenever the page draws itself, so that every new
/// snapshot is old by the time of the click.
#[test]
fn a_page_that_draws_itself_anew_is_told_how_to_go_on() {
    let clock = |text: &str| Thing {
        text: Some(text.to_owned()),
        ..element("AXStaticText", "", (120.0, 120.0, 60.0, 16.0))
    };
    let world = page();
    let shown = world.0.borrow_mut().add(PAGE, clock("12:00:01"));
    let tick = |world: &mut World| {
        world.remake(SAVE);
        let clock = world.remake(shown);
        world.elements[clock].text = Some("12:00:02".to_owned());
    };
    let ran = after(&world, tick, click(SAVE as u64));
    let said = ran.unsent(Code::StateConflict);
    assert!(
        said.contains(
            "keeps drawing itself anew, click by role and name (with nth), or by x and y"
        ),
        "{said}"
    );
    assert!(!said.contains("12:00"), "{said}");
    // Both ways work.
    assert_eq!(act(&world, by_name("Save")).answer()["ok"], true);
}

fn select(world: &Shared) -> Vec<usize> {
    let mut world = world.0.borrow_mut();
    let area = (20.0, 400.0, 100.0, 20.0);
    let select = Thing {
        text: Some("Small".to_owned()),
        expanded: Some(true),
        ..element("AXPopUpButton", "Size", area)
    };
    let select = world.add(PAGE, select);
    let list = world.add(select, element("AXMenu", "", area));
    let mut options = Vec::new();
    for (at, name) in ["Small", "Large"].into_iter().enumerate() {
        let option = Thing {
            text: Some(name.to_owned()),
            ..element(
                "AXMenuItem",
                "",
                (20.0, 420.0 + 20.0 * at as f64, 100.0, 20.0),
            )
        };
        let option = world.add(list, option);
        world.refs.insert(20 + at as u64, option);
        options.push(option);
    }
    options
}

#[test]
fn an_option_is_chosen_only_while_it_is_the_one_that_was_named() {
    let world = page();
    let options = select(&world);
    let ran = run(&world, click(21));
    assert_eq!(ran.answer()["selected"], true, "{:?}", ran.said);
    let chosen = |ran: &Ran| ran.log.contains(&Did::Chosen(options[1]));
    assert!(chosen(&ran));
    let questions = ran.asked_before(|did| matches!(did, Did::Chosen(_)));
    for at in 1..=questions {
        let world = page();
        let option = select(&world)[1];
        world.change_at(at, move |world| {
            world.elements[option].text = Some("Cancel order".to_owned());
        });
        let ran = run(&world, click(21));
        assert!(
            !chosen(&ran) || questions - at < 3,
            "{at} of {questions}: {:?}",
            ran.said
        );
    }
}
