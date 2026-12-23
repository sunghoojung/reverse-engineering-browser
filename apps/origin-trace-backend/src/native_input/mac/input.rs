//! Trusted clicks, keys and scrolling, each sent only once it is certain that
//! the page gets it. Aiming is in `aim`, typing in `typing`, and what can be
//! seen of an effect in `watch`.
use super::aim::Mark;
use super::dialog::{await_dialog, covers, name_dialog, open_dialog};
use super::snapshot::{known, named_ref};
use super::typing::settles;
use super::watch::{Effect, choose};
use super::*;
use crate::browser_page::{Own, add_note, ref_name};
use crate::native_input::motion::Toward;

/// How long a click or a key has to open a dialog before the answer.
pub(super) const DIALOG_WAIT: Duration = Duration::from_millis(400);

/// Everything an action works on: the browser, its window and page, and the
/// keys and button it holds.
pub(super) struct Scene {
    pub pid: i32,
    pub app: Ax,
    pub window: Ax,
    pub page: Ax,
    /// A dialog of the browser's own was open before the action.
    pub dialog: bool,
    pub hands: Hands,
}

/// What an action could see of its own effect: nothing against it, or why it
/// cannot be confirmed.
pub(super) type Seen = std::result::Result<(), String>;

/// Adds where the pointer went, in points of the page.
pub(super) fn place(result: &mut Value, point: (f64, f64), viewport: Rect) {
    result["x"] = json!(point.0 - viewport.x);
    result["y"] = json!(point.1 - viewport.y);
}

pub(super) fn report(result: &mut Value, seen: Seen) {
    result["confirmed"] = json!(seen.is_ok());
    if let Err(reason) = seen {
        result["unconfirmed"] = json!(reason);
    }
}

/// What a node sits in, from its ancestors.
pub(super) fn within(node: &Ax) -> Within {
    let mut parent = node.element("AXParent");
    for _ in 0..8 {
        let Some(current) = parent else { break };
        let role = current.role().unwrap_or_default();
        if !matches!(role.as_str(), "AXMenu" | "AXGroup") {
            return Within::Page.child(&current, &role, current.subrole().as_deref());
        }
        parent = current.element("AXParent");
    }
    Within::Page
}

const EDITABLE: [&str; 6] = [
    "AXTextField",
    "AXTextArea",
    "AXComboBox",
    "AXIncrementor",
    "AXDateField",
    "AXTimeField",
];

/// Whether typing goes into this element.
pub(super) fn takes_text(node: &Ax) -> bool {
    node.role()
        .is_some_and(|role| EDITABLE.contains(&role.as_str()))
}

/// A control with its role and the state it showed when it was looked at.
pub(super) struct Control {
    pub node: Ax,
    pub role: &'static str,
    within: Within,
    pub state: State,
    /// Where a slider stands.
    pub number: Option<f64>,
}

impl Control {
    pub fn of(node: &Ax) -> Option<Self> {
        let within = within(node);
        let role = within.control(&node.role()?, node.subrole().as_deref())?;
        Some(Self {
            node: node.retain(),
            role,
            within,
            state: State::read(node, role, within),
            number: number_of(node, role),
        })
    }
    /// The control a node is or is in.
    pub fn around(node: &Ax) -> Option<Self> {
        let mut node = node.retain();
        for _ in 0..6 {
            if let Some(control) = Self::of(&node) {
                return Some(control);
            }
            node = node.element("AXParent")?;
        }
        None
    }
    /// The same control as it is now, unless the page has dropped it.
    pub fn now(&self) -> Option<Self> {
        self.node.lives().then(|| Self {
            node: self.node.retain(),
            role: self.role,
            within: self.within,
            state: State::read(&self.node, self.role, self.within),
            number: number_of(&self.node, self.role),
        })
    }
    /// The select an option belongs to.
    pub fn select(&self) -> Option<Ax> {
        let mut node = self.node.element("AXParent")?;
        for _ in 0..8 {
            if node.role().as_deref() == Some("AXPopUpButton") {
                return Some(node);
            }
            node = node.element("AXParent")?;
        }
        None
    }
}

