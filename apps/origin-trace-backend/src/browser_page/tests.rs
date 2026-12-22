use super::*;

mod controls;
mod dialogs;

#[derive(Clone, Default)]
struct Fake {
    role: &'static str,
    subrole: Option<&'static str>,
    name: &'static str,
    value: Option<&'static str>,
    number: Option<f64>,
    url: Option<&'static str>,
    frame: Option<Rect>,
    level: Option<u32>,
    checked: Option<bool>,
    key: Option<(&'static str, i64)>,
    identifier: Option<&'static str>,
    selected: Option<bool>,
    expanded: Option<bool>,
    disabled: bool,
    modal: bool,
    /// A window's default and cancelling buttons.
    named: Vec<Fake>,
    children: Vec<Fake>,
}
impl Node for Fake {
    fn role(&self) -> Option<String> {
        Some(self.role.to_owned())
    }
    fn subrole(&self) -> Option<String> {
        self.subrole.map(str::to_owned)
    }
    fn name(&self) -> String {
        self.name.to_owned()
    }
    fn frame(&self) -> Option<Rect> {
        self.frame
    }
    fn checked(&self) -> Option<bool> {
        self.checked
    }
    fn url(&self) -> Option<String> {
        self.url.map(str::to_owned)
    }
    fn children(&self) -> Vec<Self> {
        self.children.clone()
    }
    fn value_text(&self) -> Option<String> {
        self.value.map(str::to_owned)
    }
    fn value_number(&self) -> Option<f64> {
        self.number
    }
    fn level(&self) -> Option<u32> {
        self.level
    }
    fn key_equivalent(&self) -> Option<(String, i64)> {
        self.key.map(|(key, mask)| (key.to_owned(), mask))
    }
    fn identifier(&self) -> Option<String> {
        self.identifier.map(str::to_owned)
    }
    fn clone_handle(&self) -> Self {
        self.clone()
    }
    fn enabled(&self) -> Option<bool> {
        Some(!self.disabled)
    }
    fn selected(&self) -> Option<bool> {
        self.selected
    }
    fn expanded(&self) -> Option<bool> {
        self.expanded
    }
    fn modal(&self) -> bool {
        self.modal
    }
    fn default_button(&self) -> Option<Self> {
        self.named.first().cloned()
    }
    fn cancel_button(&self) -> Option<Self> {
        self.named.get(1).cloned()
    }
}
fn node(role: &'static str, name: &'static str, frame: (f64, f64, f64, f64)) -> Fake {
    Fake {
        role,
        name,
        frame: Some(Rect {
            x: frame.0,
            y: frame.1,
            width: frame.2,
            height: frame.3,
        }),
        ..Fake::default()
    }
}
fn text(value: &'static str, frame: (f64, f64, f64, f64)) -> Fake {
    Fake {
        value: Some(value),
        ..node("AXStaticText", "", frame)
    }
}
fn page() -> Fake {
    let mut heading = node("AXHeading", "", (110.0, 110.0, 300.0, 30.0));
    heading.level = Some(1);
    heading.children = vec![text("Sign in", (110.0, 110.0, 100.0, 30.0))];
    let mut link = node("AXLink", "Forgot password?", (110.0, 300.0, 120.0, 20.0));
    link.url = Some("https://demo.example/reset");
    link.children = vec![text("Forgot password?", (110.0, 300.0, 120.0, 20.0))];
    let mut email = node("AXTextField", "Email", (110.0, 160.0, 200.0, 20.0));
    email.value = Some("person@example.test");
    let mut password = node("AXTextField", "Password", (110.0, 190.0, 200.0, 20.0));
    password.subrole = Some("AXSecureTextField");
    password.value = Some("hunter2");
    let mut remember = node("AXCheckBox", "Remember me", (110.0, 220.0, 16.0, 16.0));
    remember.checked = Some(true);
    let mut frame = node("AXWebArea", "Widget", (100.0, 600.0, 300.0, 50.0));
    frame.url = Some("https://widget.example/frame");
    frame.children = vec![node("AXButton", "Inside frame", (110.0, 610.0, 80.0, 20.0))];
    let mut page = node("AXWebArea", "Demo", (100.0, 100.0, 800.0, 600.0));
    page.url = Some("https://demo.example/login");
    let mut group = node("AXGroup", "", (100.0, 100.0, 800.0, 600.0));
    group.children = vec![
        heading,
        text(
            "Use your work account. ".repeat(40).leak(),
            (110.0, 140.0, 600.0, 18.0),
        ),
        email,
        password,
        remember,
        node("AXButton", "Continue", (110.0, 250.0, 80.0, 24.0)),
        link,
        node("AXImage", "Company logo", (700.0, 110.0, 64.0, 64.0)),
        node("AXImage", "", (700.0, 200.0, 64.0, 64.0)),
        frame,
        // Chromium reports what is below the fold at the viewport's edge.
        text("Far below", (110.0, 700.0, 80.0, 0.0)),
    ];
    page.children = vec![group];
    page
}

#[test]
fn snapshots_read_text_fields_and_frames_without_password_values() {
    let (snapshot, handles) = snapshot(page(), None).unwrap();
    assert_eq!(handles.len(), snapshot.nodes.len());
    // The page's own address is bounded like every link's.
    let long = Box::leak(format!("https://demo.example/{}", "a".repeat(9000)).into_boxed_str());
    let (bounded, _) = super::snapshot(
        Fake {
            url: Some(long),
            ..page()
        },
        None,
    )
    .unwrap();
    let url = bounded.url.unwrap();
    assert!(url.chars().count() <= 2048 && url.starts_with("https://demo.example/"));
    // Credentials in an address never reach the model, at any level; text
    // after the host is not taken for them, and a plain address is unchanged.
    for (given, returned) in [
        (
            "https://user:pass@demo.example/a?b#c",
            "https://demo.example/a?b#c",
        ),
        (
            "http://token@demo.example:8080/",
            "http://demo.example:8080/",
        ),
        ("https://a@b:c@demo.example/", "https://demo.example/"),
        (
            "https://demo.example/see?u=me@x",
            "https://demo.example/see?u=me@x",
        ),
        ("https://demo.example/@user", "https://demo.example/@user"),
        (
            "https://demo.example\\@other/",
            "https://demo.example\\@other/",
        ),
        ("https://demo.example/#me@x", "https://demo.example/#me@x"),
        ("mailto:me@demo.example", "mailto:me@demo.example"),
        (
            "view-source:https://u:p@demo.example/",
            "view-source:https://demo.example/",
        ),
        (
            "blob:https://u:p@demo.example/1",
            "blob:https://demo.example/1",
        ),
        ("javascript:alert('x://u@y')", "javascript:alert('x://u@y')"),
    ] {
        assert_eq!(super::bounded_url(given), returned, "{given}");
    }
    let (credentialed, _) = super::snapshot(
        Fake {
            url: Some("https://user:secret@demo.example/"),
            ..page()
        },
        None,
    )
    .unwrap();
    assert_eq!(credentialed.url.as_deref(), Some("https://demo.example/"));
    let roles = snapshot
        .nodes
        .iter()
        .map(|node| node.kind.role())
        .collect::<Vec<_>>();
    assert_eq!(
        roles,
        [
            "heading",
            "text",
            "textfield",
            "password",
            "checkbox",
            "button",
            "link",
            "image",
            "frame",
            "button",
            "text"
        ]
    );
    let heading = &snapshot.nodes[0];
    assert_eq!(heading.text.as_deref(), Some("Sign in"));
    assert_eq!(heading.level, Some(1));
    // Text inside a named heading or link is not repeated.
    assert!(
        !snapshot
            .nodes
            .iter()
            .any(|node| node.text.as_deref() == Some("Forgot password?"))
    );
    let long = &snapshot.nodes[1];
    assert!(long.cut);
    // Cut at the bound; a cut that lands on a space drops the space.
    let kept = long.text.as_ref().unwrap().chars().count();
    assert!((TEXT_CHARS - 1..=TEXT_CHARS).contains(&kept), "{kept}");
    assert_eq!(
        snapshot.nodes[2].value.as_deref(),
        Some("person@example.test")
    );
    assert!(snapshot.nodes[3].masked);
    assert_eq!(snapshot.nodes[3].value, None);
    assert_eq!(
        snapshot.nodes[4].state.checked,
        Some(native_input::Checked::Yes)
    );
    assert_eq!(
        snapshot.nodes[6].url.as_deref(),
        Some("https://demo.example/reset")
    );
    assert_eq!(snapshot.nodes[9].frame_depth, 1);
    assert_eq!(snapshot.url.as_deref(), Some("https://demo.example/login"));
    assert_eq!(snapshot.truncated, None);
    let text = format!("{snapshot:?}");
    assert!(!text.contains("hunter2"));
}

#[test]
fn pages_withhold_page_text_unless_asked_and_keep_refs() {
    let (snapshot, _) = snapshot(page(), None).unwrap();
    let refs = (1..=snapshot.nodes.len() as u64).collect::<Vec<_>>();
    let structural = PageRequest {
        snapshot_id: None,
        offset: 0,
        limit: 100,
        page_text: false,
    };
    let document = render_page(&snapshot, &refs, 7, &structural);
    let text = document.to_string();
    assert!(!text.contains("person@example.test"), "{text}");
    assert!(!text.contains("Sign in"), "{text}");
    assert!(!text.contains("Company logo"), "{text}");
    assert!(text.contains("Remember me"));
    assert_eq!(document["text_nodes_withheld"], 4);
    assert_eq!(document["total"], 7);
    assert_eq!(document["snapshot_id"], "7");
    let email = &document["nodes"][0];
    assert_eq!(email["ref"], "e3");
    assert_eq!(email["role"], "textfield");
    assert_eq!(email["x"], 10.0);
    assert_eq!(email["y"], 60.0);
    assert!(email.get("value").is_none());
    let full = render_page(
        &snapshot,
        &refs,
        7,
        &PageRequest {
            page_text: true,
            ..structural
        },
    );
    assert_eq!(full["nodes"][0]["text"], "Sign in");
    assert_eq!(full["nodes"][2]["value"], "person@example.test");
    assert_eq!(full["nodes"][2]["ref"], "e3");
    assert_eq!(full["nodes"][3]["masked"], true);
    assert!(full["nodes"][3].get("value").is_none());
    assert_eq!(full["nodes"][1]["text_truncated"], true);
    // Below the viewport.
    assert_eq!(full["nodes"][10]["visible"], false);
    assert!(!full.to_string().contains("hunter2"));
}

#[test]
fn text_has_its_own_budget_so_late_controls_keep_their_refs() {
    let mut page = node("AXWebArea", "Long", (0.0, 0.0, 800.0, 600.0));
    page.children = (0..TEXT_NODES + 50)
        .map(|_| text("Paragraph", (0.0, 0.0, 100.0, 10.0)))
        .collect();
    page.children
        .push(node("AXButton", "Submit", (0.0, 500.0, 80.0, 20.0)));
    let (snapshot, handles) = super::snapshot(page, None).unwrap();
    assert_eq!(handles.len(), TEXT_NODES + 1);
    assert_eq!(snapshot.truncated, None);
    assert!(snapshot.text_dropped);
    let submit = snapshot.nodes.last().unwrap();
    assert_eq!(
        (submit.kind.role(), submit.name.as_str()),
        ("button", "Submit")
    );
    let refs = (1..=handles.len() as u64).collect::<Vec<_>>();
    let request = |page_text| PageRequest {
        snapshot_id: None,
        offset: 0,
        limit: PAGE_MAX,
        page_text,
    };
    // Without page text the dropped text was never going to be shown.
    let hidden = render_page(&snapshot, &refs, 1, &request(false));
    assert_eq!(hidden["truncated"], false);
    assert_eq!(hidden["nodes"][0]["name"], "Submit");
    let shown = render_page(&snapshot, &refs, 1, &request(true));
    assert_eq!(shown["truncated"], true);
    assert_eq!(shown["truncation"], "text");
}

#[test]
fn pages_continue_by_offset_and_stop_at_the_character_budget() {
    let mut nodes = Vec::new();
    for index in 0..300 {
        nodes.push(PageNode {
            kind: Kind::Text,
            name: String::new(),
            text: Some("x".repeat(TEXT_CHARS)),
            value: None,
            cut: false,
            masked: false,
            level: None,
            url: None,
            state: native_input::State::default(),
            focused: false,
            frame: Rect {
                x: 0.0,
                y: index as f64,
                width: 10.0,
                height: 1.0,
            },
            clip: Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 100.0,
            },
            frame_depth: 0,
        });
    }
    let snapshot = Snapshot {
        viewport: Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        },
        url: None,
        nodes,
        truncated: Some("nodes"),
        text_dropped: false,
    };
    let refs = (1..=300).collect::<Vec<_>>();
    let request = PageRequest {
        snapshot_id: Some(1),
        offset: 0,
        limit: 1000,
        page_text: true,
    };
    let first = render_page(&snapshot, &refs, 1, &request);
    assert_eq!(first["returned"], PAGE_TEXT_CHARS / TEXT_CHARS);
    assert_eq!(first["next_offset"], PAGE_TEXT_CHARS / TEXT_CHARS);
    assert_eq!(first["truncated"], true);
    assert_eq!(first["truncation"], "nodes");
    let second = render_page(
        &snapshot,
        &refs,
        1,
        &PageRequest {
            offset: 290,
            ..request
        },
    );
    assert_eq!(second["returned"], 10);
    assert_eq!(second["next_offset"], Value::Null);
    assert_eq!(second["nodes"][0]["ref"], "e291");
}

