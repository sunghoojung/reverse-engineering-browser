//! The order of looking and sending, and what is sent when the page changes in
//! between. A world stands in for the browser (`world`), which a test changes
//! before any one of the questions the steps ask.
use super::*;

mod boxes;
mod fields;
mod living;
mod places;
mod world;
use world::*;

/// How an action ended, and what happened on the way.
struct Ran {
    said: Result<Value>,
    log: Vec<Did>,
    world: Shared,
}

impl Ran {
    fn events(&self) -> Vec<&Did> {
        self.log
            .iter()
            .filter(|did| !matches!(did, Did::Asked(_)))
            .collect()
    }
    /// How many questions came before the first event, and which of them was
    /// the last look for a dialog.
    fn questions(&self) -> (usize, usize) {
        let before = self
            .log
            .iter()
            .take_while(|did| matches!(did, Did::Asked(_)));
        let dialog = |(_, did): &(usize, &Did)| **did == Did::Asked("dialog");
        let looked = before.clone().enumerate().filter(dialog).last();
        (before.count(), looked.map_or(0, |(at, _)| at + 1))
    }
    fn answer(&self) -> &Value {
        self.said.as_ref().unwrap()
    }
    fn refusal(&self) -> &Error {
        self.said.as_ref().unwrap_err()
    }
    /// The refusal of an input of which nothing was sent.
    fn unsent(&self, code: Code) -> &str {
        assert!(self.events().is_empty(), "{:?}", self.events());
        let refusal = self.refusal();
        assert_eq!(refusal.reason.code, code, "{refusal}");
        &refusal.message
    }
    /// Holds the answer to its contract.
    fn kept_to_contract(&self) {
        let mut answer = self.answer().clone();
        if answer["action"] != "scroll" && answer["action"] != "press" {
            answer["events_after"] = json!("7");
            crate::validation::schema("BrowserActionResult", &answer, 500).unwrap();
            return;
        }
        // `session_action` answers with these as they are.
        crate::validation::schema("SessionActionResult", &answer, 500).unwrap();
        answer["events_after"] = json!("7");
        crate::validation::schema("BrowserActionResult", &answer, 500).unwrap();
    }
    /// The elements the button went down on.
    fn pressed(&self) -> Vec<Option<usize>> {
        let pressed = |did: &Did| match did {
            Did::Pressed(on) => Some(*on),
            _ => None,
        };
        self.log.iter().filter_map(pressed).collect()
    }
    /// The elements that got a key, with the key.
    fn typed(&self) -> Vec<(Option<usize>, u16)> {
        let typed = |did: &Did| match did {
            Did::Typed(to, code, _) => Some((*to, *code)),
            _ => None,
        };
        self.log.iter().filter_map(typed).collect()
    }
    /// How many questions were asked before the first event `is` holds for.
    fn asked_before(&self, is: impl Fn(&Did) -> bool) -> usize {
        let before = self.log.iter().take_while(|did| !is(did));
        before.filter(|did| matches!(did, Did::Asked(_))).count()
    }
    fn element(&self, id: usize) -> Thing {
        self.world.0.borrow().elements[id].clone()
    }
}

/// Takes a snapshot of the page as it is, and then does what `input` asks.
fn run(world: &Shared, input: Input) -> Ran {
    world.take_snapshot();
    act(world, input)
}

/// The same with the refs of the snapshot before, however the page has changed.
fn act(world: &Shared, input: Input) -> Ran {
    let mut scene = Scene {
        desk: world.clone(),
        page: world.item(PAGE),
        input,
        dialog: false,
        hands: Hands::new(world.clone()),
    };
    let until = scene.desk.now() + Duration::from_secs(25);
    let said = scene.run(until);
    drop(scene);
    let log = std::mem::take(&mut world.0.borrow_mut().log);
    Ran {
        said,
        log,
        world: world.clone(),
    }
}

fn click(number: u64) -> Input {
    Input::Click {
        target: Target::Ref(number),
        count: 1,
    }
}
fn typing(number: u64, text: &str) -> Input {
    Input::Type {
        text: text.to_owned(),
        target: Some(number),
        clear: true,
        submit: true,
    }
}
fn press(name: &str) -> Input {
    let (name, code) = KEYS.into_iter().find(|(key, _)| *key == name).unwrap();
    Input::Press(name, code)
}

