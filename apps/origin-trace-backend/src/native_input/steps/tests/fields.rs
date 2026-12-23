//! Where text and keys go, and what the answer says of it.
use super::*;

/// A page's own value for a date is empty for a day no month has, whatever the
/// parts of the field show.
#[test]
fn a_date_is_confirmed_only_when_the_page_has_it() {
    for (text, known) in [
        ("2026-12-05", true),
        ("2024-02-29", true),
        ("2000-02-29", true),
        ("275760-09-13", true),
        ("2026-02-31", false),
        ("2026-04-31", false),
        ("2025-02-29", false),
        ("1900-02-29", false),
        ("275760-09-14", false),
    ] {
        let world = page();
        let ran = run(&world, typing(DATE as u64, text));
        let has = world.0.borrow().date(DATE);
        if known {
            assert_eq!(ran.answer()["confirmed"], true, "{text}: {:?}", ran.said);
            assert_eq!(has.as_deref(), Some(text));
            continue;
        }
        let said = ran.unsent(Code::InvalidRequest);
        assert!(said.contains("calendar has no such date"), "{said}");
        assert_eq!(has, None);
    }
}

/// The keys would be commands of the page from there on.
#[test]
fn text_stops_when_the_focus_leaves_for_something_that_takes_none() {
    let input = || typing(NAME as u64, "new");
    let whole = run(&page(), input());
    let first = whole.asked_before(|did| matches!(did, Did::Typed(_, 0, _)));
    let asked = whole.log.iter().filter(|did| matches!(did, Did::Asked(_)));
    for at in first + 1..=asked.count() {
        let world = page();
        world.change_at(at, |world| world.focus = Some(PAGE));
        let ran = run(&world, input());
        let elsewhere = |(to, _): &(Option<usize>, u16)| *to != Some(NAME);
        assert!(
            !ran.typed().iter().any(elsewhere),
            "{at}: {:?}",
            ran.typed()
        );
        // Not all of it was typed, and the answer says where the focus went.
        if ran.element(NAME).text.as_deref() != Some("new") {
            let said = &ran.refusal().message;
            assert!(said.contains("for something that takes no text"), "{said}");
            assert!(said.contains("typing stopped after"), "{said}");
        }
    }
}

/// A form with the wrong field filled in is not sent.
#[test]
fn enter_is_not_pressed_in_another_field_than_the_named_one() {
    let entered = |submit: bool| {
        let world = page();
        world.0.borrow_mut().elements[NAME].focuses = Some(NOTES);
        let input = Input::Type {
            text: "new".to_owned(),
            target: Some(NAME as u64),
            clear: true,
            submit,
        };
        let ran = run(&world, input);
        assert_eq!(ran.element(NOTES).text.as_deref(), Some("new"));
        assert_eq!(ran.element(NAME).text.as_deref(), Some("old"));
        let note = ran.answer()["note"].as_str().unwrap();
        assert!(note.contains("another field than e3"), "{note}");
        assert!(!ran.typed().iter().any(|(_, code)| *code == ENTER));
        ran.answer().clone()
    };
    let answer = entered(true);
    assert_eq!(
        (&answer["ok"], &answer["submitted"]),
        (&json!(false), &json!(false))
    );
    let reason = answer["unconfirmed"].as_str().unwrap();
    assert!(reason.contains("so Enter was not pressed"), "{reason}");
    let answer = entered(false);
    assert_eq!(
        (&answer["ok"], &answer["confirmed"]),
        (&json!(true), &json!(true))
    );
}

/// The page takes the field out when it is clicked and puts a new one there.
#[test]
fn a_field_made_anew_by_its_click_is_the_named_one() {
    let world = page();
    world.0.borrow_mut().clicked = Some(Box::new(|world: &mut World| {
        world.focus = Some(world.remake(NAME));
    }));
    let ran = run(&world, typing(NAME as u64, "new"));
    let answer = ran.answer();
    assert_eq!(
        (&answer["confirmed"], &answer["submitted"]),
        (&json!(true), &json!(true))
    );
    let note = answer["note"].as_str().unwrap();
    assert!(!note.contains("another field"), "{note}");
}

/// Each digit has a box of its own, and the first holds one of them at the end.
#[test]
fn a_code_with_a_box_for_each_digit_says_why_it_is_not_confirmed() {
    let world = page();
    let boxes = {
        let mut world = world.0.borrow_mut();
        let boxes = [0.0, 1.0, 2.0, 3.0].map(|at| {
            let digit = Thing {
                text: Some(String::new()),
                ..element(
                    "AXTextField",
                    "Digit",
                    (20.0 + 30.0 * at, 400.0, 20.0, 20.0),
                )
            };
            world.add(PAGE, digit)
        });
        for pair in boxes.windows(2) {
            world.elements[pair[0]].passes = Some(pair[1]);
        }
        world.refs.insert(20, boxes[0]);
        boxes
    };
    let ran = run(&world, typing(20, "4711"));
    let held = boxes.map(|id| ran.element(id).text.unwrap());
    assert_eq!(held, ["4", "7", "1", "1"]);
    let answer = ran.answer();
    assert_eq!(
        (&answer["ok"], &answer["submitted"]),
        (&json!(false), &json!(false))
    );
    let reason = answer["unconfirmed"].as_str().unwrap();
    assert!(reason.contains("one box for each digit"), "{reason}");
    assert!(!reason.contains("limited, changed"), "{reason}");
}

/// A page can have moved the focus since it was looked at, and Enter then
/// presses another button.
#[test]
fn a_key_says_what_it_went_to() {
    for (on, role) in [
        (SAVE, "button"),
        (NAME, "textfield"),
        (HIDDEN, "checkbox"),
        (DATE + 1, "datefield"),
        (PAGE, "page"),
    ] {
        for key in ["Enter", "Escape"] {
            let world = page();
            world.0.borrow_mut().focus = Some(on);
            let ran = run(&world, press(key));
            assert_eq!(ran.answer()["focus_role"], role, "{key}");
            assert_eq!(ran.typed()[0].0, Some(on));
        }
    }
    // It is what got the key, not what had the focus before.
    let world = || {
        let world = page();
        world.0.borrow_mut().focus = Some(NAME);
        world
    };
    let (questions, _) = run(&world(), press("Enter")).questions();
    for at in 1..=questions {
        let world = world();
        world.change_at(at, |world| world.focus = Some(SAVE));
        let ran = run(&world, press("Enter"));
        assert_eq!(ran.typed()[0].0, Some(SAVE), "{at}");
        assert_eq!(ran.answer()["focus_role"], "button", "{at}");
    }
}
