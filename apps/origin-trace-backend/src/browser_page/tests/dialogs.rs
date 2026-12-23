//! Which open windows are dialogs of the page, read from the trees Chromium
//! 157 and macOS show for them.
use super::*;

const AREA: (f64, f64, f64, f64) = (0.0, 0.0, 100.0, 40.0);

fn button(name: &'static str) -> Fake {
    node("AXButton", name, AREA)
}
fn with(role: &'static str, subrole: Option<&'static str>, children: Vec<Fake>) -> Fake {
    Fake {
        subrole,
        children,
        ..node(role, "", AREA)
    }
}
/// A script dialog of the page, in a window beside the page's own.
fn script_dialog(title: &'static str, body: Vec<Fake>, buttons: Vec<Fake>) -> Fake {
    let heading = node("AXHeading", title, AREA);
    let mut children = vec![heading, with("AXScrollArea", None, body)];
    children.extend(buttons);
    let mut root = with("AXGroup", Some("AXApplicationDialog"), children);
    root.name = title;
    let mut window = with("AXWindow", Some("AXUnknown"), vec![root]);
    window.name = title;
    window
}
fn hosts() -> Vec<String> {
    vec!["127.0.0.1:8471".into(), "widget.example".into()]
}
fn read(window: &Fake) -> Option<Dialog<Fake>> {
    read_dialog(window, &hosts())
}
fn name(button: &Option<Fake>) -> Option<&'static str> {
    button.as_ref().map(|button| button.name)
}

#[test]
fn script_dialogs_name_their_kind_and_their_own_buttons() {
    let title = "127.0.0.1:8471 says";
    let alert = read(&script_dialog(
        title,
        vec![text("Saved.", AREA)],
        vec![button("OK")],
    ))
    .unwrap();
    assert_eq!(alert.kind, DialogKind::Alert);
    assert_eq!(
        (name(&alert.accept), name(&alert.dismiss)),
        (Some("OK"), None)
    );

    // Buttons are told apart by their order, so another language reads alike.
    let confirm = read(&script_dialog(
        title,
        vec![text("Supprimer ?", AREA)],
        vec![button("Annuler"), button("D\u{2019}accord")],
    ))
    .unwrap();
    assert_eq!(confirm.kind, DialogKind::Confirm);
    assert_eq!(name(&confirm.accept), Some("D\u{2019}accord"));
    assert_eq!(name(&confirm.dismiss), Some("Annuler"));

    let mut field = node("AXTextField", "Your name?", AREA);
    field.value = Some("Ada");
    let prompt = read(&script_dialog(
        "An embedded page at widget.example says",
        vec![field],
        vec![button("Cancel"), button("OK")],
    ))
    .unwrap();
    assert_eq!(prompt.kind, DialogKind::Prompt);
    assert!(prompt.field.is_some());
    // The message and the proposed answer are page text.
    assert_eq!(
        prompt.document(false),
        json!({"kind": "prompt", "title": "An embedded page at widget.example says"})
    );
    let full = prompt.document(true);
    assert_eq!(full["message"], "Your name?");
    assert_eq!(full["default_text"], "Ada");
}

#[test]
fn the_question_before_leaving_uses_the_buttons_macos_names() {
    let mut alert = with(
        "AXWindow",
        Some("AXDialog"),
        vec![
            node("AXImage", "", AREA),
            text("Reload site?", AREA),
            text("Changes you made may not be saved.", AREA),
            button("Cancel"),
            button("Reload"),
        ],
    );
    alert.modal = true;
    alert.named = vec![button("Reload"), button("Cancel")];
    let dialog = read(&alert).unwrap();
    assert_eq!(dialog.kind, DialogKind::BeforeUnload);
    assert_eq!(name(&dialog.accept), Some("Reload"));
    assert_eq!(name(&dialog.dismiss), Some("Cancel"));
    assert_eq!(
        dialog.document(true),
        json!({"kind": "beforeunload",
            "message": "Reload site? Changes you made may not be saved."})
    );
    // While it is open the browser's own window reports the same subrole.
    alert.modal = false;
    assert!(read(&alert).is_none());
    // An alert macOS names no buttons for is not one to answer.
    alert.modal = true;
    alert.named.clear();
    assert_eq!(read(&alert).unwrap().kind, DialogKind::Browser);
    // Its window is only ever titled "alert", so what it asks is in the text.
    assert_eq!(
        read(&alert).unwrap().document(true)["message"],
        "Reload site? Changes you made may not be saved."
    );
    assert!(read(&alert).unwrap().document(false)["message"].is_null());
}

