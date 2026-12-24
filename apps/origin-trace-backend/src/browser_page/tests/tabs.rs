//! The browser's tabs and popup windows, what the page in front shows, and
//! what an action says about them.
use super::*;

fn tab(name: &'static str, selected: bool) -> Fake {
    Fake {
        subrole: Some("AXTabButton"),
        number: Some(if selected { 1.0 } else { 0.0 }),
        children: vec![node("AXButton", "Close", (0.0, 0.0, 10.0, 10.0))],
        ..node("AXRadioButton", name, (0.0, 0.0, 200.0, 30.0))
    }
}

fn web(title: &'static str, url: &'static str, loaded: Option<bool>) -> Fake {
    Fake {
        url: Some(url),
        loaded,
        ..node("AXWebArea", title, (0.0, 100.0, 800.0, 600.0))
    }
}

/// A window with a tab strip.
fn window(tabs: Vec<Fake>, shown: Vec<Fake>) -> Fake {
    let mut strip = node("AXTabGroup", "", (0.0, 0.0, 800.0, 30.0));
    strip.children = tabs;
    let mut root = popup("Demo - Brave", shown);
    root.children.insert(0, strip);
    root
}

/// A window with a toolbar alone, as `window.open` with a size opens.
fn popup(name: &'static str, shown: Vec<Fake>) -> Fake {
    let mut root = node("AXWindow", name, (0.0, 0.0, 800.0, 700.0));
    root.children = vec![node("AXToolbar", "", (0.0, 30.0, 800.0, 40.0))];
    root.children.extend(shown);
    root
}

fn listed(windows: Vec<Fake>, front: usize) -> Open<Fake> {
    let windows = windows.into_iter().map(|window| (window, Some(false)));
    listed_while(windows.collect(), front)
}
/// Each window with whether its tab loads something.
fn listed_while(windows: Vec<(Fake, Option<bool>)>, front: usize) -> Open<Fake> {
    let windows = windows.into_iter().map(|(node, busy)| Window {
        view: read_window(node.clone(), None),
        node,
        busy,
    });
    open(windows.collect(), front, &mut Titles::new())
}

/// Holds what `document` says to its contract.
fn checked(schema: &str, document: &Value, action: &str) {
    let mut document = document.clone();
    document["action"] = json!(action);
    if schema == "BrowserActionResult" {
        document["events_after"] = json!("7");
    }
    if schema == "BrowserTabs" {
        document["pages_awaited"] = json!(0);
    }
    crate::validation::schema(schema, &document, 500).unwrap();
}

/// What a window of one tab says its page is, while nothing loads.
fn state_of(shown: Vec<Fake>) -> Sight {
    state_while(shown, Some(false))
}
fn state_while(shown: Vec<Fake>, busy: Option<bool>) -> Sight {
    read_window(window(vec![tab("Demo", true)], shown), None).sight(busy)
}
/// The address bar with its field and one button beside it.
fn address_bar(
    address: &'static str,
    button: &'static str,
    class: &'static [&'static str],
) -> Fake {
    let area = (0.0, 40.0, 400.0, 30.0);
    let mut bar = node("AXGroup", "", area);
    bar.subrole = Some("AXApplicationGroup");
    bar.children = vec![
        Fake {
            classes: class,
            ..node("AXButton", button, area)
        },
        Fake {
            value: Some(address),
            ..node("AXTextField", "Address and search bar", area)
        },
    ];
    bar
}

