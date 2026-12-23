//! Trusted clicks, typing, keys and scrolling, each checked against the page
//! at the last moment, and what can be seen of their effect afterwards.
use super::dialog::{await_dialog, name_dialog, open_dialog};
use super::snapshot::{element, known, named_ref, stale};
use super::*;
use crate::count_text::plural;
use crate::native_input::readback::Reading;

/// How long a click or a key has to open a dialog before the answer.
const DIALOG_WAIT: Duration = Duration::from_millis(400);
/// How long a key or the wheel has to move something. The browser scrolls
/// smoothly and reports the new places a moment later.
const MOVE_WAIT: Duration = Duration::from_millis(900);

/// Everything an action works on: the browser, its window and page, and the
/// keys and button it holds.
struct Scene {
    pid: i32,
    app: Ax,
    window: Ax,
    page: Ax,
    /// A dialog of the browser's own was open before the action.
    dialog: bool,
    hands: Hands,
}

/// What an action could see of its own effect: nothing against it, or why it
/// cannot be confirmed.
type Seen = std::result::Result<(), String>;

fn report(result: &mut Value, seen: Seen) {
    result["confirmed"] = json!(seen.is_ok());
    if let Err(reason) = seen {
        result["unconfirmed"] = json!(reason);
    }
}

/// What a node sits in, from its ancestors.
fn within(node: &Ax) -> Within {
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

const EDITABLE: [&str; 3] = ["AXTextField", "AXTextArea", "AXComboBox"];

/// What a key can change at the keyboard focus: where the focus is, the
/// state and text of what has it, the caret, and how far the page scrolled.
#[derive(PartialEq)]
struct Look {
    focus: Option<Spot>,
    state: Option<State>,
    text: Option<String>,
    caret: Option<(CFIndex, CFIndex)>,
    places: Vec<(Spot, Option<Rect>)>,
}
/// An element, equal to another handle of the same one.
struct Spot(Ax);
impl PartialEq for Spot {
    fn eq(&self, other: &Self) -> bool {
        self.0.same(&other.0)
    }
}

/// A control with its role and the state it showed when it was looked at.
struct Control {
    node: Ax,
    role: &'static str,
    within: Within,
    state: State,
}

impl Control {
    fn of(node: &Ax) -> Option<Self> {
        let within = within(node);
        let role = within.control(&node.role()?, node.subrole().as_deref())?;
        Some(Self {
            node: node.retain(),
            role,
            within,
            state: State::read(node, role, within),
        })
    }
    /// The control at a point, or the one around what is there.
    fn at(point: (f64, f64)) -> Option<Self> {
        let mut node = hit(point)?;
        for _ in 0..6 {
            if let Some(control) = Self::of(&node) {
                return Some(control);
            }
            node = node.element("AXParent")?;
        }
        None
    }
    fn now(&self) -> State {
        State::read(&self.node, self.role, self.within)
    }
    fn editable(&self) -> bool {
        self.node
            .role()
            .is_some_and(|role| EDITABLE.contains(&role.as_str()))
    }
    /// The select an option belongs to.
    fn select(&self) -> Option<Ax> {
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

/// The options of a select are drawn by macOS in a menu of its own, away
/// from where the page says they are, so one is chosen through accessibility:
/// the page gets the same `input` and `change` events as for a person.
fn choose(option: &Control, until: Instant) -> Result<Seen> {
    let select = option
        .select()
        .ok_or_else(|| lost("That option's select is gone. Nothing was chosen."))?;
    if option.state.disabled {
        return Err(lost("That option is disabled, so it was not chosen."));
    }
    let name = option.node.value_text().unwrap_or_default();
    if option.node.perform("AXPress") != AX_SUCCESS {
        return Err(lost(
            "The browser refused to choose that option. Nothing was chosen.",
        ));
    }
    let wait = |done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + left(until, Duration::from_secs(1));
        while !done() {
            if Instant::now() >= deadline {
                return false;
            }
            sleep(Duration::from_millis(80));
        }
        true
    };
    let chosen = wait(&|| select.value_text().as_deref() == Some(name.as_str()));
    // Choosing leaves the list open; pressing the select closes it.
    sleep(Duration::from_millis(150));
    if select.expanded() == Some(true) {
        select.perform("AXPress");
    }
    let closed = wait(&|| select.expanded() != Some(true));
    Ok(match (chosen, closed) {
        (true, true) => Ok(()),
        (true, false) => {
            Err("The option was chosen, but the list is still open. press Escape closes it.".into())
        }
        (false, _) => Err("The select does not show that option as its value.".into()),
    })
}

impl Scene {
    /// Where to click the element a ref names: scrolled into view by
    /// accessibility if it is outside the viewport.
    fn place(&self, number: u64) -> Result<(Ax, (f64, f64), Rect)> {
        let element = element(self.pid, number)?;
        if !element.within(&self.page) {
            return Err(stale(number));
        }
        let viewport = self
            .page
            .frame()
            .ok_or_else(|| lost("The page has no position on screen. No input was sent."))?;
        let mut frame = element.frame().ok_or_else(|| stale(number))?;
        if !viewport.shows(&frame) {
            let _ = element.perform("AXScrollToVisible");
            // A long way is scrolled smoothly: wait until it has arrived.
            let deadline = Instant::now() + Duration::from_millis(1500);
            loop {
                sleep(Duration::from_millis(120));
                let now = element.frame().ok_or_else(|| stale(number))?;
                let still = now == frame && viewport.shows(&now);
                frame = now;
                if still || Instant::now() >= deadline {
                    break;
                }
            }
        }
        if !viewport.shows(&frame) {
            return Err(lost(format!(
                "{} is not inside the page viewport and could not be scrolled into view. No input was sent.",
                crate::browser_page::ref_name(number)
            )));
        }
        Ok((element, center(&frame), viewport))
    }

    /// Moves to a point and clicks it, if `scope` is what is there now: an
    /// overlay, a dialog, another window or a moved page fails here instead
    /// of being clicked.
    fn click(&mut self, point: (f64, f64), scope: Option<&Ax>, count: u8) -> Result<()> {
        self.hands.move_to(pointer(), point);
        // The browser learns where things are a moment after a scroll.
        let deadline = Instant::now() + Duration::from_millis(500);
        while !focused_app(self.pid) || !hits(point, self.pid, scope.unwrap_or(&self.page)) {
            if Instant::now() < deadline {
                sleep(Duration::from_millis(80));
                continue;
            }
            return Err(lost(
                "Something else is under that point now, so no click was sent.",
            ));
        }
        self.hands.click(point, count);
        Ok(())
    }

    /// A dialog opened since the action began.
    fn opened_a_dialog(&self) -> bool {
        !self.dialog && open_dialog(&self.app, &self.window).is_some()
    }

    /// Watches for what a click did: the control's own state, the focus in a
    /// text field, or a dialog. Also says whether the click counts as done,
    /// which is false for a control that shows it took no click.
    fn watch(&self, control: Option<&Control>, count: u8) -> (Seen, Option<State>, bool) {
        let stateful = control.is_some_and(|control| control.state.shows_a_click());
        let editable = control.is_some_and(Control::editable);
        let deadline = Instant::now()
            + if stateful || editable {
                Duration::from_secs(1)
            } else {
                DIALOG_WAIT
            };
        loop {
            sleep(Duration::from_millis(80));
            let state = control.map(Control::now);
            let seen = control.zip(state).is_some_and(|(control, state)| {
                stateful && state.answers(&control.state, control.role)
                    || editable && control.node.focused() == Some(true)
            });
            if seen || self.opened_a_dialog() {
                return (Ok(()), state, true);
            }
            if Instant::now() < deadline {
                continue;
            }
            let role = control.map_or("", |control| control.role);
            let (reason, took) = if control.is_some_and(|control| control.state.disabled) {
                ("The control is disabled, and nothing changed.", false)
            } else if stateful {
                // A second click undoes the first, and what a button opens
                // can be more than its own state.
                let kept = ["checkbox", "switch", "radio", "tab", OPTION].contains(&role);
                (
                    "The click was sent, but the control's state did not change within a second.",
                    count > 1 || !kept,
                )
            } else if editable {
                (
                    "The click was sent, but the field did not take the keyboard focus.",
                    false,
                )
            } else {
                (
                    "The click was sent, but what was clicked shows no state of its own. Read the page, or the events after this action, for what it did.",
                    true,
                )
            };
            return (Err(reason.into()), state, took);
        }
    }

    fn click_action(&mut self, target: Target, count: u8, until: Instant) -> Result<Value> {
        let (point, viewport, scope, named) = match target {
            Target::Ref(number) => {
                let node = element(self.pid, number)?;
                if !node.within(&self.page) {
                    return Err(stale(number));
                }
                // An option is chosen where it is, never scrolled to.
                let listed =
                    node.role().as_deref() == Some("AXMenuItem") && within(&node) != Within::Page;
                let (node, point, viewport) = if listed {
                    let viewport = self.page.frame().unwrap_or_else(|| node_frame(&node));
                    let point = center(&node_frame(&node));
                    (node, point, viewport)
                } else {
                    self.place(number)?
                };
                let named = json!({"ref": crate::browser_page::ref_name(number)});
                (point, viewport, Some(node), named)
            }
            target => {
                let (listing, mut nodes) = controls(&self.page, until)?;
                let (point, index) = resolve(&listing, &target)?;
                let named = json!({"target": index.map(|index| {
                    let element = &listing.elements[index];
                    json!({"role": element.role, "name": element.name})
                })});
                let scope = index.map(|index| nodes.swap_remove(index));
                (point, listing.viewport, scope, named)
            }
        };
        let mut result = json!({
            "ok": true,
            "action": "click",
            "x": point.0 - viewport.x,
            "y": point.1 - viewport.y,
        });
        for (key, value) in named.as_object().into_iter().flatten() {
            result[key] = value.clone();
        }
        if let Some(node) = &scope
            && node.role().as_deref() == Some("AXMenuItem")
        {
            match within(node) {
                Within::ClosedSelect => {
                    return Err(lost(
                        "That option's select is closed, so nothing was chosen. Click the select, take a new snapshot and click the option.",
                    ));
                }
                Within::OpenSelect => {
                    let option = Control::of(node)
                        .ok_or_else(|| lost("That option is gone. Nothing was chosen."))?;
                    let seen = choose(&option, until)?;
                    result["ok"] = json!(seen.is_ok());
                    result["selected"] = json!(seen.is_ok());
                    report(&mut result, seen);
                    await_dialog(&self.app, &self.window, DIALOG_WAIT);
                    return Ok(result);
                }
                _ => {}
            }
        }
        let control = match &scope {
            Some(node) => Control::of(node),
            None => Control::at(point),
        };
        self.click(point, scope.as_ref(), count)?;
        let (seen, state, took) = self.watch(control.as_ref(), count);
        result["ok"] = json!(took);
        if let Some(state) = state {
            state.write(&mut result);
        }
        report(&mut result, seen);
        Ok(result)
    }

    /// The element of the page that has the keyboard focus.
    fn focus(&self) -> Option<Ax> {
        focus_in_page(self.pid, &self.page)
            .then(|| system().element("AXFocusedUIElement"))
            .flatten()
    }

    /// The same, when it is a text field.
    fn field(&self) -> Option<Ax> {
        self.focus().filter(|focused| {
            focused
                .role()
                .is_some_and(|role| EDITABLE.contains(&role.as_str()))
        })
    }

    /// What is at a few points of the page, the page's own first and last
    /// parts, and how much of each shows, which changes when it scrolls.
    fn places(&self) -> Vec<(Spot, Option<Rect>)> {
        let Some(viewport) = self.page.frame() else {
            return Vec::new();
        };
        let points = (0..12).filter_map(|index| {
            let across = [0.15, 0.5, 0.85][index % 3];
            let down = [0.1, 0.35, 0.6, 0.85][index / 3];
            hit((
                viewport.x + viewport.width * across,
                viewport.y + viewport.height * down,
            ))
        });
        let mut parts = self.page.children();
        if parts.len() > 32 {
            parts.drain(16..parts.len() - 16);
        }
        points
            .chain(parts)
            .map(|node| {
                let frame = node.frame();
                (Spot(node), frame)
            })
            .collect()
    }

    /// Waits for a scroll under way to end, so that the next action finds
    /// things where they stay.
    fn settle(&self) {
        let deadline = Instant::now() + MOVE_WAIT;
        let mut before = self.places();
        while Instant::now() < deadline {
            sleep(Duration::from_millis(120));
            let now = self.places();
            if now == before {
                return;
            }
            before = now;
        }
    }

    fn look(&self) -> Look {
        let focus = self.focus();
        let node = focus.as_ref();
        Look {
            state: node.and_then(Control::of).map(|control| control.state),
            text: node.map(|node| reading(node).text),
            caret: node
                .and_then(Ax::selection)
                .map(|range| (range.location, range.length)),
            places: self.places(),
            focus: focus.map(Spot),
        }
    }

    /// Selects a field's text and deletes it. The selection is made through
    /// accessibility, so no Command key is ever pressed for it.
    fn clear(&mut self, field: &Ax, until: Instant) -> Result<()> {
        let before = reading(field);
        if before.is_empty() {
            return Ok(());
        }
        let whole = CFRange {
            location: 0,
            length: before.units() as CFIndex,
        };
        field.select(whole);
        if !settles(until, || {
            field
                .selection()
                .is_some_and(|range| range.length >= whole.length)
        }) {
            return Err(lost(
                "The field's text could not be selected, so nothing was cleared or typed.",
            ));
        }
        self.hands.key(BACKSPACE, &[]);
        if !settles(until, || reading(field).is_empty()) {
            return Err(lost(format!(
                "The field still holds {} after it was cleared, so nothing was typed.",
                plural(reading(field).characters(), "character", "characters")
            )));
        }
        Ok(())
    }

    fn type_action(
        &mut self,
        text: &str,
        target: Option<u64>,
        clear: bool,
        submit: bool,
        until: Instant,
    ) -> Result<Value> {
        if Instant::now() >= until {
            return Err(out_of_time("No input was sent."));
        }
        if let Some(number) = target {
            let (node, point, _) = self.place(number)?;
            let before = self.focus();
            self.click(point, Some(&node), 1)?;
            sleep(Duration::from_millis(150));
            // A widget may give the focus to a field of its own, but a click
            // that moved no focus would type into some other field.
            if let Some((before, after)) = before.zip(self.focus())
                && before.same(&after)
                && !after.within(&node)
                && !node.within(&after)
            {
                return Err(lost(format!(
                    "{} was clicked, but the keyboard focus stayed in another control, so nothing was typed.",
                    crate::browser_page::ref_name(number)
                )));
            }
        }
        let field = self.field();
        if clear {
            // The field is cleared only with time left to type into it.
            if Instant::now() >= until {
                return Err(out_of_time(
                    "The field was clicked, but nothing was cleared or typed.",
                ));
            }
            let Some(field) = &field else {
                return Err(lost(
                    "clear needs the keyboard focus in a text field of the page, so nothing was typed. Click the field or pass its ref.",
                ));
            };
            self.clear(field, until)?;
        }
        let before = field.as_ref().map(reading);
        let selected = field
            .as_ref()
            .and_then(Ax::selection)
            .map_or(0, |range| range.length.max(0) as usize);
        let total = text.chars().count();
        // What was already done to the field when typing stops early.
        let lead = match (target.is_some(), clear) {
            (true, true) => "The field was clicked and cleared, then typing",
            (true, false) => "The field was clicked, then typing",
            (false, true) => "The field was cleared, then typing",
            (false, false) => "Typing",
        };
        let mut units = [0u16; 2];
        for (sent, character) in text.chars().enumerate() {
            // A browser slow to answer the focus check could hold the
            // answer past the client's timeout.
            if Instant::now() >= until {
                return Err(Error::new(
                    408,
                    format!(
                        "{lead} stopped after {sent} of {} because the browser answered too slowly to finish within the action's 25 seconds. Type the rest in another action.",
                        plural(total, "character", "characters")
                    ),
                )
                .with_code(Code::Timeout));
            }
            if !focus_in_page(self.pid, &self.page) {
                return Err(lost(format!(
                    "The keyboard focus left the page, so typing stopped after {sent} of {}. Click a field in the page first.",
                    plural(total, "character", "characters")
                )));
            }
            self.hands.key(0, character.encode_utf16(&mut units));
            sleep(Duration::from_millis(20));
        }
        let mut result = json!({"ok": true, "action": "type", "characters": total});
        if let Some(number) = target {
            result["ref"] = json!(crate::browser_page::ref_name(number));
        }
        if clear {
            result["cleared"] = json!(true);
        }
        let seen = match field.as_ref().zip(before) {
            None => Err(
                "No text field of the page had the focus, so what the page did with the keys could not be read."
                    .to_owned(),
            ),
            Some((field, before)) => {
                let took = settles(until, || reading(field).took(&before, selected, text));
                let after = reading(field);
                result["field_characters"] = json!(after.characters());
                if took {
                    Ok(())
                } else {
                    Err(format!(
                        "The field does not hold the text as it was typed: it held {} before and holds {} now. The page may have limited, changed or completed it.",
                        plural(before.characters(), "character", "characters"),
                        after.characters(),
                    ))
                }
            }
        };
        if submit {
            if field.is_some() && seen.is_err() {
                // Sending a form with the wrong text cannot be taken back.
                result["submitted"] = json!(false);
            } else {
                if !focus_in_page(self.pid, &self.page) {
                    return Err(lost(
                        "The keyboard focus left the page after typing, so Enter was not pressed.",
                    ));
                }
                self.hands.key(ENTER, &[]);
                await_dialog(&self.app, &self.window, DIALOG_WAIT);
                result["submitted"] = json!(true);
            }
        }
        result["ok"] = json!(seen.is_ok());
        report(&mut result, seen);
        Ok(result)
    }

    fn press_action(&mut self, name: &str, code: u16) -> Result<Value> {
        // Escape only closes things, so it is allowed anywhere in the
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
        let before = self.look();
        self.hands.key(code, &[]);
        let deadline = Instant::now() + MOVE_WAIT;
        let changed = loop {
            sleep(Duration::from_millis(80));
            if self.opened_a_dialog() {
                break true;
            }
            let now = self.look();
            if now != before {
                if now.places != before.places {
                    self.settle();
                }
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
        };
        let mut result = json!({"ok": true, "action": "press", "key": name});
        report(
            &mut result,
            if changed {
                Ok(())
            } else {
                Err("The key was sent, but no change was seen: the focus, its text and state, and the scroll position are as before. Read the events after this action for what the page did.".into())
            },
        );
        Ok(result)
    }

    fn scroll_action(&mut self, dx: i32, dy: i32) -> Result<Value> {
        let viewport = self
            .page
            .frame()
            .ok_or_else(|| lost("The page has no position on screen. No input was sent."))?;
        // Wheel events go to the view under the pointer.
        let point = center(&viewport);
        self.hands.move_to(pointer(), point);
        if !focused_app(self.pid) || !hits(point, self.pid, &self.page) {
            return Err(lost(
                "Something else covers the page center, so no scroll was sent.",
            ));
        }
        let before = self.places();
        self.hands.wheel(dx, dy);
        let deadline = Instant::now() + MOVE_WAIT;
        let moved = loop {
            sleep(Duration::from_millis(80));
            if self.places() != before {
                self.settle();
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
        };
        let mut result = json!({"ok": true, "action": "scroll", "dx": dx, "dy": dy});
        report(
            &mut result,
            if moved {
                Ok(())
            } else {
                Err(
                    "The scroll was sent, but the page was not seen to move. It may be at its end."
                        .into(),
                )
            },
        );
        Ok(result)
    }
}

fn node_frame(node: &Ax) -> Rect {
    node.frame().unwrap_or(Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    })
}

/// A field's text now. A password field reports bullets, never its text.
fn reading(field: &Ax) -> Reading {
    Reading {
        text: field
            .attribute("AXValue")
            .and_then(|value| string_of(value.0, FIELD_UNITS))
            .unwrap_or_default(),
        masked: field.subrole().as_deref() == Some("AXSecureTextField"),
    }
}

/// Whether `done` holds within a second and a half: the browser reports a
/// change to a field a moment after the page has it.
fn settles(until: Instant, done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + left(until, Duration::from_millis(1500));
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(Duration::from_millis(60));
    }
}

/// Every step, the wait for another session's input included, stops at
/// `until`.
pub fn act(pid: i32, input: Input, until: Instant) -> Result<Value> {
    // Without a snapshot that holds it, a ref names nothing, whatever
    // the Accessibility grant, so that answer comes first.
    if let Some(number) = named_ref(&input) {
        known(pid, number)?;
    }
    ready()?;
    let (app, window) = browser(pid)?;
    if input == Input::List {
        let page = page(&window, Some(until))?;
        await_state(pid, &page, Some(until));
        let (listing, _) = controls(&page, until)?;
        let mut document = listing.document();
        document["ok"] = json!(true);
        document["action"] = json!("list_inputs");
        if let Some((dialog, _)) = open_dialog(&app, &window) {
            document["dialog"] = dialog.document(false);
        }
        return Ok(document);
    }
    let open = open_dialog(&app, &window);
    if let Some((dialog, on)) = &open
        && let Some(held) = held_by(dialog, Some(&input), on.same(&window))
    {
        return Err(held);
    }
    let alert = open
        .as_ref()
        .is_some_and(|(dialog, _)| dialog.holds_browser);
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
        if alert && dialog.holds_browser {
            result["ok"] = json!(false);
            report(
                &mut result,
                Err("Escape was sent, but the alert over the browser is still open, so nothing reaches the page. Ask the researcher to answer it.".into()),
            );
        }
    }
    Ok(result)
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
        let page = page(&window, Some(until))?;
        let element = element(pid, number)?;
        if !element.within(&page) {
            return Err(stale(number));
        }
        let status = element.perform("AXScrollToVisible");
        if status == AX_ACTION_UNSUPPORTED {
            return Err(lost(
                "The browser does not scroll that element into view. Scroll by dx and dy instead.",
            ));
        }
        sleep(Duration::from_millis(250));
        let visible = element
            .frame()
            .zip(page.frame())
            .is_some_and(|(frame, viewport)| viewport.shows(&frame));
        let mut result = json!({
            "ok": visible,
            "action": "scroll",
            "ref": crate::browser_page::ref_name(number),
            "visible": visible,
        });
        report(
            &mut result,
            if visible {
                Ok(())
            } else {
                Err("The element's center is still outside the viewport.".into())
            },
        );
        return Ok(result);
    }
    let _lock = InputLock::acquire_until(until)?;
    // Escape closes what the browser shows now, so nothing is raised over it.
    if !(matches!(input, Input::Press(_, ESCAPE)) && focused_app(pid)) {
        activate(&app, &window, pid, until)?;
    }
    let page = match page(&window, Some(until)) {
        Err(_) if matches!(input, Input::Press(_, ESCAPE)) => window.retain(),
        page => page?,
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
        Input::Type {
            text,
            target,
            clear,
            submit,
        } => scene.type_action(&text, target, clear, submit, until),
        Input::Press(name, code) => scene.press_action(name, code),
        Input::Scroll { dx, dy, .. } => scene.scroll_action(dx, dy),
    }
}
