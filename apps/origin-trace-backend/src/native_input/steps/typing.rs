//! Typing into fields: plain text one character at a time, a date or a time
//! part by part, each read back from the field afterwards.
use super::aim::{Mark, texts_in};
use super::*;
use crate::browser_page::{add_note, ref_name};
use crate::count_text::plural;
use crate::native_input::fill::{self, Part, Shown, segments};
use crate::native_input::readback::Reading;

fn is_date(node: &impl Node) -> bool {
    matches!(node.role().as_deref(), Some("AXDateField" | "AXTimeField"))
}

/// What a field holds now. A password field reports bullets, never its text.
pub(super) fn reading<N: Live>(field: &N) -> Reading {
    let role = field.role().unwrap_or_default();
    let counted = matches!(role.as_str(), "AXIncrementor" | "AXSlider");
    if is_date(field) {
        return Reading {
            text: fill::moment(field).unwrap_or_default(),
            masked: false,
            number: None,
        };
    }
    Reading {
        text: field.value_text().unwrap_or_default(),
        masked: field.subrole().as_deref() == Some("AXSecureTextField"),
        number: counted.then(|| field.value_number()).flatten(),
    }
}

/// What to type into each part of `field`, or why its text is refused before
/// anything is sent. `None` for a field that takes plain text.
fn split<N: Live>(field: &N, text: &str) -> Result<Option<Vec<Part>>> {
    let role = field.role();
    if role.as_deref() == Some("AXColorWell") {
        return Err(lost(
            "A color field takes no text: it opens the browser's own color picker, which these tools do not drive. Ask the researcher to choose the color. Nothing was sent.",
        ));
    }
    if !is_date(field) {
        return Ok(None);
    }
    let shown = segments(field).iter().map(Shown::read).collect::<Vec<_>>();
    fill::parts(&shown, text).map(Some).map_err(Error::bad)
}

/// Whether `label`, a text or a group of the page, is what names `field`.
fn names<N: Live>(label: &N, field: &N) -> bool {
    let name = clean_name(&field.name());
    texts_in(label).iter().any(|text| {
        let text = clean_name(&text.value_text().unwrap_or_default());
        !text.is_empty() && name.contains(&text)
    })
}

/// What a click on the element a ref names led to.
struct Entered<N> {
    mark: Mark<N>,
    number: u64,
    /// What to type into the parts of a date field, when the ref names one.
    parts: Option<Vec<Part>>,
}

impl<N: Live> Entered<N> {
    /// Whether `field` is what the ref names, or belongs to it.
    fn is_for(&self, field: &N) -> bool {
        let node = &self.mark.node;
        field.within(node) || node.within(field) || names(node, field)
    }
}

impl<D: Desk> Scene<D> {
    /// The field of the page that has the keyboard focus.
    fn field(&self) -> Option<D::Node> {
        let focus = self.focus()?;
        // The focus is on one part of a date field.
        let mut node = focus.clone_handle();
        for _ in 0..5 {
            if is_date(&node) {
                return Some(node);
            }
            let Some(parent) = node.parent() else {
                break;
            };
            node = parent;
        }
        takes_text(&focus).then_some(focus)
    }

    /// The last look before the first key of a text: for a dialog, and whether
    /// what was clicked still is what its ref named.
    fn before_keys(
        &mut self,
        entered: Option<&mut Entered<D::Node>>,
        until: Instant,
    ) -> Result<()> {
        let Some(entered) = entered.filter(|entered| entered.mark.node.lives()) else {
            return self.refuse_under_dialog().map(drop);
        };
        if !self.is_told_apart(&entered.mark)? {
            self.find_again(&mut entered.mark, until)?;
        }
        self.refuse_under_dialog()?;
        self.is_itself(&entered.mark, true).map(drop)
    }

    /// Presses a key while the focus is in `field`.
    fn key_in(&mut self, field: &D::Node, code: u16) -> bool {
        self.key(&mut None, (code, &[]), |scene, focus| {
            scene.desk.in_front() && focus.within(field)
        })
    }

    /// Selects a field's text and deletes it. The selection is made through
    /// accessibility, so no Command key is ever pressed for it.
    fn clear(
        &mut self,
        field: &D::Node,
        entered: Option<&mut Entered<D::Node>>,
        until: Instant,
    ) -> Result<()> {
        let before = reading(field);
        if before.is_empty() {
            return Ok(());
        }
        let whole = before.units();
        field.select(whole);
        if !self.settles(until, || {
            field.selection().is_some_and(|(_, length)| length >= whole)
        }) {
            return Err(lost(
                "The field's text could not be selected, so nothing was cleared or typed.",
            ));
        }
        self.before_keys(entered, until)?;
        if !self.key_in(field, BACKSPACE) {
            return Err(lost(
                "The keyboard focus left the field, so nothing was cleared or typed.",
            ));
        }
        if !self.settles(until, || reading(field).is_empty()) {
            return Err(lost(format!(
                "The field still holds {} after it was cleared, so nothing was typed.",
                plural(reading(field).characters(), "character", "characters")
            )));
        }
        Ok(())
    }

