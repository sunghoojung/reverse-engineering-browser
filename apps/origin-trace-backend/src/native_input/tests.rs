use super::*;

#[derive(Clone)]
struct Fake {
    role: &'static str,
    subrole: Option<&'static str>,
    name: &'static str,
    url: Option<&'static str>,
    frame: Option<Rect>,
    checked: Option<bool>,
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
    fn clone_handle(&self) -> Self {
        self.clone()
    }
}
fn node(role: &'static str, name: &'static str, frame: (f64, f64, f64, f64)) -> Fake {
    Fake {
        role,
        subrole: None,
        name,
        url: None,
        frame: Some(Rect {
            x: frame.0,
            y: frame.1,
            width: frame.2,
            height: frame.3,
        }),
        checked: None,
        children: Vec::new(),
    }
}
fn window() -> Fake {
    let mut checkbox = node(
        "AXCheckBox",
        "hCaptcha checkbox.\nSelect in order to trigger the challenge",
        (130.0, 330.0, 28.0, 28.0),
    );
    checkbox.checked = Some(false);
    // Scrolled out of its frame: inside the page, outside the frame.
    let clipped = node("AXButton", "Hidden in frame", (130.0, 600.0, 40.0, 20.0));
    let mut frame = node("AXWebArea", "hCaptcha", (100.0, 300.0, 300.0, 80.0));
    frame.url = Some("https://newassets.example/checkbox");
    frame.children = vec![checkbox, clipped];
    let mut password = node("AXTextField", "Password", (110.0, 200.0, 200.0, 20.0));
    password.subrole = Some("AXSecureTextField");
    let mut page = node("AXWebArea", "Demo", (100.0, 100.0, 800.0, 600.0));
    page.url = Some("https://demo.example/");
    page.children = vec![
        node("AXGroup", "", (100.0, 100.0, 800.0, 50.0)),
        node("AXButton", "Submit", (120.0, 160.0, 80.0, 30.0)),
        password,
        frame,
        node("AXLink", "Far below", (100.0, 2000.0, 50.0, 20.0)),
    ];
    // DevTools comes first in the tree and is never the page.
    let mut devtools = node("AXWebArea", "DevTools", (100.0, 100.0, 900.0, 900.0));
    devtools.url = Some("devtools://devtools/bundled/inspector.html");
    devtools.children = vec![node("AXButton", "Console", (110.0, 110.0, 40.0, 20.0))];
    let mut toolbar = node("AXToolbar", "", (100.0, 50.0, 800.0, 50.0));
    toolbar.children = vec![node("AXButton", "Reload", (110.0, 60.0, 20.0, 20.0))];
    let mut root = node("AXWindow", "Brave", (100.0, 30.0, 800.0, 670.0));
    root.children = vec![toolbar, devtools, page];
    root
}

#[test]
fn the_page_is_the_tabs_web_page_never_devtools_or_browser_pages() {
    let page = find_page(window(), None).unwrap();
    assert_eq!(page.name, "Demo");
    let mut internal = window();
    internal.children[2].url = Some("chrome://newtab/");
    internal.children[1].url = Some("brave://settings/");
    assert!(find_page(internal, None).is_none());
}

#[test]
fn controls_include_cross_frame_ones_and_exclude_browser_chrome() {
    let (listing, nodes) = collect(find_page(window(), None).unwrap(), None).unwrap();
    assert_eq!(nodes.len(), listing.elements.len());
    let roles = listing
        .elements
        .iter()
        .map(|element| element.role)
        .collect::<Vec<_>>();
    assert_eq!(
        roles,
        vec!["button", "password", "checkbox", "button", "link"]
    );
    let checkbox = &listing.elements[2];
    assert_eq!(checkbox.frame_depth, 1);
    assert_eq!(checkbox.state.checked, Some(Checked::No));
    assert_eq!(
        checkbox.name,
        "hCaptcha checkbox. Select in order to trigger the challenge"
    );
    let document = listing.document();
    assert_eq!(document["elements"][0]["x"], 20.0);
    assert_eq!(document["elements"][0]["y"], 60.0);
    assert_eq!(document["elements"][2]["visible"], true);
    // Clipped by its frame, and below the page viewport.
    assert_eq!(document["elements"][3]["visible"], false);
    assert_eq!(document["elements"][4]["visible"], false);
    assert_eq!(document["viewport"]["width"], 800.0);
}