const SAVE: usize = 1;
const DELETE: usize = 2;
const NAME: usize = 3;
const NOTES: usize = 4;
const HIDDEN: usize = 5;
const DATE: usize = 6;

/// A page with two buttons, two fields, a hidden box and a date, each with a
/// ref of the same number.
fn page() -> Shared {
    let shared = Shared::new();
    let mut world = shared.0.borrow_mut();
    let field = |name, y| Thing {
        text: Some("old".to_owned()),
        ..element("AXTextField", name, (20.0, y, 200.0, 20.0))
    };
    world.add(PAGE, element("AXButton", "Save", (20.0, 120.0, 80.0, 20.0)));
    world.add(
        PAGE,
        element("AXButton", "Delete", (20.0, 160.0, 80.0, 20.0)),
    );
    world.add(PAGE, field("Name", 200.0));
    world.add(PAGE, field("Notes", 240.0));
    let hidden = Thing {
        number: Some(0.0),
        ..element("AXCheckBox", "Terms", (20.0, 280.0, 1.0, 1.0))
    };
    world.add(PAGE, hidden);
    add_date(&mut world, "When", 320.0);
    world.refs = (1..=6).map(|number| (number, number as usize)).collect();
    drop(world);
    shared
}

/// A date field with a part each for month, day and year, right after it.
fn add_date(world: &mut World, name: &str, y: f64) -> usize {
    let date = world.add(PAGE, element("AXDateField", name, (20.0, y, 200.0, 20.0)));
    for (at, most) in [12.0, 31.0, 275_760.0].into_iter().enumerate() {
        let part = Thing {
            least: Some(1.0),
            limit: Some(most),
            number: Some(0.0),
            ..element(
                "AXIncrementor",
                "Part",
                (20.0 + 40.0 * at as f64, y, 30.0, 20.0),
            )
        };
        world.add(date, part);
    }
    date
}

/// Every kind of input, on the page above.
fn inputs() -> Vec<Input> {
    let point = Target::Point(60.0, 30.0);
    vec![
        click(SAVE as u64),
        Input::Click {
            target: point,
            count: 2,
        },
        Input::Click {
            target: Target::Element {
                role: Some("button".into()),
                name: Some("Save".into()),
                nth: None,
            },
            count: 1,
        },
        click(HIDDEN as u64),
        typing(NAME as u64, "new"),
        typing(DATE as u64, "2026-12-05"),
        press("Enter"),
        press("Escape"),
        Input::Scroll {
            dx: 0,
            dy: 200,
            target: None,
        },
    ]
}

#[test]
fn the_last_question_before_every_event_is_where_it_goes() {
    for input in inputs() {
        let ran = run(&page(), input.clone());
        assert!(!ran.events().is_empty(), "{input:?}: {:?}", ran.said);
        ran.kept_to_contract();
        for pair in ran.log.windows(2) {
            let asked = match &pair[1] {
                Did::Asked(_) | Did::Chosen(_) => continue,
                Did::Typed(..) => "focus",
                Did::Pressed(_) | Did::Wheeled(_) => "hit",
            };
            assert_eq!(pair[0], Did::Asked(asked), "{input:?} {:?}", pair[1]);
        }
        // Little lies between the last look for a dialog and the event.
        let (questions, dialog) = ran.questions();
        assert!(
            dialog > 0 && questions - dialog <= 6,
            "{input:?}: {questions} {dialog}"
        );
    }
}

/// Runs `input` once for every question it asks before its first event, with
/// `change` made just before that one is answered, and hands each to `check`.
fn at_every_question(
    input: &Input,
    change: impl Fn(&mut World) + Copy + 'static,
    mut check: impl FnMut(usize, &Ran),
) {
    let (questions, _) = run(&page(), input.clone()).questions();
    assert!(questions > 5, "{input:?}");
    for at in 1..=questions {
        let world = page();
        world.change_at(at, change);
        check(at, &run(&world, input.clone()));
    }
}

