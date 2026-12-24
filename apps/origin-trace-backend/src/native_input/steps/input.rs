//! Trusted clicks, keys and scrolling, each sent only once it is certain that
//! the page gets it. Aiming is in `aim`, typing in `typing`, and what can be
//! seen of an effect in `watch`.
use super::aim::{Last, Mark};
use super::watch::{Effect, Took, loads};
use super::*;
use crate::browser_page::{Own, add_note, ref_name};
use crate::native_input::motion::Toward;

impl<D: Desk> Scene<D> {
    /// Finds what a click names.
    pub(super) fn target(
        &self,
        target: Target,
        result: &mut Value,
        until: Instant,
    ) -> Result<Mark<D::Node>> {
        if let Target::Ref(number) = target {
            result["ref"] = json!(ref_name(number));
            return self.marked(number, until);
        }
        // Only a name is looked for among the controls.
        let (listing, mut nodes) = match target {
            Target::Element { .. } => self.controls(until)?,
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

    /// Runs the action this scene was made for.
    pub fn run(&mut self, until: Instant) -> Result<Value> {
        match self.input.clone() {
            Input::List => unreachable!("answered without a scene"),
            Input::Click { target, count } => self.click_action(target, count, until),
            Input::Hover { target } => self.hover_action(target, until),
            Input::Type {
                text,
                target,
                clear,
                submit,
            } => self.type_action(&text, target, clear, submit, until),
            Input::Press(_, ESCAPE) => self.escape_action(until),
            Input::Press(name, code) => self.press_action(name, code, until),
            Input::Scroll {
                target: Some(number),
                ..
            } => self.reveal_action(number, until),
            Input::Scroll { dx, dy, .. } => self.scroll_action(dx, dy, until),
        }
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
                    let seen = self.choose(&mark, &option, until)?;
                    result["ok"] = json!(seen.is_ok());
                    result["selected"] = json!(seen.is_ok());
                    report(&mut result, seen);
                    self.await_dialog();
                    return Ok(result);
                }
                _ => {}
            }
        }
        let read = |scene: &Self, mark: &Mark<D::Node>, found: &D::Node| {
            let control = if by_point {
                Control::around(found)
            } else {
                Control::of(&mark.node)
            };
            Ok((control, scene.desk.busy() == Some(false), scene.viewport()?))
        };
        let mut ready = self.ready_on(&mut mark, until, by_point, read);
        if ready.is_err() && mark.unseen {
            self.refuse_buried(&mark).map_err(unsent)?;
            if count == 1
                && let Some(took) = self.tick(&mark, &mut result, until)?
            {
                took.write(&mut result);
                add_note(&mut result, mark.note().unwrap_or_default());
                return Ok(result);
            }
            if self.use_surroundings(&mut mark).map_err(unsent)? {
                ready = self.ready_on(&mut mark, until, by_point, read);
            }
        }
        let (point, mut found, (control, idle, viewport)) = ready.map_err(unsent)?;
        self.hands.click(point, 1, mark.held());
        // The first click can change what is there.
        let twice =
            count == 2 && matches!(self.still_on(&mark, point, &mut found, false), Ok(Last::On));
        if twice {
            self.hands.click(point, 2, mark.held());
        }
        place(&mut result, point, viewport);
        let took = self.watch(control.as_ref(), if twice { 2 } else { 1 }, idle);
        took.write(&mut result);
        if count == 2 && !twice {
            result["ok"] = json!(false);
            report(
                &mut result,
                Err("The first click was sent and changed what lies there, so the second was not. Take a new snapshot.".into()),
            );
        }
        if let Some(note) = mark.note() {
            add_note(&mut result, note);
        }
        Ok(result)
    }

    /// Changes a hidden box the way the keyboard does, or answers with nothing
    /// when it does not take the focus. Pages hide the box and draw their own,
    /// and some labels are left out of the accessibility tree.
    fn tick(
        &mut self,
        mark: &Mark<D::Node>,
        result: &mut Value,
        until: Instant,
    ) -> Result<Option<Took>> {
        let control = Control::of(&mark.node);
        mark.node.take_focus();
        if !self.settles(until, || {
            self.focus().is_some_and(|focus| focus.same(&mark.node))
        }) {
            return Ok(None);
        }
        let idle = self.desk.busy() == Some(false);
        let place_of = center(&frame_of(&mark.node));
        place(result, place_of, self.viewport().map_err(unsent)?);
        let mut known = Some(mark.node.clone_handle());
        let stays = self.is_told_apart(mark).map_err(unsent)?;
        self.refuse_under_dialog()?;
        if !(stays
            && self.is_itself(mark, false).map_err(unsent)?
            && self.key(&mut known, (SPACE, &[]), |_, _| false))
        {
            return Err(unsent(lost(format!(
                "{} is a hidden box, and the page took it out or moved the keyboard focus away from it before it could be changed. Take a new snapshot.",
                mark.it()
            ))));
        }
        Ok(Some(self.watch(control.as_ref(), 1, idle)))
    }

    fn press_action(&mut self, name: &str, code: u16, until: Instant) -> Result<Value> {
        const OUTSIDE: &str = "The keyboard focus is not in the page, so no key was sent. Click a control in the page first.";
        if self.focus().is_none() {
            return Err(lost(OUTSIDE));
        }
        let mut tracks = self.track();
        // What the key can change is read from the element that then gets it.
        for _ in 0..4 {
            let before = self.look();
            self.refuse_under_dialog()?;
            let Some(focus) = before.focus() else {
                return Err(lost(OUTSIDE));
            };
            if self.key(&mut Some(focus), (code, &[]), |_, _| false) {
                let effect = self.follow(Some(&before), &mut tracks, toward(name), until);
                return Ok(pressed(name, before.role, effect));
            }
        }
        Err(lost(
            "The page keeps moving the keyboard focus, so no key was sent. Click a control in the page first.",
        ))
    }

    /// Escape only closes and stops things, so it is allowed anywhere in the
    /// browser. Only a question of the browser's own that has the focus keeps
    /// it out, which would take it for an answer.
    fn escape_action(&mut self, until: Instant) -> Result<Value> {
        let elsewhere = || {
            lost(
                "The keyboard focus is not in the capture browser, so no key was sent. Click a control in the page first.",
            )
        };
        if !self.desk.in_front() {
            return Err(elsewhere());
        }
        let mut tracks = self.track();
        let before = self.look();
        let asks = |open: Vec<Opened<D>>| {
            let mut open = open.into_iter();
            open.find(|(dialog, _)| dialog.own == Some(Own::Question))
        };
        let answers = |(dialog, _): Opened<D>| {
            lost(format!(
                "The browser asks the researcher something ({}), and Escape would answer it, so no key was sent. Click the page first, then press Escape.",
                dialog.title
            ))
        };
        let asking = asks(self.refuse_under_dialog()?);
        // What the focus is in can have opened just now.
        let against = std::cell::RefCell::new(None);
        let mut sent = self.key(&mut None, (ESCAPE, &[]), |scene, focus| {
            let open = scene.not_held().map(asks);
            *against.borrow_mut() = match open {
                Err(held) => Some(held),
                Ok(asking) => asking
                    .filter(|(_, window)| focus.within(window))
                    .map(answers),
            };
            against.borrow().is_none()
        });
        let against = against.into_inner().or(asking.map(answers));
        // While a tab shows no page, nothing in it has the focus.
        if !sent && against.is_none() && self.desk.in_front() {
            self.hands.key(ESCAPE, &[]);
            sent = true;
        }
        if !sent {
            let against = against.filter(|_| self.desk.in_front());
            return Err(against.unwrap_or_else(elsewhere));
        }
        let effect = self.follow(Some(&before), &mut tracks, Toward::Any, until);
        let mut result = pressed("Escape", before.role, effect);
        if before.busy == Some(true) {
            let stopped = self.desk.busy() == Some(false);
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
        let (.., mut tracks) = self
            .ready_on(&mut mark, until, false, |scene, _, _| Ok(scene.track()))
            .map_err(unsent)?;
        self.hands.wheel(dx, dy);
        let effect = self.follow(None, &mut tracks, Toward::Wheel { dx, dy }, until);
        let mut result = json!({"ok": true, "action": "scroll", "dx": dx, "dy": dy});
        report(
            &mut result,
            match effect {
                Effect::Seen => Ok(()),
                Effect::Moving => Err("The scroll was sent. Something on the page has been moving since and has not come to rest, so whether the scroll moved it is not known.".into()),
                Effect::Loads | Effect::Nothing => Err("The scroll was sent, but the page was not seen to move. It may be at its end.".into()),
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

/// `role` is of what had the focus, which a page can have moved since it was
/// last looked at: Enter then presses another button than the one meant.
fn pressed(name: &str, role: Option<&str>, effect: Effect) -> Value {
    let mut result = json!({"ok": true, "action": "press", "key": name});
    if let Some(role) = role {
        result["focus_role"] = json!(role);
    }
    report(
        &mut result,
        match effect {
            Effect::Seen => Ok(()),
            Effect::Loads => Err(loads("key")),
            Effect::Moving => Err("The key was sent. Something on the page has been moving since and has not come to rest, so whether the key moved it is not known.".into()),
            Effect::Nothing => Err("The key was sent, but no change was seen: the focus, its text and state, and the scroll position are as before. Read the events after this action for what the page did.".into()),
        },
    );
    result
}

/// Where a key can move what a page shows.
fn toward(key: &str) -> Toward {
    match key {
        "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" | "Home" | "End" => Toward::Vertical,
        "ArrowLeft" | "ArrowRight" => Toward::Horizontal,
        _ => Toward::Any,
    }
}