fn number_of(node: &Ax, role: &str) -> Option<f64> {
    (role == "slider").then(|| node.value_number()).flatten()
}

pub(super) fn frame_of(node: &Ax) -> Rect {
    node.frame().unwrap_or(Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    })
}

impl Scene {
    pub(super) fn viewport(&self) -> Result<Rect> {
        self.page
            .frame()
            .ok_or_else(|| lost("The page has no position on screen."))
    }

    /// A dialog opened since the action began. One of the page's was not open
    /// before: it keeps every input out.
    pub(super) fn opened_a_dialog(&self) -> bool {
        open_dialog(&self.app, &self.window)
            .is_some_and(|(dialog, _)| !self.dialog || dialog.kind.is_from_page())
    }

    /// The element of the page that has the keyboard focus.
    pub(super) fn focus(&self) -> Option<Ax> {
        focus_in_page(self.pid, &self.page)
            .then(|| system().element("AXFocusedUIElement"))
            .flatten()
    }

    /// Finds what a click names.
    pub(super) fn target(
        &self,
        target: Target,
        result: &mut Value,
        until: Instant,
    ) -> Result<Mark> {
        if let Target::Ref(number) = target {
            result["ref"] = json!(ref_name(number));
            return self.marked(number, until);
        }
        // Only a name is looked for among the controls.
        let (listing, mut nodes) = match target {
            Target::Element { .. } => controls(&self.page, until)?,
            _ => (
                Listing {
                    viewport: self.viewport()?,
                    elements: Vec::new(),
                    truncated: false,
                },
                Vec::new(),
            ),
        };
        let (point, index) = resolve(&listing, &target)?;
        result["target"] = json!(index.map(|index| {
            let element = &listing.elements[index];
            json!({"role": element.role, "name": element.name})
        }));
        Ok(match index {
            Some(index) => Mark::named(nodes.swap_remove(index), target),
            None => Mark::point(&self.page, point, "that point"),
        })
    }

    fn click_action(&mut self, target: Target, count: u8, until: Instant) -> Result<Value> {
        let mut result = json!({"ok": true, "action": "click"});
        let by_point = matches!(target, Target::Point(..));
        let mut mark = self.target(target, &mut result, until).map_err(unsent)?;
        if mark.node.role().as_deref() == Some("AXMenuItem") {
            match within(&mark.node) {
                Within::ClosedSelect => {
                    return Err(lost(
                        "That option's select is closed, so nothing was chosen. Click the select, take a new snapshot and click the option.",
                    ));
                }
                // An option is chosen where it is, never scrolled to.
                Within::OpenSelect => {
                    let option = Control::of(&mark.node)
                        .ok_or_else(|| lost("That option is gone. Nothing was chosen."))?;
                    let frame = frame_of(&mark.node);
                    place(
                        &mut result,
                        center(&frame),
                        self.page.frame().unwrap_or(frame),
                    );
                    let seen = choose(self, &option, until)?;
                    result["ok"] = json!(seen.is_ok());
                    result["selected"] = json!(seen.is_ok());
                    report(&mut result, seen);
                    await_dialog(&self.app, &self.window, DIALOG_WAIT);
                    return Ok(result);
                }
                _ => {}
            }
        }
        let point = match self.aim(&mut mark, until) {
            Ok(point) => point,
            Err(_) if mark.unseen && count == 1 => return self.tick(&mark, result, until),
            Err(error) => return Err(unsent(error)),
        };
        let control = if by_point {
            hit(point).and_then(|node| Control::around(&node))
        } else {
            Control::of(&mark.node)
        };
        let idle = self.busy() == Some(false);
        place(&mut result, point, self.viewport().map_err(unsent)?);
        self.hands.click(point, count, mark.held());
        let (seen, state, took) = self.watch(control.as_ref(), count, idle);
        result["ok"] = json!(took);
        if let Some(state) = state {
            state.write(&mut result);
        }
        report(&mut result, seen);
        if let Some(note) = mark.note() {
            add_note(&mut result, note);
        }
        Ok(result)
    }