/// The page puts another button where the wanted one was.
fn swap(world: &mut World) {
    world.frame(SAVE).y = 160.0;
    world.frame(DELETE).y = 120.0;
}
/// It takes the wanted one out and puts another in its place.
fn replace(world: &mut World) {
    world.elements[SAVE].gone = true;
    world.frame(DELETE).y = 120.0;
}
/// Another app shows a window over the page, without taking the keyboard.
fn cover(world: &mut World) {
    world.add_window(OTHER_APP, element("AXWindow", "", (0.0, 0.0, 900.0, 900.0)));
}
/// Another app comes to the front.
fn leave(world: &mut World) {
    cover(world);
    world.front = OTHER_APP;
    let field = element("AXTextField", "Elsewhere", (0.0, 0.0, 900.0, 900.0));
    world.focus = Some(world.add_window(OTHER_APP, field));
}
/// The page moves the focus to another field.
fn refocus(world: &mut World) {
    world.focus = Some(NOTES);
}
fn alert(world: &mut World) {
    world.open_dialog("AXApplicationDialog");
}

#[test]
fn a_click_reaches_only_what_it_is_for_whenever_the_page_changes() {
    for change in [swap, replace, cover, leave] {
        at_every_question(&click(SAVE as u64), change, |at, ran| {
            let reached = ran.events();
            assert!(
                reached.is_empty() || reached == [&Did::Pressed(Some(SAVE))],
                "{at}: {reached:?}"
            );
            assert_eq!(
                ran.said.is_ok(),
                !reached.is_empty(),
                "{at}: {:?}",
                ran.said
            );
        });
    }
    // Where a click goes to a point, the page and nothing else gets it.
    let point = Input::Click {
        target: Target::Point(60.0, 30.0),
        count: 1,
    };
    for change in [cover, leave] {
        at_every_question(&point, change, |at, ran| {
            assert!(ran.events().is_empty(), "{at}: {:?}", ran.log);
            assert!(ran.said.is_err());
        });
    }
}

/// The first of two clicks can change what lies there.
#[test]
fn the_second_click_is_not_sent_to_something_else() {
    let world = page();
    world.0.borrow_mut().clicked = Some(Box::new(replace));
    let input = Input::Click {
        target: Target::Ref(SAVE as u64),
        count: 2,
    };
    let ran = run(&world, input.clone());
    assert_eq!(ran.events(), [&Did::Pressed(Some(SAVE))]);
    assert_eq!(ran.answer()["ok"], false);
    assert_eq!(run(&page(), input).events().len(), 2);
}

#[test]
fn a_key_reaches_only_what_has_the_focus_when_it_is_checked() {
    // Another app in front gets no key, whenever it came.
    for input in inputs() {
        at_every_question(&input, leave, |at, ran| {
            assert!(
                ran.events().is_empty(),
                "{input:?} {at}: {:?}",
                ran.events()
            );
            assert!(ran.said.is_err(), "{input:?} {at}: {:?}", ran.said);
        });
    }
    // Space for a hidden box goes to that box or nowhere.
    at_every_question(&click(HIDDEN as u64), refocus, |at, ran| {
        assert!(
            ran.typed().iter().all(|(to, _)| *to == Some(HIDDEN)),
            "{at}: {:?}",
            ran.log
        );
        assert_eq!(ran.element(HIDDEN).number == Some(1.0), ran.said.is_ok());
    });
    // The rest of a text goes on, but it is not cleared, sent or confirmed
    // where it does not belong.
    let total = run(&page(), typing(NAME as u64, "new")).log;
    let questions = total
        .iter()
        .filter(|did| matches!(did, Did::Asked(_)))
        .count();
    for (change, number, text) in [
        (refocus as fn(&mut World), NAME, "new"),
        (refocus, DATE, "2026-12-05"),
        (leave, NAME, "new"),
        (leave, DATE, "2026-12-05"),
    ] {
        for at in 1..=questions {
            let world = page();
            world.change_at(at, change);
            let ran = run(&world, typing(number as u64, text));
            // A page may give the focus to a field of its own, and the answer
            // then says that the text is there. A date has no such field.
            let elsewhere = ran
                .said
                .as_ref()
                .is_ok_and(|said| said["note"].to_string().contains("another field than e3"));
            for (to, code) in ran.typed() {
                let belongs = to.is_some_and(|to| {
                    std::iter::successors(Some(to), |to| ran.element(*to).parent)
                        .any(|id| id == number)
                });
                let follows = code == 0 || elsewhere && code == BACKSPACE;
                assert!(
                    belongs || number == NAME && to == Some(NOTES) && follows,
                    "{number} {at}: {:?} {:?}",
                    ran.events(),
                    ran.said
                );
            }
            // Confirmed means that the field holds it.
            if ran
                .said
                .as_ref()
                .is_ok_and(|said| said["confirmed"] == true)
            {
                let held = if number == NAME {
                    let field = if elsewhere { NOTES } else { NAME };
                    ran.element(field).text == Some("new".into())
                } else {
                    [12.0, 5.0, 2026.0]
                        .into_iter()
                        .enumerate()
                        .all(|(at, value)| ran.element(DATE + 1 + at).number == Some(value))
                };
                assert!(held, "{number} {at}: {:?}", ran.said);
            }
        }
    }
}