#[test]
fn refs_stay_with_the_same_element_across_snapshots() {
    let mut next = 1;
    let first = assign_refs(&[], &[10, 20, 30], &mut next, |h| *h / 10, |a, b| a == b);
    assert_eq!(first, [1, 2, 3]);
    let previous = [(10, 1), (20, 2), (30, 3)];
    // 20 is gone, 40 is new, 30 moved first; the same hash twice gets
    // one reused ref and one new one.
    let second = assign_refs(
        &previous,
        &[30, 10, 40, 10],
        &mut next,
        |h| *h / 10,
        |a, b| a == b,
    );
    assert_eq!(second, [3, 1, 4, 5]);
    assert_eq!(next, 6);
    assert_eq!(ref_name(12), "e12");
    assert_eq!(native_input::parse_ref(&json!("e12")).unwrap(), 12);
    for bad in [
        json!("12"),
        json!("e0"),
        json!("e012"),
        json!("e"),
        json!(12),
        json!("e1234567890"),
    ] {
        assert!(native_input::parse_ref(&bad).is_err(), "{bad}");
    }
}

fn window() -> Fake {
    let tab = |name: &'static str, selected: bool| Fake {
        subrole: Some("AXTabButton"),
        number: Some(if selected { 1.0 } else { 0.0 }),
        children: vec![node("AXButton", "Close", (0.0, 0.0, 10.0, 10.0))],
        ..node("AXRadioButton", name, (0.0, 0.0, 200.0, 30.0))
    };
    let mut strip = node("AXTabGroup", "", (0.0, 0.0, 800.0, 30.0));
    let mut group = node("AXGroup", "Research", (0.0, 0.0, 400.0, 30.0));
    group.children = vec![tab("Second", true)];
    strip.children = vec![
        tab("First", false),
        group,
        tab("Third", false),
        node("AXButton", "New Tab", (0.0, 0.0, 30.0, 30.0)),
    ];
    // A page's own tab list is never the browser's.
    let mut page_tabs = node("AXTabGroup", "", (0.0, 100.0, 800.0, 30.0));
    page_tabs.children = (0..5).map(|_| tab("Page tab", false)).collect();
    let mut page = node("AXWebArea", "Demo", (0.0, 100.0, 800.0, 600.0));
    page.url = Some("https://demo.example/");
    page.children = vec![page_tabs];
    let mut root = node("AXWindow", "Demo", (0.0, 0.0, 800.0, 700.0));
    root.children = vec![strip, page];
    root
}