    /// Clicks the element a ref names, so that its field has the focus.
    fn enter(&mut self, number: u64, text: &str, until: Instant) -> Result<Entered<D::Node>> {
        let mut mark = self.marked(number, until).map_err(unsent)?;
        // Known only by then: what a date is typed as depends on the field.
        let parts = split(&mark.node, text)?;
        let before = self.focus();
        let (point, ..) = self
            .ready_on(&mut mark, until, false, |_, _, _| Ok(()))
            .map_err(unsent)?;
        self.hands.click(point, 1, mark.held());
        self.desk.sleep(Duration::from_millis(150));
        let entered = Entered {
            mark,
            number,
            parts,
        };
        // A widget may give the focus to a field of its own, but a click
        // that moved no focus would type into some other field.
        if let Some((before, after)) = before.zip(self.focus())
            && before.same(&after)
            && !entered.is_for(&self.field().unwrap_or(after))
        {
            return Err(lost(format!(
                "{} was clicked, but the keyboard focus stayed in another control, so nothing was typed.",
                ref_name(number)
            )));
        }
        Ok(entered)
    }

    /// Types the digits of each part of a date or time field into it.
    fn type_parts(
        &mut self,
        field: &D::Node,
        parts: &[Part],
        entered: Option<&mut Entered<D::Node>>,
        until: Instant,
    ) -> Result<Seen> {
        let segments = segments(field);
        // Nothing to compare would count as a field that holds it all.
        if parts.is_empty() || segments.len() != parts.len() {
            return Err(lost(
                "The date field changed its parts, so nothing was typed. Take a new snapshot.",
            ));
        }
        self.before_keys(entered, until)?;
        for (done, (segment, part)) in segments.iter().zip(parts).enumerate() {
            let shows = || Shown::read(segment).value == Some(part.value);
            if shows() {
                continue;
            }
            let stopped = || {
                format!(
                    "typing stopped after {done} of the field's {} parts",
                    parts.len()
                )
            };
            let refused = || {
                lost(format!(
                    "A part of the field did not take the keyboard focus, so {}.",
                    stopped()
                ))
            };
            segment.take_focus();
            let focused = || self.focus().is_some_and(|focus| focus.same(segment));
            if !self.settles(until, focused) {
                return Err(if self.desk.now() >= until {
                    out_of_time(&format!("In a date field, {}.", stopped()))
                } else {
                    refused()
                });
            }
            let mut known = Some(segment.clone_handle());
            let mut units = [0u16; 2];
            for (sent, digit) in part.digits.chars().enumerate() {
                let digit = digit.encode_utf16(&mut units);
                if !self.key(&mut known, (0, digit), |_, _| false) {
                    if sent == 0 {
                        return Err(refused());
                    }
                    // A part that is full gives the focus to the next one.
                    break;
                }
                self.desk.sleep(Duration::from_millis(20));
            }
            if !self.settles(until, shows) {
                return Ok(Err(
                    "A part of the field did not take its number. The page may limit or change what the field holds; read the field before you go on.".into(),
                ));
            }
        }
        // The page can change what one part holds once another has its number.
        let holds = || {
            let mut both = segments.iter().zip(parts);
            both.all(|(segment, part)| Shown::read(segment).value == Some(part.value))
        };
        Ok(if self.settles(until, holds) {
            Ok(())
        } else {
            Err("The field does not hold that date or time. The page may limit or change what it holds; read the field before you go on.".into())
        })
    }