/// A dialog that opens while the click is on its way took it, and then counted
/// as what the click had done.
#[test]
fn a_dialog_that_opens_on_the_way_refuses_the_input() {
    for input in inputs() {
        let (_, looked) = run(&page(), input.clone()).questions();
        for at in 1..=looked {
            let world = page();
            world.change_at(at, alert);
            let ran = run(&world, input.clone());
            assert!(
                ran.events().is_empty(),
                "{input:?} {at}: {:?}",
                ran.events()
            );
            // Before the last look a step can stop for another reason, which
            // `act` adds the dialog to.
            if at == looked {
                assert_eq!(ran.refusal().reason.code, Code::DialogOpen, "{input:?}");
            }
        }
    }
    // One that opens after the click is what it did.
    let world = page();
    world.0.borrow_mut().clicked = Some(Box::new(alert));
    assert_eq!(run(&world, click(SAVE as u64)).answer()["confirmed"], true);
}

#[test]
fn escape_does_not_answer_a_question_of_the_browser() {
    let ask = |world: &Shared| world.0.borrow_mut().open_dialog("AXApplicationAlertDialog");
    let world = page();
    ask(&world);
    let ran = run(&world, press("Escape"));
    assert!(ran.events().is_empty());
    assert!(ran.refusal().message.contains("would answer it"));
    // It opens on the way.
    let (questions, _) = run(&page(), press("Escape")).questions();
    for at in 1..=questions {
        let world = page();
        world.change_at(at, |world| {
            world.open_dialog("AXApplicationAlertDialog");
        });
        let ran = run(&world, press("Escape"));
        let answered = |did: &&Did| matches!(did, Did::Typed(to, ..) if *to != Some(PAGE));
        assert!(!ran.events().iter().any(answered), "{at}: {:?}", ran.log);
    }
    // With the focus in the page, the page gets it.
    let world = page();
    ask(&world);
    world.0.borrow_mut().focus = Some(NAME);
    let ran = run(&world, press("Escape"));
    assert_eq!(
        ran.events(),
        [&Did::Typed(Some(NAME), ESCAPE, String::new())]
    );
}

/// A date picker can take the focus away from the field. Nothing was typed
/// then, the answer said that it was, and Enter followed.
#[test]
fn a_date_goes_only_into_the_field_its_ref_names() {
    let date = || typing(DATE as u64, "2026-12-05");
    let ran = run(&page(), date());
    assert_eq!(ran.answer()["confirmed"], true, "{:?}", ran.said);
    assert_eq!(ran.answer()["submitted"], true);
    assert_eq!(ran.element(DATE + 3).number, Some(2026.0));
    for other_date in [false, true] {
        let world = page();
        {
            let mut world = world.0.borrow_mut();
            let other = if other_date {
                add_date(&mut world, "Until", 360.0) + 1
            } else {
                NOTES
            };
            world.elements[DATE].focuses = Some(other);
        }
        // A press lands on a part of the field, which gives the focus away.
        for part in 1..=3 {
            world.0.borrow_mut().elements[DATE + part].focuses =
                Some(if other_date { DATE + 5 } else { NOTES });
        }
        let ran = run(&world, date());
        assert!(
            ran.refusal().message.contains("nothing was typed"),
            "{:?}",
            ran.said
        );
        let typed = |did: &&Did| matches!(did, Did::Typed(..));
        assert!(!ran.events().iter().any(typed), "{:?}", ran.events());
    }
}