#[test]
fn targets_resolve_to_points_inside_the_page_only() {
    let (listing, _) = collect(find_page(window(), None).unwrap(), None).unwrap();
    let named = Target::Element {
        role: Some("checkbox".into()),
        name: Some("HCAPTCHA".into()),
        nth: None,
    };
    assert_eq!(
        resolve(&listing, &named).unwrap(),
        ((144.0, 344.0), Some(2))
    );
    assert_eq!(
        resolve(&listing, &Target::Point(10.0, 20.0)).unwrap(),
        ((110.0, 120.0), None)
    );
    assert!(resolve(&listing, &Target::Point(800.0, 10.0)).is_err());
    let clipped = Target::Element {
        role: None,
        name: Some("hidden in frame".into()),
        nth: None,
    };
    assert_eq!(resolve(&listing, &clipped).unwrap_err().status, 409);
    // A box shrunk to a point stands for the label that is drawn for it. A
    // button that small is only hidden.
    let mut drawn = window();
    let area = (120.0, 500.0, 1.0, 1.0);
    drawn.children[2].children = vec![
        node("AXCheckBox", "News", area),
        node("AXButton", "Skip", area),
    ];
    let (small, _) = collect(find_page(drawn, None).unwrap(), None).unwrap();
    let by_name = |name: &str| Target::Element {
        role: None,
        name: Some(name.into()),
        nth: None,
    };
    assert_eq!(resolve(&small, &by_name("News")).unwrap().1, Some(0));
    assert!(resolve(&small, &by_name("Skip")).is_err());
    let any = Target::Element {
        role: None,
        name: Some("s".into()),
        nth: None,
    };
    assert!(
        resolve(&listing, &any)
            .unwrap_err()
            .message
            .contains("pass nth")
    );
    let second = Target::Element {
        role: None,
        name: Some("s".into()),
        nth: Some(1),
    };
    assert_eq!(resolve(&listing, &second).unwrap().1, Some(1));
    let past = Target::Element {
        role: Some("checkbox".into()),
        name: Some("HCAPTCHA".into()),
        nth: Some(1),
    };
    assert_eq!(
        resolve(&listing, &past).unwrap_err().message,
        "nth 1 is past the 1 matching control. No input was sent."
    );
}

#[test]
fn input_requests_are_validated_before_any_platform_call() {
    assert_eq!(
        parse(&json!({"action":"list_inputs"})).unwrap(),
        Input::List
    );
    assert_eq!(
        parse(&json!({"action":"click","x":10,"y":20})).unwrap(),
        Input::Click {
            target: Target::Point(10.0, 20.0),
            count: 1
        }
    );
    assert!(matches!(
        parse(&json!({"action":"click","role":"checkbox","nth":0,"count":2})).unwrap(),
        Input::Click { count: 2, .. }
    ));
    assert_eq!(
        parse(&json!({"action":"press","key":"Enter"})).unwrap(),
        Input::Press("Enter", 36)
    );
    let long = "a".repeat(MAX_TEXT + 1);
    for bad in [
        json!({"action":"click"}),
        json!({"action":"click","x":1}),
        json!({"action":"click","x":1,"y":2,"role":"button"}),
        json!({"action":"click","role":"AXButton"}),
        json!({"action":"click","nth":1}),
        json!({"action":"click","x":-1,"y":2}),
        json!({"action":"hover","x":1,"y":2}),
        json!({"action":"click","x":1,"y":2,"button":"right"}),
        json!({"action":"type","text":""}),
        json!({"action":"type","text":"a\nb"}),
        json!({"action":"type","text":long}),
        json!({"action":"press","key":"F13"}),
        json!({"action":"scroll","dy":0}),
        json!({"action":"scroll","dy":20000}),
        json!({"action":"list_inputs","extra":1}),
    ] {
        assert_eq!(parse(&bad).unwrap_err().status, 400, "{bad}");
    }
}

/// Every framework symbol resolves at run time. A test process is never
/// granted Accessibility, so this ends at the trust check (or, in a
/// trusted shell, at this windowless process) without sending input.
#[cfg(target_os = "macos")]
#[test]
fn the_macos_frameworks_load_and_untrusted_callers_send_nothing() {
    let error = act(
        std::process::id() as i32,
        &json!({"action":"list_inputs"}),
        Surface::Session,
        std::time::Instant::now() + std::time::Duration::from_secs(5),
    )
    .unwrap_err();
    assert!(
        !error.message.contains("could not be loaded"),
        "{}",
        error.message
    );
    assert_eq!(error.status, 409);
}

#[test]
fn pointer_paths_end_on_the_target() {
    let steps = path((0.0, 0.0), (100.0, 50.0), 14);
    assert_eq!(steps.len(), 14);
    assert_eq!(*steps.last().unwrap(), (100.0, 50.0));
    assert!(steps.windows(2).all(|pair| pair[1].0 >= pair[0].0));
}