#[test]
fn the_tab_strip_is_the_browsers_never_the_pages() {
    let mut group = node("AXGroup", "Research", (0.0, 0.0, 400.0, 30.0));
    group.children = vec![tab("Second", true)];
    // A page's own tab list is never the browser's.
    let mut page_tabs = node("AXTabGroup", "", (0.0, 100.0, 800.0, 30.0));
    page_tabs.children = (0..5).map(|_| tab("Page tab", false)).collect();
    let mut page = web("Second", "https://demo.example/", Some(true));
    page.children = vec![page_tabs];
    let new_tab = node("AXButton", "New Tab", (0.0, 0.0, 30.0, 30.0));
    let tabs = listed(
        vec![window(
            vec![tab("First", false), group, tab("Third", false), new_tab],
            vec![page],
        )],
        0,
    );
    assert_eq!(close_button(&tabs.entries[0].node).unwrap().name, "Close");
    // The audio indicator is a button in the tab too, and is never
    // pressed for the close button, wherever it sits.
    let button = |name: &'static str| node("AXButton", name, (0.0, 0.0, 10.0, 10.0));
    let tab_with = |children: Vec<Fake>| Fake {
        subrole: Some("AXTabButton"),
        children,
        ..node("AXRadioButton", "Playing", (0.0, 0.0, 200.0, 30.0))
    };
    assert!(close_button(&tab_with(vec![button("Mute tab")])).is_none());
    assert!(close_button(&tab_with(vec![button("Closed captions")])).is_none());
    for (children, name) in [
        (vec![button("Schließen"), button("Mute tab")], "Schließen"),
        (vec![button("Close tab"), button("Mute tab")], "Close tab"),
        (
            vec![
                Fake {
                    subrole: Some("AXCloseButton"),
                    ..button("x")
                },
                button("Mute tab"),
            ],
            "x",
        ),
        (
            vec![
                Fake {
                    identifier: Some("TabCloseButton"),
                    ..button("")
                },
                button("Mute tab"),
            ],
            "",
        ),
    ] {
        assert_eq!(close_button(&tab_with(children)).unwrap().name, name);
    }
    let document = tabs.document();
    checked("BrowserTabs", &document, "tabs");
    let titles = document["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tab| tab["title"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(titles, ["First", "Second", "Third"]);
    assert_eq!(document["ok"], true);
    assert_eq!(document["active_index"], 1);
    assert_eq!(document["active_title"], "Second");
    assert_eq!(document["active_popup"], false);
    assert!(document.get("note").is_none());
    assert_eq!(document["tabs"][1]["url"], "https://demo.example/");
    assert!(document["tabs"][0].get("url").is_none());
    assert_eq!(document["tab_count"], 3);
    assert_eq!(document["page_state"], "loaded");
}

#[test]
fn a_popup_window_is_listed_beside_the_tabs_and_says_it_is_in_front() {
    let opener = window(
        vec![tab("Home", false), tab("Shop", true)],
        vec![web("Shop", "https://shop.example/", Some(true))],
    );
    let pay = popup(
        "Pay now - Brave",
        vec![web("Pay now", "https://pay.example/", Some(true))],
    );
    let tabs = listed(vec![opener.clone(), pay.clone()], 1);
    let document = tabs.document();
    checked("BrowserTabs", &document, "tabs");
    assert_eq!(document["active_index"], 2);
    assert_eq!(document["active_title"], "Pay now");
    assert_eq!(document["active_popup"], true);
    assert_eq!(document["url"], "https://pay.example/");
    let note = document["note"].as_str().unwrap();
    assert!(note.contains("switch_tab") && note.contains("close_tab"));
    assert_eq!(document["tabs"][2]["popup"], true);
    assert_eq!(document["tabs"][2]["window"], 1);
    // The opener's tab is still selected in its window, but not in front.
    assert_eq!(document["tabs"][1]["active"], false);
    assert_eq!(document["tabs"][1]["url"], "https://shop.example/");
    assert!(tabs.entries[1].selected);
    // With the opener in front the numbers stay and only the active one moves.
    let document = listed(vec![opener, pay], 0).document();
    assert_eq!(document["active_index"], 1);
    assert_eq!(document["active_popup"], false);
    assert_eq!(document["url"], "https://shop.example/");
    assert_eq!(document["tabs"][2]["title"], "Pay now");
    // Before its page has a title the window's own name stands in for it.
    let blank = listed(vec![popup("Sign in - Brave", vec![])], 0);
    assert_eq!(blank.entries[0].title, "Sign in");
    // Developer tools have neither tabs nor a toolbar.
    let mut tools = popup("DevTools", vec![]);
    tools.children.clear();
    assert!(!read_window(tools, None).is_listed());
}

#[test]
fn a_window_read_in_part_never_says_what_is_gone() {
    let whole = window(vec![tab("Home", true)], vec![]);
    assert!(read_window(whole.clone(), None).is_complete());
    assert!(!read_window(whole, Some(std::time::Instant::now())).is_complete());
}

#[test]
fn a_tab_without_a_readable_page_says_why_and_what_to_do() {
    let url = "https://demo.example/";
    let area = (0.0, 100.0, 800.0, 600.0);
    let mut crash = node("AXGroup", "Aw, Snap!", area);
    crash.subrole = Some("AXApplicationDialog");
    crash.children = vec![
        text("Something went wrong.", area),
        node("AXButton", "Reload", area),
        node("AXLink", "Learn more", area),
    ];
    // A sign-in is drawn over the browser's empty page in place of one.
    let mut secret = node("AXTextField", "Password", area);
    secret.subrole = Some("AXSecureTextField");
    let mut sign_in = node("AXGroup", "Sign in", area);
    sign_in.subrole = Some("AXApplicationDialog");
    sign_in.children = vec![node("AXTextField", "Username", area), secret];
    // Another box of the browser's own, such as one that asks which app to
    // open, says nothing about the page.
    let mut asks = node("AXGroup", "Open Calculator?", area);
    asks.subrole = Some("AXApplicationDialog");
    asks.children = vec![node("AXPopUpButton", "App", area)];
    for (shown, state, next, failed) in [
        (vec![], PageState::Blank, "navigate", false),
        (
            vec![
                sign_in,
                web("", "chrome-error://chromewebdata/", Some(true)),
            ],
            PageState::SignIn,
            "answer_dialog",
            false,
        ),
        (
            vec![asks, web("Demo", url, Some(true))],
            PageState::Loaded,
            "",
            false,
        ),
        (
            vec![web("Demo", url, Some(false))],
            PageState::Loading,
            "wait until load",
            false,
        ),
        (
            vec![web("Demo", url, Some(true))],
            PageState::Loaded,
            "",
            false,
        ),
        (
            vec![web("demo", "chrome-error://chromewebdata/", Some(true))],
            PageState::NetworkError,
            "reload",
            true,
        ),
        (vec![crash], PageState::Crashed, "reload", true),
        (
            vec![web("New Tab", "chrome://newtab/", Some(true))],
            PageState::BrowserPage,
            "navigate",
            false,
        ),
        (
            vec![web("", "about:blank", Some(true))],
            PageState::Blank,
            "navigate",
            false,
        ),
    ] {
        let sight = state_of(shown);
        assert_eq!(sight.state, state);
        assert_eq!(state.failed(), failed);
        assert!(state.explained().contains(next), "{state:?}");
        assert!(!state.explained().contains("open_url"), "{state:?}");
        // Only a website's address is a page's.
        assert_eq!(
            sight.url.is_some(),
            state == PageState::Loaded || sight.loaded.is_some()
        );
    }
    // While the tab loads something none of them is what it ends as.
    for shown in [
        vec![],
        vec![web("", "about:blank", Some(true))],
        vec![web("New Tab", "chrome://newtab/", Some(true))],
        vec![web("", "chrome-error://chromewebdata/", Some(true))],
        vec![web("Demo", url, Some(true))],
    ] {
        let sight = state_while(shown, Some(true));
        assert_eq!(sight.state, PageState::Loading);
        assert_eq!(sight.loading(), Some(true));
        assert!(sight.finished() != Some(true));
        assert!(sight.explained().contains("wait until load"));
        assert!(sight.explained().contains("press Escape"));
    }
    // When nothing tells whether it does, nobody hears that nothing comes.
    for shown in [
        vec![],
        vec![web("", "about:blank", Some(true))],
        vec![web("Demo", url, Some(true))],
    ] {
        let sight = state_while(shown, None);
        assert_eq!(sight.state, PageState::Unknown);
        assert_eq!((sight.loading(), sight.finished()), (None, None));
        assert!(sight.explained().contains("not known"));
        assert!(sight.explained().contains("wait until load"));
    }
    // A page that says itself that it has not finished loads.
    let unfinished = state_while(vec![web("Demo", url, Some(false))], None);
    assert_eq!(unfinished.state, PageState::Loading);
    assert_eq!(unfinished.loading(), Some(true));
    // The page that is still shown can be used until the next one answers.
    let old = state_while(vec![web("Demo", url, Some(true))], Some(true));
    assert!(old.explained().contains("page shown can be read"));
}

#[test]
fn a_look_that_the_end_cut_short_does_not_say_that_the_tab_is_blank() {
    let shown = || {
        let page = web("New Tab", "chrome://newtab/", Some(true));
        window(vec![tab("New Tab", true)], vec![page])
    };
    let state = |deadline| look(shown(), Some(false), deadline).map(|sight| sight.state);
    assert_eq!(state(None), Some(PageState::BrowserPage));
    assert_eq!(state(Some(std::time::Instant::now())), None);
}

/// The browser's reload button with its tooltip, between two other ones.
fn toolbar(tooltip: &'static str) -> Fake {
    let button = |classes, described| Fake {
        classes,
        described,
        ..node("AXButton", "Reload", (0.0, 30.0, 30.0, 30.0))
    };
    let mut bar = node("AXToolbar", "", (0.0, 30.0, 800.0, 40.0));
    bar.children = vec![
        button(&["ToolbarButton"], Some("Click to go back")),
        button(&["ReloadButton"], Some(tooltip)),
        button(&["ToolbarButton"], None),
    ];
    bar
}

#[test]
fn the_reload_button_says_whether_the_tab_of_its_window_loads() {
    let says = |tooltip| {
        let mut root = window(vec![tab("Demo", true)], vec![]);
        root.children[1] = toolbar(tooltip);
        loads(&reload_button(root, None).unwrap())
    };
    assert_eq!(says("Stop loading this page"), Some(true));
    assert_eq!(says("Reload this page"), Some(false));
    // With developer tools open.
    let more = "Reload this page, hold to see more options";
    assert_eq!(says(more), Some(false));
    assert_eq!(says("Seite nicht weiter laden"), Some(true));
    assert_eq!(says("Diese Seite neu laden"), Some(false));
    assert_eq!(says("このページの読み込みを停止します"), Some(true));
    // Words the browser of today does not use there say nothing.
    assert_eq!(says("Stop"), None);
    assert_eq!(says(""), None);
    // A popup window has no such button, and one in a page is the page's.
    assert!(reload_button(popup("Pay - Brave", vec![]), None).is_none());
    let mut page = web("Demo", "https://demo.example/", Some(true));
    page.children = vec![toolbar("Stop loading this page")];
    assert!(reload_button(popup("Pay - Brave", vec![page]), None).is_none());
    let whole = popup("Demo - Brave", vec![toolbar("Reload this page")]);
    assert!(reload_button(whole, Some(std::time::Instant::now())).is_none());
}

#[test]
fn a_disabled_stop_command_says_nothing_of_an_app_that_is_behind() {
    let command = |enabled, in_front| Some(Command { enabled, in_front });
    // The button is asked first, and alone when it answers.
    for loads in [true, false] {
        let unasked = || panic!("the button had answered");
        assert_eq!(busy(Some(loads), unasked, || None), Some(loads));
    }
    let popup = |command, awaited| busy(None, || command, || awaited);
    assert_eq!(popup(command(true, true), Some(0)), Some(true));
    assert_eq!(popup(command(false, true), Some(3)), Some(false));
    // macOS disables every command of an app behind another one. Then the
    // record tells when no tab at all waits for a page.
    for command in [command(false, false), None] {
        assert_eq!(popup(command, Some(0)), Some(false));
        assert_eq!(popup(command, Some(1)), None);
        assert_eq!(popup(command, None), None);
    }
    let back = History::Back.disabled(true);
    assert!(back.contains("no page to go to"), "{back}");
    let behind = History::Back.disabled(false);
    assert!(!behind.contains("no page"), "{behind}");
    assert!(behind.contains("Another app"), "{behind}");
}

#[test]
fn each_window_says_whether_its_own_tab_loads() {
    let url = "https://demo.example/";
    let shop = |loaded| {
        window(
            vec![tab("Behind", false), tab("Shop", true)],
            vec![web("Shop", url, loaded)],
        )
    };
    let pay = popup("Pay - Brave", vec![web("Pay", url, Some(true))]);
    let windows = vec![
        (shop(Some(true)), Some(true)),
        (shop(Some(true)), Some(false)),
        (pay.clone(), None),
        (popup("Slow - Brave", vec![]), None),
    ];
    let document = listed_while(windows, 2).document();
    checked("BrowserTabs", &document, "tabs");
    let tabs = document["tabs"].as_array().unwrap();
    let loading = tabs.iter().map(|tab| &tab["loading"]).collect::<Vec<_>>();
    let (yes, no, unknown) = (&json!(true), &json!(false), &Value::Null);
    // The browser says nothing of a tab behind another one.
    assert_eq!(loading, [unknown, yes, unknown, no, unknown, unknown]);
    assert_eq!(document["page_state"], "unknown");
    assert_eq!(document["loaded"], Value::Null);
    assert_eq!(document["url"], url);
}

#[test]
fn the_address_bar_has_the_address_after_a_step_back_and_the_blocked_mark() {
    const MARK: &[&str] = &["ContentSettingImageView"];
    let shown = |bar: Fake, busy| {
        let page = web("Demo", "https://demo.example/spa?step=2", Some(true));
        let mut root = window(vec![tab("Demo", true)], vec![page]);
        root.children[1].children = vec![bar];
        listed_while(vec![(root, busy)], 0).document()
    };
    let blocked = "Pop-ups were blocked on this page.";
    let document = shown(address_bar("demo.example/spa", blocked, MARK), Some(false));
    checked("BrowserTabs", &document, "tabs");
    assert_eq!(document["url"], "https://demo.example/spa");
    assert_eq!(document["tabs"][0]["url"], "https://demo.example/spa");
    assert_eq!(document["browser_marks"], json!([blocked]));
    // Another button there is no mark, and an address on its way is not the
    // page's.
    let other = shown(
        address_bar("demo.example/next", "Site", &["Other"]),
        Some(true),
    );
    assert_eq!(other["url"], "https://demo.example/spa?step=2");
    assert!(other.get("browser_marks").is_none());
}

#[test]
fn an_opened_page_that_failed_did_not_work() {
    let opened = |kept, state, url| {
        let mut result = json!({"ok": true, "opened": "new_tab", "capture_observed": true});
        note_opened(&mut result, kept, state, url);
        checked("BrowserActionResult", &result, "new_tab");
        checked("SessionActionResult", &result, "open_url");
        result["previous_tab_closed"] = json!(kept.is_none());
        result["previous_tab_kept"] = json!(kept);
        checked("BrowserActionResult", &result, "navigate");
        result
    };
    let good = opened(None, Some(PageState::Loaded), Some("https://demo.example/"));
    assert_eq!(good["ok"], true);
    assert_eq!(good["confirmed"], true);
    assert_eq!(good["url"], "https://demo.example/");
    assert_eq!(good["page_state"], "loaded");
    assert!(good.get("unconfirmed").is_none());
    let dead = opened(None, Some(PageState::NetworkError), None);
    assert_eq!(dead["ok"], false);
    assert_eq!(dead["confirmed"], false);
    assert_eq!(dead["page_state"], "network_error");
    assert!(
        dead["unconfirmed"]
            .as_str()
            .unwrap()
            .contains("own error page")
    );
    // One that takes its time has not failed.
    let slow = opened(None, Some(PageState::Loading), None);
    assert_eq!(slow["ok"], true);
    assert_eq!(slow["confirmed"], false);
    for (kept, says) in [
        ("dialog_open", "answer_dialog"),
        ("new_tab_not_seen", "not seen to open"),
        ("accessibility_unavailable", "could not be read"),
        ("no_close_button", "another one is in front"),
    ] {
        let result = opened(Some(kept), None, None);
        assert_eq!(result["confirmed"], false);
        assert_eq!(result["page_state"], Value::Null);
        let why = result["unconfirmed"].as_str().unwrap();
        assert!(why.contains(says), "{why}");
    }
}

#[test]
fn tabs_that_changed_confirm_what_was_sent_and_say_which_is_in_front() {
    let place = listed(vec![popup("Pay - Brave", vec![])], 0).place();
    let mut click = json!({"ok": true, "action": "click", "x": 1, "y": 1,
        "confirmed": false, "unconfirmed": "?"});
    note_tabs(&mut click, place.clone());
    checked("BrowserActionResult", &click, "click");
    assert_eq!(click["ok"], true);
    assert_eq!(click["confirmed"], true);
    assert!(click.get("unconfirmed").is_none());
    assert_eq!(click["tabs_changed"], true);
    assert_eq!(click["active_title"], "Pay");
    assert_eq!(click["active_popup"], true);
    // The first of two clicks opened a tab, and the second was not sent.
    let mut cut = json!({"ok": false, "action": "click", "x": 1, "y": 1,
        "confirmed": false, "unconfirmed": "the second was not"});
    note_tabs(&mut cut, place.clone());
    checked("BrowserActionResult", &cut, "click");
    assert_eq!(
        (&cut["ok"], &cut["confirmed"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(cut["unconfirmed"], "the second was not");
    assert_eq!(cut["tabs_changed"], true);
    assert!(cut["note"].as_str().unwrap().contains("meanwhile"));
    // Whether typed text is in its field is for the field to say.
    let mut typed = json!({"ok": false, "action": "type", "characters": 3,
        "confirmed": false, "unconfirmed": "?"});
    note_tabs(&mut typed, place);
    checked("BrowserActionResult", &typed, "type");
    assert_eq!(typed["ok"], false);
    assert_eq!(typed["confirmed"], false);
    assert_eq!(typed["tabs_changed"], true);
}

#[test]
fn a_page_paused_in_the_debugger_is_said_beside_any_other_note() {
    let mut click = json!({"ok": true, "x": 1, "y": 1, "confirmed": true});
    note_paused(&mut click);
    assert_eq!(click["debugger_paused"], true);
    assert!(click["note"].as_str().unwrap().contains("resume"));
    checked("BrowserActionResult", &click, "click");
    note_tabs(
        &mut click,
        listed(vec![popup("Pay - Brave", vec![])], 0).place(),
    );
    note_paused(&mut click);
    let note = click["note"].as_str().unwrap();
    assert!(note.contains("popup window") && note.contains("resume"));
    checked("BrowserActionResult", &click, "click");
}

#[test]
fn a_history_command_says_what_followed_it() {
    let while_busy = |url: &'static str, loaded, document, busy| {
        let page = Fake {
            identity: Some(document),
            ..web("Demo", url, Some(loaded))
        };
        state_while(vec![page], Some(busy))
    };
    let page = |url: &'static str, loaded, document| while_busy(url, loaded, document, false);
    let own = page("chrome://newtab/", true, 9);
    let first = page("https://demo.example/", true, 1);
    // Another address in the same document, the same one loaded again, and a
    // page of the browser.
    assert!(first.moved(&page("https://demo.example/2", true, 1)));
    assert!(first.moved(&page("https://demo.example/", true, 2)));
    assert!(first.moved(&own) && own.moved(&first));
    assert!(own.moved(&page("chrome://newtab/", true, 10)));
    // The same page, a first load that ends, a timer that fills a frame of it,
    // and a moment without a page.
    assert!(!first.moved(&first.clone()) && !own.moved(&own.clone()));
    assert!(!page("https://demo.example/", false, 1).moved(&first));
    assert!(!first.moved(&page("https://demo.example/", false, 1)));
    assert!(!first.moved(&state_of(Vec::new())));
    // The old page stays until the server of the next one answers.
    let waits = while_busy("https://demo.example/", true, 1, true);
    assert!(first.began_to_load(&waits) && !first.moved(&waits));
    assert!(!waits.began_to_load(&waits) && !first.began_to_load(&first));

    let result = |action: &str, before: &Sight, followed| {
        let mut result = json!({"ok": true, "action": action, "pressed": true});
        note_followed(&mut result, Some(before), followed);
        let mut document = result.clone();
        document["events_after"] = json!("7");
        crate::validation::schema("BrowserActionResult", &document, 500).unwrap();
        result
    };
    let moved = result("reload", &first, Followed::Navigation);
    assert_eq!(moved["confirmed"], true);
    assert!(moved.get("unconfirmed").is_none());
    for (action, before, followed, said) in [
        (
            "reload",
            &first,
            Followed::Nothing,
            "no navigation followed",
        ),
        ("back", &own, Followed::Nothing, "no navigation followed"),
        ("reload", &own, Followed::Nothing, "is not known"),
        (
            "back",
            &first,
            Followed::Requested,
            "another tab can have asked",
        ),
        ("back", &first, Followed::Asked, "answer_dialog"),
    ] {
        let result = result(action, before, followed);
        assert_eq!(result["confirmed"], false, "{action}");
        let reason = result["unconfirmed"].as_str().unwrap();
        assert!(reason.contains(said), "{action}: {reason}");
    }
}

/// A reload is answered with what became of its page, and the page from before
/// is not taken for it while the server has not answered.
#[test]
fn a_history_command_says_what_the_page_it_went_to_shows() {
    let page = |url: &str, state| Sight {
        state,
        url: (!url.is_empty()).then(|| url.to_owned()),
        loaded: (!url.is_empty()).then_some(state == PageState::Loaded),
        busy: None,
        document: None,
    };
    let old = page("https://demo.example/", PageState::Loaded);
    let loading = page("https://demo.example/", PageState::Loading);
    let other = page("https://demo.example/2", PageState::Loaded);
    let crashed = page("", PageState::Crashed);
    let refused = page("", PageState::NetworkError);
    // The same page, while nothing tells whether the next one is on its way.
    let unsure = Sight {
        state: PageState::Unknown,
        busy: None,
        ..old.clone()
    };
    use PageState::{Crashed, Loaded, NetworkError};
    for (name, before, seen, expected) in [
        (
            "loads again",
            &old,
            vec![(&old, false), (&loading, false), (&old, false)],
            Some(Loaded),
        ),
        (
            "loads too fast to be seen",
            &old,
            vec![(&old, false), (&old, true)],
            Some(Loaded),
        ),
        (
            "comes from memory",
            &old,
            vec![(&other, true)],
            Some(Loaded),
        ),
        (
            "dies on the page",
            &old,
            vec![(&old, false), (&crashed, false)],
            Some(Crashed),
        ),
        (
            "its server is gone",
            &old,
            vec![(&old, false), (&refused, true)],
            Some(NetworkError),
        ),
        (
            "waits for its server on a crashed tab",
            &crashed,
            vec![(&crashed, false), (&crashed, false)],
            None,
        ),
        (
            "dies again",
            &crashed,
            vec![(&crashed, false), (&crashed, true)],
            Some(Crashed),
        ),
        ("is slow", &old, vec![(&old, false), (&loading, true)], None),
        (
            "stays, though that was not known for a moment",
            &old,
            vec![(&unsure, false), (&old, false)],
            None,
        ),
        (
            "may be the old one still",
            &old,
            vec![(&old, false), (&unsure, true)],
            None,
        ),
    ] {
        let mut arriving = Arriving::after(Some(before.clone()));
        let last = seen.len() - 1;
        for (at, (now, answered)) in seen.into_iter().enumerate() {
            let state = arriving.see(now, answered);
            assert_eq!(state, expected.filter(|_| at == last), "{name}: {at}");
        }
    }
    // A dialog a page opens before it shows anything looks like a crash.
    let alert =
        || Some(json!({"kind": "alert", "title": "demo.example says", "blocks_input": true}));
    for (state, dialog, ok, shown, said) in [
        (Loaded, None, true, "loaded", ""),
        (PageState::Loading, None, true, "loading", ""),
        (Crashed, None, false, "crashed", "crashed"),
        (NetworkError, None, false, "network_error", "own error page"),
        (Crashed, alert(), true, "loading", "answer_dialog"),
        // The browser's own question, for a name and a password.
        (PageState::SignIn, alert(), true, "sign_in", "Signing in is"),
        (Loaded, alert(), true, "loaded", "answer_dialog"),
    ] {
        let mut result = json!({"ok": true, "action": "reload", "pressed": true});
        note_followed(&mut result, Some(&old), Followed::Navigation);
        note_arrived(&mut result, state, dialog.clone());
        assert_eq!(result["ok"], ok, "{result}");
        assert_eq!(result["page_state"], shown);
        assert_eq!(result.get("dialog"), dialog.as_ref());
        assert!(result["note"].as_str().unwrap_or("").contains(said));
        result["events_after"] = json!("7");
        crate::validation::schema("BrowserActionResult", &result, 500).unwrap();
    }
}