#[test]
fn text_that_went_to_another_field_is_said_to_be_there() {
    let world = page();
    world.0.borrow_mut().elements[SAVE].focuses = Some(NOTES);
    let ran = run(&world, typing(SAVE as u64, "new"));
    assert_eq!(ran.element(NOTES).text.as_deref(), Some("new"));
    let note = ran.answer()["note"].as_str().unwrap();
    assert!(note.contains("another field than e1"), "{note}");
}

/// The box is hidden, and what the page shows for it has other controls in it
/// or beside it.
#[test]
fn a_hidden_box_is_ticked_and_nothing_beside_it() {
    let words = |text: &str, x: f64, y: f64| Thing {
        text: Some(text.to_owned()),
        ..element("AXStaticText", "", (x, y, 60.0, 16.0))
    };
    let hidden = |role, name, y| Thing {
        number: Some(0.0),
        ..element(role, name, (20.0, y, 1.0, 1.0))
    };
    // The first words of the label are a link.
    let world = page();
    let (link, box_of_it) = {
        let mut world = world.0.borrow_mut();
        let label = world.add(PAGE, element("AXGroup", "", (20.0, 400.0, 300.0, 20.0)));
        let ticked = world.add(label, hidden("AXCheckBox", "Terms accepted", 400.0));
        world.elements[label].ticks = Some(ticked);
        let link = world.add(label, element("AXLink", "Terms", (40.0, 400.0, 60.0, 16.0)));
        world.elements[link].url = Some("https://demo.example/terms");
        world.add(link, words("Terms", 40.0, 400.0));
        world.add(label, words("accepted", 110.0, 400.0));
        world.refs.insert(20, ticked);
        (link, ticked)
    };
    let ran = run(&world, click(20));
    assert_eq!(ran.element(box_of_it).number, Some(1.0), "{:?}", ran.said);
    assert!(!ran.world.0.borrow().busy);
    assert_eq!(ran.answer()["confirmed"], true);
    assert_ne!(ran.events(), [&Did::Pressed(Some(link))]);

    // Nothing says where the label is, and a button lies on the drawing.
    let world = page();
    let ticked = {
        let mut world = world.0.borrow_mut();
        let row = world.add(PAGE, element("AXGroup", "", (20.0, 400.0, 100.0, 20.0)));
        let ticked = world.add(row, hidden("AXCheckBox", "Choose this row", 400.0));
        world.add(
            row,
            element("AXButton", "Delete", (20.0, 400.0, 100.0, 20.0)),
        );
        world.refs.insert(20, ticked);
        ticked
    };
    let ran = run(&world, click(20));
    assert_eq!(
        ran.events(),
        [&Did::Typed(Some(ticked), SPACE, String::new())]
    );
    assert_eq!(ran.element(ticked).number, Some(1.0));

    // Each label is in front of its own box, and one says more than the other.
    let world = page();
    let boxes = {
        let mut world = world.0.borrow_mut();
        let group = world.add(PAGE, element("AXGroup", "", (0.0, 400.0, 400.0, 100.0)));
        ["Yes, always", "Yes"].map(|name| {
            let y = 400.0 + 30.0 * name.len() as f64 / 11.0;
            let text = world.add(group, words(name, 20.0, y));
            let radio = world.add(group, hidden("AXRadioButton", name, y));
            world.elements[text].ticks = Some(radio);
            let number = world.refs.len() as u64 + 20;
            world.refs.insert(number, radio);
            (number, radio)
        })
    };
    for (number, radio) in boxes {
        let ran = run(&world, click(number));
        assert_eq!(ran.answer()["confirmed"], true, "{:?}", ran.said);
        assert_eq!(ran.element(radio).number, Some(1.0));
        world.0.borrow_mut().elements[radio].number = Some(0.0);
        for (_, radio) in boxes {
            assert_eq!(ran.element(radio).number, Some(0.0), "{number}");
        }
    }

    // The words of one box are the first of another one's label, which is in
    // two pieces, and nothing says which of the two they belong to.
    let world = page();
    let [long, short] = {
        let mut world = world.0.borrow_mut();
        let group = world.add(PAGE, element("AXGroup", "", (0.0, 400.0, 400.0, 100.0)));
        let long = world.add(group, hidden("AXCheckBox", "News by mail", 400.0));
        for (piece, x) in [("News", 40.0), ("by mail", 110.0)] {
            let text = world.add(group, words(piece, x, 400.0));
            world.elements[text].ticks = Some(long);
        }
        let short = world.add(group, hidden("AXCheckBox", "News", 430.0));
        world.refs.insert(20, short);
        [long, short]
    };
    let ran = run(&world, click(20));
    assert_eq!(ran.element(long).number, Some(0.0), "{:?}", ran.said);
    assert_eq!(ran.element(short).number, Some(1.0));
}

