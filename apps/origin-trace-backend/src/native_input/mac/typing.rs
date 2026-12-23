//! Typing into fields: plain text one character at a time, a date or a time
//! part by part, each read back from the field afterwards.
use super::aim::texts_in;
use super::dialog::await_dialog;
use super::input::{DIALOG_WAIT, Scene, Seen, report, takes_text};
use super::*;
use crate::browser_page::{add_note, ref_name};
use crate::count_text::plural;
use crate::native_input::fill::{self, Part};
use crate::native_input::readback::Reading;

/// The parts of a date field are found this far below it.
const PART_NODES: usize = 60;

fn is_date(node: &Ax) -> bool {
    matches!(node.role().as_deref(), Some("AXDateField" | "AXTimeField"))
}

/// What a field holds now. A password field reports bullets, never its text.
pub(super) fn reading(field: &Ax) -> Reading {
    let role = field.role().unwrap_or_default();
    let counted = matches!(role.as_str(), "AXIncrementor" | "AXSlider");
    let text = field
        .attribute("AXValue")
        .and_then(|value| string_of(value.0, FIELD_UNITS))
        .filter(|text| !text.is_empty())
        .or_else(|| {
            (role == "AXIncrementor")
                .then(|| field.number_text())
                .flatten()
        });
    Reading {
        text: text.unwrap_or_default(),
        masked: field.subrole().as_deref() == Some("AXSecureTextField"),
        number: counted.then(|| field.value_number()).flatten(),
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

/// The parts of a date or time field, in the order it shows them.
fn segments(field: &Ax) -> Vec<Ax> {
    let mut stack = field.children();
    stack.reverse();
    let mut found = Vec::new();
    for _ in 0..PART_NODES {
        let Some(node) = stack.pop() else { break };
        if node.role().as_deref() == Some("AXIncrementor") {
            found.push(node);
            continue;
        }
        let mut children = node.children();
        children.reverse();
        stack.extend(children);
    }
    found
}

/// What to type into each part of `field`, or why its text is refused before
/// anything is sent. `None` for a field that takes plain text.
fn split(field: &Ax, text: &str) -> Result<Option<Vec<Part>>> {
    let role = field.role();
    if role.as_deref() == Some("AXColorWell") {
        return Err(lost(
            "A colour field takes no text: it opens the browser's own colour picker, which these tools do not drive. Ask the researcher to choose the colour. Nothing was sent.",
        ));
    }
    if !is_date(field) {
        return Ok(None);
    }
    let most = segments(field)
        .iter()
        .map(|part| part.number("AXMaxValue").unwrap_or_default() as u32)
        .collect::<Vec<_>>();
    fill::parts(&most, text)
        .map(Some)
        .map_err(|reason| Error::bad(reason))
}

/// Whether `label`, a text or a group of the page, is what names `field`.
fn names(label: &Ax, field: &Ax) -> bool {
    let name = clean_name(&field.name());
    texts_in(label).iter().any(|text| {
        let text = clean_name(&text.value_text().unwrap_or_default());
        !text.is_empty() && name.contains(&text)
    })
}

impl Scene {
    /// The field of the page that has the keyboard focus.
    fn field(&self) -> Option<Ax> {
        let focus = self.focus()?;
        // The focus is on one part of a date field.
        let mut node = focus.retain();
        for _ in 0..5 {
            if is_date(&node) {
                return Some(node);
            }
            let Some(parent) = node.element("AXParent") else {
                break;
            };
            node = parent;
        }
        takes_text(&focus).then_some(focus)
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

    /// Clicks the element a ref names, so that its field has the focus.
    /// `parts` are what to type, which can be known only by then.
    fn enter(
        &mut self,
        number: u64,
        text: &str,
        until: Instant,
    ) -> Result<(Option<Vec<Part>>, Option<&'static str>)> {
        let mut mark = self.marked(number, until).map_err(unsent)?;
        let parts = split(&mark.node, text)?;
        let before = self.focus();
        let point = self.aim(&mut mark, until).map_err(unsent)?;
        self.hands.click(point, 1);
        sleep(Duration::from_millis(150));
        // A widget may give the focus to a field of its own, but a click
        // that moved no focus would type into some other field.
        if let Some((before, after)) = before.zip(self.focus())
            && before.same(&after)
            && !after.within(&mark.node)
            && !mark.node.within(&after)
            && !names(&mark.node, &self.field().unwrap_or(after))
        {
            return Err(lost(format!(
                "{} was clicked, but the keyboard focus stayed in another control, so nothing was typed.",
                ref_name(number)
            )));
        }
        Ok((parts, mark.note()))
    }

    /// Types the digits of each part of a date or time field into it.
    fn type_parts(
        &mut self,
        field: &Ax,
        parts: &[Part],
        text: &str,
        until: Instant,
    ) -> Result<Seen> {
        let segments = segments(field);
        for (done, (segment, part)) in segments.iter().zip(parts).enumerate() {
            let shows = || segment.value_number() == Some(part.value);
            if shows() {
                continue;
            }
            let stopped = || {
                format!(
                    "typing stopped after {done} of the field's {} parts",
                    parts.len()
                )
            };
            segment.set_true("AXFocused");
            let focused = || self.focus().is_some_and(|focus| focus.same(segment));
            if !settles(until, focused) {
                return Err(if Instant::now() >= until {
                    out_of_time(&format!("In a date field, {}.", stopped()))
                } else {
                    lost(format!(
                        "A part of the field did not take the keyboard focus, so {}.",
                        stopped()
                    ))
                });
            }
            let mut units = [0u16; 2];
            for digit in part.digits.chars() {
                self.hands.key(0, digit.encode_utf16(&mut units));
                sleep(Duration::from_millis(20));
            }
            if !settles(until, shows) {
                return Ok(Err(
                    "A part of the field did not take its number. The page may limit or change what the field holds; read the field before you go on.".into(),
                ));
            }
        }
        let holds = || fill::same(&field.value_text().unwrap_or_default(), text);
        Ok(if settles(until, holds) {
            Ok(())
        } else {
            Err("The field does not hold that date or time. The page may limit or change what it holds; read the field before you go on.".into())
        })
    }

    /// Types `text` character by character into what has the focus.
    fn type_plain(&mut self, text: &str, lead: &str, until: Instant) -> Result<()> {
        let total = text.chars().count();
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
        Ok(())
    }

    pub(super) fn type_action(
        &mut self,
        text: &str,
        target: Option<u64>,
        clear: bool,
        submit: bool,
        until: Instant,
    ) -> Result<Value> {
        if Instant::now() >= until {
            return Err(unsent(out_of_time("")));
        }
        let (mut parts, note) = match target {
            Some(number) => self.enter(number, text, until)?,
            None => (None, None),
        };
        let field = self.field();
        if let Some(field) = &field
            && parts.is_none()
        {
            parts = split(field, text)?;
        }
        if clear && parts.is_none() {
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
        let total = text.chars().count();
        let mut result = json!({"ok": true, "action": "type", "characters": total});
        if let Some(number) = target {
            result["ref"] = json!(ref_name(number));
        }
        if clear {
            result["cleared"] = json!(true);
        }
        let mut seen = match (&field, parts) {
            (Some(field), Some(parts)) => {
                let seen = self.type_parts(field, &parts, text, until)?;
                result["field_characters"] = json!(reading(field).characters());
                seen
            }
            (field, _) => {
                let before = field.as_ref().map(reading);
                let selected = field
                    .as_ref()
                    .and_then(Ax::selection)
                    .map_or(0, |range| range.length.max(0) as usize);
                // What was already done to the field when typing stops early.
                let lead = match (target.is_some(), clear) {
                    (true, true) => "The field was clicked and cleared, then typing",
                    (true, false) => "The field was clicked, then typing",
                    (false, true) => "The field was cleared, then typing",
                    (false, false) => "Typing",
                };
                self.type_plain(text, lead, until)?;
                match field.as_ref().zip(before) {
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
                }
            }
        };
        if submit {
            // Sending a form with the wrong text cannot be taken back.
            if let Err(reason) = &mut seen {
                reason.push_str(" So Enter was not pressed.");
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
        if let Some(note) = note {
            add_note(&mut result, note);
        }
        Ok(result)
    }
}