#[test]
fn dialogs_of_the_browser_itself_are_named_and_never_taken_for_the_pages() {
    let browser = |window: &Fake| {
        let dialog = read(window).unwrap();
        assert_eq!(dialog.kind, DialogKind::Browser);
        assert!(!dialog.kind.is_from_page());
        assert!(dialog.accept.is_none() && dialog.dismiss.is_none());
        dialog.title
    };
    // A permission request names the page, but is an alert with links.
    let title = "127.0.0.1:8471 wants to";
    let mut permission = script_dialog(
        title,
        vec![text("Know your location", AREA)],
        vec![button("Allow"), button("Block")],
    );
    permission.children[0].subrole = Some("AXApplicationAlertDialog");
    assert_eq!(browser(&permission), title);
    assert_eq!(
        read(&permission).unwrap().document(true)["message"],
        "Know your location"
    );
    // A sign-in has a password field.
    let mut secret = node("AXTextField", "Password", AREA);
    secret.subrole = Some("AXSecureTextField");
    browser(&script_dialog(
        "127.0.0.1:8471 says",
        vec![node("AXTextField", "Username", AREA), secret],
        vec![button("Cancel"), button("Sign in")],
    ));
    // A request to open another app offers a menu, or names no host.
    browser(&script_dialog(
        "127.0.0.1:8471 says",
        vec![node("AXPopUpButton", "App", AREA)],
        vec![button("Cancel"), button("Open")],
    ));
    browser(&script_dialog(
        "Open Calculator?",
        vec![text("A site wants to open this.", AREA)],
        vec![button("Cancel"), button("Open Calculator")],
    ));
    // The question where to save a download is a sheet on the browser's window,
    // as a file picker is. The sheet names itself, and the window is not named
    // for it.
    let mut sheet = with("AXSheet", None, vec![button("Cancel"), button("Save")]);
    sheet.name = "save";
    let mut standard = with("AXWindow", Some("AXStandardWindow"), vec![sheet]);
    standard.name = "Demo";
    assert_eq!(browser(&standard), "save");
    assert_eq!(
        read(&standard).unwrap().document(true),
        json!({"kind": "browser", "title": "save", "holds_window": true, "message": ""})
    );
    // The browser's own window is no dialog.
    standard.children.clear();
    assert!(read(&standard).is_none());
}

#[test]
fn a_page_and_its_frames_give_the_hosts_a_dialog_can_name() {
    let mut page = page();
    page.url = Some("http://127.0.0.1:8471/login");
    assert_eq!(page_hosts(page, None), hosts());
}

/// macOS asks about the windows of an earlier crash in an alert over the whole
/// browser. Inputs and the reload command were sent to it, dropped, and
/// answered as done.
#[test]
fn an_alert_over_the_browser_holds_every_input_and_menu_command() {
    let input = |body: Value| {
        native_input::parse_on(&body, native_input::Surface::Browser).expect("a valid input")
    };
    let click = input(json!({"action": "click", "ref": "e1"}));
    let wheel = input(json!({"action": "scroll", "dx": 0, "dy": 100}));
    let escape = input(json!({"action": "press", "key": "Escape"}));
    let held = |dialog: &Dialog<Fake>, input: Option<&native_input::Input>| {
        native_input::held_by(dialog, input, true).map(|error| error.to_string())
    };

    let question = "The last time you opened Demo, it unexpectedly quit while reopening windows.";
    let mut alert = with(
        "AXWindow",
        Some("AXDialog"),
        vec![
            node("AXImage", "", AREA),
            text(question, AREA),
            button("Reopen"),
            button("Don\u{2019}t Reopen"),
        ],
    );
    alert.name = "alert";
    alert.modal = true;
    let alert = read(&alert).unwrap();
    assert_eq!(
        alert.document(true),
        json!({"kind": "browser", "title": "alert", "holds_browser": true, "message": question})
    );
    assert_eq!(
        alert.document(false),
        json!({"kind": "browser", "title": "alert", "holds_browser": true})
    );
    for work in [None, Some(&click), Some(&wheel)] {
        let said = held(&alert, work).expect("nothing gets through the alert");
        assert!(said.contains("so nothing was sent"), "{said}");
    }
    assert!(held(&alert, Some(&escape)).is_none());

    // A sheet holds its own window, where only the wheel still works.
    let sheet = with("AXSheet", None, vec![button("Cancel")]);
    let sheet = read(&with("AXWindow", Some("AXStandardWindow"), vec![sheet])).unwrap();
    for work in [None, Some(&click)] {
        let said = held(&sheet, work).expect("the box takes it");
        assert!(said.contains("Back, Forward and Reload"), "{said}");
    }
    for work in [Some(&wheel), Some(&escape)] {
        assert!(held(&sheet, work).is_none());
    }
}