#[test]
fn the_tab_strip_is_the_browsers_never_the_pages() {
    let tabs = tab_strip(window(), None);
    let titles = tabs
        .iter()
        .map(|(tab, _)| tab.title.as_str())
        .collect::<Vec<_>>();
    assert_eq!(titles, ["First", "Second", "Third"]);
    assert_eq!(tabs.iter().position(|(tab, _)| tab.active), Some(1));
    assert_eq!(close_button(&tabs[0].1).unwrap().name, "Close");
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
    let document = tabs_document(&tabs, Some("https://demo.example/".into()), Some(true));
    assert_eq!(document["active_index"], 1);
    assert_eq!(document["tabs"][1]["url"], "https://demo.example/");
    assert!(document["tabs"][0].get("url").is_none());
    assert_eq!(document["tab_count"], 3);
}

#[test]
fn history_commands_match_key_equivalents_not_titles() {
    let item = |title: &'static str, key: &'static str, mask: i64| Fake {
        key: Some((key, mask)),
        ..node("AXMenuItem", title, (0.0, 0.0, 1.0, 1.0))
    };
    let mut view = node("AXMenu", "", (0.0, 0.0, 1.0, 1.0));
    view.children = vec![item("Force Reload", "R", 1), item("Recharger", "R", 0)];
    let mut history = node("AXMenu", "", (0.0, 0.0, 1.0, 1.0));
    history.children = vec![item("Zurück", "[", 0), item("Vor", "]", 0)];
    let mut bar = node("AXMenuBar", "", (0.0, 0.0, 1.0, 1.0));
    bar.children = [view, history]
        .into_iter()
        .map(|menu| Fake {
            children: vec![menu],
            ..node("AXMenuBarItem", "", (0.0, 0.0, 1.0, 1.0))
        })
        .collect();
    assert_eq!(
        menu_item(bar.clone(), History::Reload, None).unwrap().name,
        "Recharger"
    );
    assert_eq!(
        menu_item(bar.clone(), History::Back, None).unwrap().name,
        "Zurück"
    );
    assert_eq!(
        menu_item(bar.clone(), History::Forward, None).unwrap().name,
        "Vor"
    );
    // A search that reaches its deadline matches nothing, since an item it
    // did not read could be a second match.
    assert!(
        menu_item(
            bar.clone(),
            History::Reload,
            Some(std::time::Instant::now())
        )
        .is_none()
    );
    // An item whose mask could not be read is no match, not Command alone.
    let mut unread = item("Force Reload", "R", 0);
    unread.key = None;
    let mut view = node("AXMenu", "", (0.0, 0.0, 1.0, 1.0));
    view.children = vec![unread];
    let only_unread = Fake {
        children: vec![Fake {
            children: vec![view],
            ..node("AXMenuBarItem", "View", (0.0, 0.0, 1.0, 1.0))
        }],
        ..node("AXMenuBar", "", (0.0, 0.0, 1.0, 1.0))
    };
    assert!(menu_item(only_unread, History::Reload, None).is_none());
    // Two items share Command-R: the one in the View menu is pressed, and
    // with neither there, nothing is.
    let bar_with = |titles: [&'static str; 2]| Fake {
        children: titles
            .into_iter()
            .zip(["first", "second"])
            .map(|(title, name)| {
                let mut menu = node("AXMenu", "", (0.0, 0.0, 1.0, 1.0));
                menu.children = vec![item(name, "R", 0)];
                Fake {
                    children: vec![menu],
                    ..node("AXMenuBarItem", title, (0.0, 0.0, 1.0, 1.0))
                }
            })
            .collect(),
        ..node("AXMenuBar", "", (0.0, 0.0, 1.0, 1.0))
    };
    assert_eq!(
        menu_item(bar_with(["Develop", "View"]), History::Reload, None)
            .unwrap()
            .name,
        "second"
    );
    assert!(menu_item(bar_with(["Ansicht", "Entwickler"]), History::Reload, None).is_none());
}