    /// Changes a hidden box the way the keyboard does. Pages hide the box and
    /// draw their own, and some labels are left out of the accessibility tree.
    fn tick(&mut self, mark: &Mark, mut result: Value, until: Instant) -> Result<Value> {
        let control = Control::of(&mark.node);
        mark.node.set_true("AXFocused");
        if !settles(until, || {
            self.focus().is_some_and(|focus| focus.same(&mark.node))
        }) {
            return Err(unsent(lost(format!(
                "{} is a hidden box: no label of it that shows was found, and it does not take the keyboard focus. Click what the page shows for it, by x and y from a screenshot.",
                mark.it()
            ))));
        }
        let idle = self.busy() == Some(false);
        let place_of = center(&frame_of(&mark.node));
        place(&mut result, place_of, self.viewport().map_err(unsent)?);
        self.hands.key(SPACE, &[]);
        let (seen, state, took) = self.watch(control.as_ref(), 1, idle);
        result["ok"] = json!(took);
        if let Some(state) = state {
            state.write(&mut result);
        }
        report(&mut result, seen);
        add_note(&mut result, mark.note().unwrap_or_default());
        Ok(result)
    }

    fn press_action(&mut self, name: &str, code: u16, until: Instant) -> Result<Value> {
        // Escape only closes and stops things, so it is allowed anywhere in the
        // browser; every other key needs the focus in the page.
        let allowed = if code == ESCAPE {
            focused_app(self.pid)
        } else {
            focus_in_page(self.pid, &self.page)
        };
        if !allowed {
            return Err(lost(
                "The keyboard focus is not in the page, so no key was sent. Click a control in the page first.",
            ));
        }
        let mut tracks = self.track();
        let before = self.look();
        self.hands.key(code, &[]);
        let before = (&before, code == ESCAPE);
        let effect = self.follow(Some(before), &mut tracks, toward(name), until);
        let mut result = json!({"ok": true, "action": "press", "key": name});
        report(
            &mut result,
            match effect {
                Effect::Seen => Ok(()),
                Effect::Moving => Err("The key was sent. Something on the page has been moving since and has not come to rest, so whether the key moved it is not known.".into()),
                Effect::Nothing => Err("The key was sent, but no change was seen: the focus, its text and state, and the scroll position are as before. Read the events after this action for what the page did.".into()),
            },
        );
        if code == ESCAPE && before.0.busy == Some(true) {
            let stopped = self.busy() == Some(false);
            add_note(
                &mut result,
                if stopped {
                    "The tab was loading and has stopped."
                } else {
                    "The tab was loading, and still is."
                },
            );
        }
        Ok(result)
    }

    fn scroll_action(&mut self, dx: i32, dy: i32, until: Instant) -> Result<Value> {
        // Wheel events go to the view under the pointer.
        let middle = center(&self.viewport().map_err(unsent)?);
        let mut mark = Mark::point(&self.page, middle, "the middle of the page");
        self.aim(&mut mark, until).map_err(unsent)?;
        let mut tracks = self.track();
        self.hands.wheel(dx, dy);
        let effect = self.follow(None, &mut tracks, Toward::Wheel { dx, dy }, until);
        let mut result = json!({"ok": true, "action": "scroll", "dx": dx, "dy": dy});
        report(
            &mut result,
            match effect {
                Effect::Seen => Ok(()),
                Effect::Moving => Err("The scroll was sent. Something on the page has been moving since and has not come to rest, so whether the scroll moved it is not known.".into()),
                Effect::Nothing => Err("The scroll was sent, but the page was not seen to move. It may be at its end.".into()),
            },
        );
        Ok(result)
    }

    fn reveal_action(&self, number: u64, until: Instant) -> Result<Value> {
        let seen = self.reveal(number, until)?;
        let mut result = json!({
            "ok": seen.is_ok(),
            "action": "scroll",
            "ref": ref_name(number),
            "visible": seen.is_ok(),
        });
        report(&mut result, seen);
        Ok(result)
    }
}