/// A page can load by itself just then.
#[test]
fn a_load_after_an_input_confirms_only_a_link() {
    let loads = |world: &mut World| world.busy = true;
    let world = page();
    world.0.borrow_mut().clicked = Some(Box::new(loads));
    let ran = run(&world, click(SAVE as u64));
    assert_eq!(ran.answer()["ok"], true);
    assert_eq!(ran.answer()["confirmed"], false);
    let reason = ran.answer()["unconfirmed"].as_str().unwrap();
    assert!(reason.contains("wait until load"), "{reason}");

    let world = page();
    let link = Thing {
        url: Some("https://demo.example/next"),
        ..element("AXLink", "Next", (20.0, 400.0, 60.0, 16.0))
    };
    let link = world.0.borrow_mut().add(PAGE, link);
    world.0.borrow_mut().refs.insert(20, link);
    assert_eq!(run(&world, click(20)).answer()["confirmed"], true);

    // The same for a key.
    let world = page();
    let after = run(&page(), press("Enter")).questions().0 + 3;
    world.change_at(after, loads);
    let ran = run(&world, press("Enter"));
    assert_eq!(ran.answer()["confirmed"], false);
    assert!(
        ran.answer()["unconfirmed"]
            .as_str()
            .unwrap()
            .contains("wait until load")
    );
}

/// The second read of a large page can get further than the first.
#[test]
fn what_appeared_on_a_page_that_was_not_read_whole_is_not_certain() {
    let nodes = {
        let world = page();
        crate::browser_page::snapshot(world.item(PAGE), None)
            .unwrap()
            .0
            .nodes
    };
    let read = |count: usize| {
        let nodes = nodes.iter().take(count).cloned();
        (1..).zip(nodes).collect::<Vec<_>>()
    };
    let hover = || Input::Hover {
        target: Target::Ref(SAVE as u64),
    };
    for (cut, confirmed) in [
        ([false, false], true),
        ([true, false], false),
        ([false, true], false),
    ] {
        let world = page();
        world.0.borrow_mut().showing = vec![(read(1), cut[0]), (read(3), cut[1])];
        let ran = run(&world, hover());
        assert_eq!(ran.answer()["appeared"].as_array().unwrap().len(), 2);
        assert_eq!(ran.answer()["confirmed"], confirmed, "{:?}", ran.said);
    }
}

/// A page can open a popup as soon as the pointer is on something, and that
/// window then lies over it.
#[test]
fn a_popup_over_a_control_is_named_and_a_hover_says_that_the_pointer_moved() {
    let covered = |ran: &Ran| {
        let said = ran.refusal().to_string();
        assert!(said.contains("Another window of the browser"), "{said}");
        assert!(ran.events().is_empty(), "{:?}", ran.log);
        said.contains("No input was sent")
    };
    let popup = |world: &mut World| {
        world.showing = vec![(Vec::new(), false)];
        let page = element("AXWebArea", "Popup", (0.0, 0.0, 900.0, 900.0));
        world.add_window(BROWSER, page);
    };
    let world = page();
    popup(&mut world.0.borrow_mut());
    assert!(covered(&run(&world, click(SAVE as u64))));
    let hover = Input::Hover {
        target: Target::Ref(SAVE as u64),
    };
    let world = page();
    popup(&mut world.0.borrow_mut());
    assert!(!covered(&run(&world, hover)));
}