#[test]
fn browser_actions_are_validated_before_any_platform_call() {
    assert!(matches!(
        parse_action(&json!({"action":"click","ref":"e4"})).unwrap(),
        Action::Input(native_input::Input::Click {
            target: native_input::Target::Ref(4),
            count: 1
        })
    ));
    assert_eq!(
        parse_action(
            &json!({"action":"type","text":"hello","ref":"e2","clear":true,"submit":true})
        )
        .unwrap(),
        Action::Input(native_input::Input::Type {
            text: "hello".into(),
            target: Some(2),
            clear: true,
            submit: true
        })
    );
    assert_eq!(
        parse_action(&json!({"action":"scroll","ref":"e9"})).unwrap(),
        Action::Input(native_input::Input::Scroll {
            dx: 0,
            dy: 0,
            target: Some(9)
        })
    );
    assert_eq!(
        parse_action(&json!({"action":"navigate","url":"https://example.test/a"})).unwrap(),
        Action::Navigate(url::Url::parse("https://example.test/a").unwrap())
    );
    assert_eq!(
        parse_action(&json!({"action":"back"})).unwrap(),
        Action::History(History::Back)
    );
    assert_eq!(
        parse_action(&json!({"action":"close_tab"})).unwrap(),
        Action::CloseTab(None)
    );
    // An empty answer to a prompt is an answer too.
    for (request, accept, text) in [
        (
            json!({"action":"answer_dialog","accept":false}),
            false,
            None,
        ),
        (
            json!({"action":"answer_dialog","accept":true,"text":""}),
            true,
            Some(String::new()),
        ),
    ] {
        assert_eq!(
            parse_action(&request).unwrap(),
            Action::AnswerDialog { accept, text }
        );
    }
    assert_eq!(
        parse_action(&json!({"action":"wait"})).unwrap(),
        Action::Wait {
            until: Until::NetworkIdle,
            quiet_ms: QUIET_DEFAULT_MS,
            timeout_ms: WAIT_DEFAULT_MS
        }
    );
    // The longest wait, its last poll included, leaves the action inside
    // its budget, and the budget inside reb-api's default client timeout.
    assert_eq!(
        parse_action(&json!({"action":"wait","timeout_ms":WAIT_MAX_MS})).unwrap(),
        Action::Wait {
            until: Until::NetworkIdle,
            quiet_ms: QUIET_DEFAULT_MS,
            timeout_ms: WAIT_MAX_MS
        }
    );
    const { assert!(WAIT_MAX_MS + 2_000 < ACTION_BUDGET.as_millis() as u64) };
    const { assert!(ACTION_BUDGET.as_secs() + 3 < 30) };
    for bad in [
        json!({"action":"list_inputs"}),
        json!({"action":"wait","timeout_ms":WAIT_MAX_MS + 1}),
        json!({"action":"click","ref":"e1","x":1,"y":1}),
        json!({"action":"click","ref":"button"}),
        json!({"action":"type","text":"a","clear":"yes"}),
        json!({"action":"scroll","ref":"e1","dy":5}),
        json!({"action":"navigate","url":"javascript:alert(1)"}),
        json!({"action":"navigate","url":"chrome://settings"}),
        json!({"action":"navigate","url":"https://user:pw@example.test/"}),
        json!({"action":"navigate","url":"https://example.test/","text":"x"}),
        json!({"action":"back","url":"https://example.test/"}),
        json!({"action":"answer_dialog"}),
        json!({"action":"answer_dialog","accept":"yes"}),
        json!({"action":"answer_dialog","accept":false,"text":"Ada"}),
        json!({"action":"answer_dialog","accept":true,"text":"a\nb"}),
        json!({"action":"switch_tab"}),
        json!({"action":"switch_tab","index":-1}),
        json!({"action":"wait","until":"idle"}),
        json!({"action":"wait","timeout_ms":60000}),
        json!({"action":"wait","quiet_ms":10}),
        json!({"action":"open_url","url":"https://example.test/"}),
        json!({"action":"end","confirm":true}),
    ] {
        assert_eq!(parse_action(&bad).unwrap_err().status, 400, "{bad}");
    }
}

#[test]
fn network_quiet_needs_the_whole_quiet_period() {
    use std::time::Duration;
    let ms = Duration::from_millis;
    assert!(!settled(ms(400), ms(0), ms(500)));
    assert!(settled(ms(500), ms(0), ms(500)));
    assert!(!settled(ms(900), ms(600), ms(500)));
}
