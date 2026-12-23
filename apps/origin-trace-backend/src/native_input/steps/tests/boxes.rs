//! The boxes of the browser's own, one after the other and several at once.
use super::*;

const PERMISSION: &str = "AXApplicationAlertDialog";
/// A box of the browser that these tools do not know.
const UNKNOWN: &str = "AXApplicationDialog";

/// The scene that cancels the first of the open boxes.
fn cancel(world: &Shared) -> Ran {
    let desk = world.clone();
    let (dialog, on) = desk.dialogs().swap_remove(0);
    let page = on.clone_handle();
    world.0.borrow_mut().log.clear();
    let mut scene = Scene {
        desk: desk.clone(),
        page,
        input: press("Escape"),
        dialog: true,
        hands: Hands::new(desk),
    };
    let until = scene.desk.now() + Duration::from_secs(25);
    let said = scene.cancel(&dialog, &on, until);
    drop(scene);
    let log = std::mem::take(&mut world.0.borrow_mut().log);
    Ran {
        said,
        log,
        world: world.clone(),
    }
}

/// A window of the browser with the question where to save a file. Answers with
/// the window, the sheet and its Cancel button.
fn saving() -> (Shared, [usize; 3]) {
    let world = page();
    let ids = {
        let mut world = world.0.borrow_mut();
        let window = Thing {
            subrole: Some("AXStandardWindow"),
            ..element("AXWindow", "Demo", (0.0, 0.0, 800.0, 700.0))
        };
        let window = world.add_window(BROWSER, window);
        let sheet = world.open_sheet(window);
        [window, sheet, world.elements[sheet].cancel.unwrap()]
    };
    (world, ids)
}

/// The next download asks as soon as the first question is answered, and the
/// Escape that was meant for the first one cancelled it.
#[test]
fn cancelling_one_question_leaves_the_next_one_open() {
    let (world, [window, sheet, button]) = saving();
    let next = move |world: &mut World| {
        world.open_sheet(window);
    };
    world.0.borrow_mut().closed = Some(Box::new(next));
    let ran = cancel(&world);
    assert_eq!(ran.answer()["ok"], true, "{:?}", ran.said);
    assert_eq!(ran.events(), [&Did::Chosen(button)]);
    assert!(ran.element(sheet).gone);
    // The researcher answers the first at any moment, and the second opens.
    let (world, _) = saving();
    let asked = |ran: &Ran| ran.asked_before(|_| false);
    // A press of Cancel that does nothing leaves Escape.
    let stuck = |world: &Shared, button: usize| {
        world.0.borrow_mut().elements[button].closes = None;
    };
    stuck(&world, button);
    let ran = cancel(&world);
    assert_eq!(ran.answer()["ok"], true, "{:?}", ran.said);
    assert_eq!(ran.typed(), [(Some(button), ESCAPE)]);
    for at in 1..=asked(&ran) {
        let (world, [window, sheet, button]) = saving();
        stuck(&world, button);
        // Reading the box before is not counted.
        world.change_at(at + 1, move |world| {
            world.close(sheet);
            world.open_sheet(window);
        });
        let ran = cancel(&world);
        let second = ran.world.0.borrow().focus.unwrap();
        assert_ne!(second, button, "{at}");
        assert!(!ran.log.contains(&Did::Chosen(second)), "{at}");
        assert!(
            ran.typed().iter().all(|(to, _)| *to != Some(second)),
            "{at}: {:?}",
            ran.events()
        );
        assert!(!ran.element(second).gone, "{at}");
    }
}

/// The print preview has no button that is known, and Escape goes to whatever
/// has the focus.
#[test]
fn a_box_without_a_button_is_closed_only_while_it_has_the_focus() {
    let world = page();
    let window = world.0.borrow_mut().open_print();
    let ran = cancel(&world);
    assert_eq!(ran.answer()["ok"], true, "{:?}", ran.said);
    ran.kept_to_contract();
    assert!(ran.element(window).gone);
    let world = page();
    world.0.borrow_mut().open_print();
    world.0.borrow_mut().focus = Some(NAME);
    let ran = cancel(&world);
    assert!(ran.events().is_empty(), "{:?}", ran.events());
    assert_eq!(ran.answer()["ok"], false);
    ran.kept_to_contract();
    let reason = ran.answer()["unconfirmed"].as_str().unwrap();
    assert!(
        reason.contains("does not have the keyboard focus"),
        "{reason}"
    );
}

/// Two are open, and the one that matters is not the first macOS names.
#[test]
fn the_box_that_holds_the_page_counts_whatever_else_is_open() {
    for print_first in [false, true] {
        let world = page();
        {
            let mut world = world.0.borrow_mut();
            if print_first {
                world.open_print();
            }
            world.open_dialog(PERMISSION);
            if !print_first {
                world.open_print();
            }
        }
        let ran = run(&world, click(SAVE as u64));
        let said = ran.unsent(Code::DialogOpen);
        assert!(said.contains("answer_dialog"), "{print_first}: {said}");
    }
    // A permission request that has the focus takes Escape for an answer.
    for asks_first in [false, true] {
        let world = page();
        {
            let mut world = world.0.borrow_mut();
            let other = |world: &mut World| {
                let window = world.open_dialog(UNKNOWN);
                let root = world.elements[window].children[0];
                world.elements[root].name = "Restore pages?".into();
            };
            if !asks_first {
                other(&mut world);
            }
            let asks = world.open_dialog(PERMISSION);
            let focus = world.focus;
            if asks_first {
                other(&mut world);
            }
            assert_ne!(focus, Some(asks));
            world.focus = focus;
        }
        let ran = run(&world, press("Escape"));
        let said = ran.unsent(Code::TargetUnavailable);
        assert!(said.contains("would answer it"), "{asks_first}: {said}");
    }
}