/// Where a key can move what a page shows.
fn toward(key: &str) -> Toward {
    match key {
        "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" | "Home" | "End" => Toward::Vertical,
        "ArrowLeft" | "ArrowRight" => Toward::Horizontal,
        _ => Toward::Any,
    }
}

/// Every step, the wait for another session's input included, stops at
/// `until`.
pub fn act(pid: i32, input: Input, until: Instant) -> Result<Value> {
    // Without a snapshot that holds it, a ref names nothing, whatever
    // the Accessibility grant, so that answer comes first.
    if let Some(number) = named_ref(&input) {
        known(pid, number).map_err(unsent)?;
    }
    ready()?;
    if input == Input::List {
        return list(pid, until);
    }
    let (app, window) = browser(pid).map_err(unsent)?;
    let open = open_dialog(&app, &window);
    if let Some((dialog, on)) = &open
        && let Some(held) = held_by(dialog, Some(&input), || covers(dialog, on, &window))
    {
        return Err(held);
    }
    let over_all = |dialog: &crate::browser_page::Dialog<Ax>| dialog.own == Some(Own::Alert);
    let alert = open.as_ref().is_some_and(|(dialog, _)| over_all(dialog));
    let mut result = send(
        pid,
        app.retain(),
        window.retain(),
        open.is_some(),
        input,
        until,
    )
    .map_err(|error| name_dialog(error, &app, &window))?;
    if let Some((dialog, _)) = open_dialog(&app, &window) {
        result["dialog"] = dialog.document(false);
        if alert && over_all(&dialog) {
            result["ok"] = json!(false);
            report(
                &mut result,
                Err("Escape was sent, but the alert over the browser is still open, so nothing reaches the page. Ask the researcher to answer it.".into()),
            );
        }
    }
    Ok(result)
}

fn list(pid: i32, until: Instant) -> Result<Value> {
    let (app, window) = browser(pid)?;
    let page =
        page(&app, &window, Some(until)).map_err(|error| name_dialog(error, &app, &window))?;
    await_state(pid, &page, Some(until));
    let (listing, _) = controls(&page, until)?;
    let mut document = listing.document();
    document["ok"] = json!(true);
    document["action"] = json!("list_inputs");
    if let Some((dialog, _)) = open_dialog(&app, &window) {
        document["dialog"] = dialog.document(false);
    }
    Ok(document)
}

fn send(
    pid: i32,
    app: Ax,
    window: Ax,
    dialog: bool,
    input: Input,
    until: Instant,
) -> Result<Value> {
    // Scrolling an element into view is an accessibility action: it
    // moves no pointer and needs no focus.
    if let Input::Scroll {
        target: Some(number),
        ..
    } = input
    {
        let page = page(&app, &window, Some(until))?;
        let scene = Scene {
            pid,
            app,
            window,
            page,
            dialog,
            hands: Hands::new(Quartz),
        };
        return scene.reveal_action(number, until);
    }
    let _lock = InputLock::acquire_until(until)?;
    // Escape closes what the browser shows now, so nothing is raised over it.
    if !(matches!(input, Input::Press(_, ESCAPE)) && focused_app(pid)) {
        activate(&app, &window, pid, until).map_err(unsent)?;
    }
    let page = match page(&app, &window, Some(until)) {
        Err(_) if matches!(input, Input::Press(_, ESCAPE)) => window.retain(),
        page => page.map_err(unsent)?,
    };
    await_state(pid, &page, Some(until));
    // Dropped before the lock, on every way out.
    let mut scene = Scene {
        pid,
        app,
        window,
        page,
        dialog,
        hands: Hands::new(Quartz),
    };
    match input {
        Input::List => unreachable!("handled by act"),
        Input::Click { target, count } => scene.click_action(target, count, until),
        Input::Hover { target } => scene.hover_action(target, until),
        Input::Type {
            text,
            target,
            clear,
            submit,
        } => scene.type_action(&text, target, clear, submit, until),
        Input::Press(name, code) => scene.press_action(name, code, until),
        Input::Scroll { dx, dy, .. } => scene.scroll_action(dx, dy, until),
    }
}