    /// Types `text` character by character into what has the focus. A page can
    /// give each character a field of its own, but once the text began in a
    /// field, the rest does not go to something that takes none, where the keys
    /// would be commands of the page.
    fn type_plain(
        &mut self,
        text: &str,
        lead: &str,
        in_field: bool,
        entered: Option<&mut Entered<D::Node>>,
        until: Instant,
    ) -> Result<()> {
        self.before_keys(entered, until)?;
        let total = text.chars().count();
        let mut units = [0u16; 2];
        let mut known = None;
        for (sent, character) in text.chars().enumerate() {
            // A browser slow to answer the focus check could hold the
            // answer past the client's timeout.
            if self.desk.now() >= until {
                return Err(Error::new(
                    408,
                    format!(
                        "{lead} stopped after {sent} of {} because the browser answered too slowly to finish within the action's 25 seconds. Type the rest in another action.",
                        plural(total, "character", "characters")
                    ),
                )
                .with_code(Code::Timeout));
            }
            let key = (0, &*character.encode_utf16(&mut units));
            if !self.key(&mut known, key, |scene, focus| {
                scene.desk.in_front() && scene.in_page(focus) && (!in_field || takes_text(focus))
            }) {
                let left = if self.focus().is_some() {
                    "field for something that takes no text"
                } else {
                    "page"
                };
                return Err(lost(format!(
                    "The keyboard focus left the {left}, so typing stopped after {sent} of {}. Click a field in the page first.",
                    plural(total, "character", "characters")
                )));
            }
            self.desk.sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// Presses Enter in a field that holds what was typed, or says why not.
    /// Sending a form with the wrong text cannot be taken back.
    fn submit(&mut self, field: &D::Node) -> Seen {
        if self.refuse_under_dialog().is_err() {
            return Err(
                "The field holds the text, but a dialog opened then, so Enter was not pressed."
                    .into(),
            );
        }
        if !self.key_in(field, ENTER) {
            return Err("The field holds the text, but the keyboard focus had left it by then, so Enter was not pressed.".into());
        }
        self.await_dialog();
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
        if self.desk.now() >= until {
            return Err(unsent(out_of_time("")));
        }
        let mut entered = match target {
            Some(number) => Some(self.enter(number, text, until)?),
            None => None,
        };
        // What is refused now is only the typing.
        let after_click = |error: Error| {
            let refused = matches!(error.reason.code, Code::DialogOpen | Code::StateConflict);
            if target.is_some() && refused {
                error.with_note(" The field had been clicked before that.")
            } else {
                error
            }
        };
        let field = self.field();
        let mut elsewhere = None;
        let parts = match &mut entered {
            Some(entered) if entered.parts.is_some() => {
                let count = entered.parts.as_ref().map_or(0, Vec::len);
                if !field.as_ref().is_some_and(|field| {
                    field.within(&entered.mark.node) && segments(field).len() == count
                }) {
                    return Err(lost(format!(
                        "{0} was clicked, but the page moved the keyboard focus somewhere else than into {0}, so nothing was typed. Take a new snapshot: the page may have opened a picker of its own for the date.",
                        ref_name(entered.number)
                    )));
                }
                entered.parts.clone()
            }
            _ => {
                if let Some((entered, field)) = entered.as_mut().zip(field.as_ref())
                    && !entered.is_for(field)
                    // A page can make a field anew when it is clicked.
                    && (entered.mark.node.lives()
                        || self.find_again(&mut entered.mark, until).is_err()
                        || !entered.is_for(field))
                {
                    elsewhere = Some(format!(
                        "The page gave the keyboard focus to another field than {}, and the text was typed there.",
                        ref_name(entered.number)
                    ));
                }
                match &field {
                    Some(field) => split(field, text)?,
                    None => None,
                }
            }
        };
        if clear && parts.is_none() {
            // The field is cleared only with time left to type into it.
            if self.desk.now() >= until {
                return Err(out_of_time(
                    "The field was clicked, but nothing was cleared or typed.",
                ));
            }
            let Some(field) = &field else {
                return Err(lost(
                    "clear needs the keyboard focus in a text field of the page, so nothing was typed. Click the field or pass its ref.",
                ));
            };
            self.clear(field, entered.as_mut(), until)
                .map_err(after_click)?;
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
                let seen = self
                    .type_parts(field, &parts, entered.as_mut(), until)
                    .map_err(after_click)?;
                result["field_characters"] = json!(reading(field).characters());
                seen
            }
            (field, _) => {
                let before = field.as_ref().map(reading);
                let selected = field
                    .as_ref()
                    .and_then(Live::selection)
                    .map_or(0, |(_, length)| length);
                // What was already done to the field when typing stops early.
                let lead = match (target.is_some(), clear) {
                    (true, true) => "The field was clicked and cleared, then typing",
                    (true, false) => "The field was clicked, then typing",
                    (false, true) => "The field was cleared, then typing",
                    (false, false) => "Typing",
                };
                self.type_plain(text, lead, field.is_some(), entered.as_mut(), until)
                    .map_err(after_click)?;
                match field.as_ref().zip(before) {
                    None => Err(
                        "No text field of the page had the focus, so what the page did with the keys could not be read."
                            .to_owned(),
                    ),
                    Some((field, before)) => {
                        let took =
                            self.settles(until, || reading(field).took(&before, selected, text));
                        let after = reading(field);
                        result["field_characters"] = json!(after.characters());
                        let on = self.field().filter(|on| !on.same(field));
                        if took {
                            Ok(())
                        } else if on.is_some() {
                            Err(format!(
                                "The page moved the keyboard focus on to another field while the text was typed, as it does with one box for each digit of a code: the first field holds {} now, and the rest went to what had the focus. Take a new snapshot to see what each of them holds.",
                                plural(after.characters(), "character", "characters"),
                            ))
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
            if let Err(reason) = &mut seen {
                reason.push_str(" So Enter was not pressed.");
                result["submitted"] = json!(false);
            } else if let (Some(_), Some(entered)) = (&elsewhere, &entered) {
                seen = Err(format!(
                    "The text went to another field than {}, so Enter was not pressed. Look with a new snapshot, and press Enter if that is the right one.",
                    ref_name(entered.number)
                ));
                result["submitted"] = json!(false);
            } else if let Some(field) = &field {
                seen = self.submit(field);
                result["submitted"] = json!(seen.is_ok());
            }
        }
        result["ok"] = json!(seen.is_ok());
        report(&mut result, seen);
        for note in [
            entered
                .as_ref()
                .and_then(|entered| entered.mark.note())
                .map(str::to_owned),
            elsewhere,
        ]
        .into_iter()
        .flatten()
        {
            add_note(&mut result, &note);
        }
        Ok(result)
    }
}
