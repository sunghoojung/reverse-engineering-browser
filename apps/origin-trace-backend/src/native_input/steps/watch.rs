//! What an input did, as far as the page shows it.
use super::aim::Mark;
use super::typing::reading;
use super::*;
use crate::native_input::motion::{Movement, Toward, Track, movement};
use crate::native_input::readback::Reading;

/// How long a key or the wheel has to change something. The browser scrolls
/// smoothly and reports the new places a moment later.
const START: Duration = Duration::from_millis(900);
/// How long something that began to move has to come to rest.
const REST: Duration = Duration::from_millis(4000);
/// The same once the input is known to have done something.
const SETTLE: Duration = Duration::from_millis(1000);

/// What a key can change at the keyboard focus: where the focus is, and the
/// state, text, value and caret of what has it.
pub(super) struct Look<N> {
    at: At<N>,
    /// Whether the tab loads something.
    pub busy: Option<bool>,
    /// The short role of what has the focus, `page` when that is the page
    /// itself, and `other` for a part of it that is no control.
    pub role: Option<&'static str>,
}
impl<N: Live> Look<N> {
    /// Whether `now` shows that a key did something. A tab that finishes
    /// loading does that by itself, unless the key was Escape, which stops it.
    fn answered(&self, now: &Self, stops: bool) -> bool {
        self.at != now.at || stops && (self.busy, now.busy) == (Some(true), Some(false))
    }
    /// The element that had the focus.
    pub fn focus(&self) -> Option<N> {
        self.at.focus.as_ref().map(Node::clone_handle)
    }
}
struct At<N> {
    focus: Option<N>,
    state: Option<State>,
    text: Option<Reading>,
    caret: Option<(usize, usize)>,
}
impl<N: Live> PartialEq for At<N> {
    fn eq(&self, other: &Self) -> bool {
        let same = match (&self.focus, &other.focus) {
            (Some(one), Some(other)) => one.same(other),
            (one, other) => one.is_none() && other.is_none(),
        };
        same && (self.state, &self.text, self.caret) == (other.state, &other.text, other.caret)
    }
}

/// Elements spread over the page, and where each has been.
pub(super) struct Tracks<N> {
    nodes: Vec<N>,
    tracks: Vec<Track>,
    clip: Rect,
}

impl<N: Node> Tracks<N> {
    fn see(&mut self, at: Duration) {
        for (node, track) in self.nodes.iter().zip(&mut self.tracks) {
            track.see(node.frame(), at);
        }
    }
}

/// What followed a key or the wheel.
pub(super) enum Effect {
    Seen,
    /// The tab began to load a page, which it can also do by itself.
    Loads,
    /// Something moves, which the page may do of its own accord.
    Moving,
    Nothing,
}

/// Why a page that loads after an input confirms nothing.
pub(super) fn loads(input: &str) -> String {
    format!(
        "The {input} was sent, and the tab began to load a page. A page can do that by itself too, with a timer, so it is not certain that the {input} did it. wait until load names the page that came."
    )
}

/// What followed a click.
pub(super) struct Took {
    seen: Seen,
    state: Option<State>,
    /// Whether the click counts as done, which is false for a control that
    /// shows it took none.
    done: bool,
}
impl Took {
    pub fn write(self, result: &mut Value) {
        result["ok"] = json!(self.done);
        if let Some(state) = self.state {
            state.write(result);
        }
        report(result, self.seen);
    }
}

impl<D: Desk> Scene<D> {
    pub(super) fn look(&self) -> Look<D::Node> {
        let focus = self.focus();
        let node = focus.as_ref();
        let control = node.and_then(Control::of);
        let role = node.map(|node| match (&control, node.role().as_deref()) {
            (Some(control), _) => control.role,
            // One part of a date has the focus.
            (_, Some("AXIncrementor")) => Control::around(node).map_or("other", |field| field.role),
            (_, Some("AXWebArea")) => "page",
            _ => "other",
        });
        Look {
            role,
            at: At {
                state: control.map(|control| control.state),
                text: node.map(reading),
                caret: node.and_then(Live::selection),
                focus,
            },
            busy: self.desk.busy(),
        }
    }

    /// What is at a few points of the page and the page's own first and last
    /// parts, looked at twice, so that what moves already is known.
    pub(super) fn track(&self) -> Tracks<D::Node> {
        let clip = frame_of(&self.page);
        let points = (0..12).filter_map(|index| {
            let across = [0.15, 0.5, 0.85][index % 3];
            let down = [0.1, 0.35, 0.6, 0.85][index / 3];
            self.desk
                .hit((clip.x + clip.width * across, clip.y + clip.height * down))
        });
        let mut parts = self.page.children();
        if parts.len() > 32 {
            parts.drain(16..parts.len() - 16);
        }
        let mut nodes: Vec<D::Node> = Vec::new();
        for node in points.chain(parts) {
            if !node.same(&self.page) && !nodes.iter().any(|known| known.same(&node)) {
                nodes.push(node);
            }
        }
        let first = nodes.iter().map(Node::frame).collect::<Vec<_>>();
        self.desk.sleep(Duration::from_millis(120));
        let tracks = nodes
            .iter()
            .zip(first)
            .map(|(node, first)| Track::new(first, node.frame()))
            .collect();
        Tracks {
            nodes,
            tracks,
            clip,
        }
    }

    /// Watches what follows a key or the wheel until it is seen and has come to
    /// rest, so that the next action finds things where they stay. `before` is
    /// what a key could change at the focus.
    pub(super) fn follow(
        &self,
        before: Option<&Look<D::Node>>,
        tracks: &mut Tracks<D::Node>,
        toward: Toward,
        until: Instant,
    ) -> Effect {
        let stops = matches!(self.input, Input::Press(_, ESCAPE));
        let idle = before.is_some_and(|before| before.busy == Some(false));
        let sent = self.desk.now();
        let mut seen: Option<Duration> = None;
        // A page that is left takes the focus and all that shows with it.
        let mut leaves = false;
        loop {
            self.desk.sleep(self.left(until, Duration::from_millis(80)));
            if self.opened_a_dialog() {
                return Effect::Seen;
            }
            let now = self.desk.now();
            let at = now.saturating_duration_since(sent);
            tracks.see(at);
            if seen.is_none()
                && let Some(before) = before
            {
                let look = self.look();
                leaves |= idle && look.busy == Some(true) || !self.page.lives();
                if !leaves && before.answered(&look, stops) {
                    seen = Some(at);
                }
            }
            let done = || {
                if leaves && seen.is_none() {
                    Effect::Loads
                } else {
                    Effect::Seen
                }
            };
            let out_of_time = now >= until;
            match (movement(&tracks.tracks, toward, &tracks.clip, at), seen) {
                (Movement::Done, _) => return done(),
                (Movement::Under, None) if at >= REST || out_of_time => {
                    return if leaves {
                        Effect::Loads
                    } else {
                        Effect::Moving
                    };
                }
                (Movement::Under, Some(seen)) if at - seen >= SETTLE || out_of_time => {
                    return Effect::Seen;
                }
                (Movement::Under, _) => {}
                // A page scrolls to what got the focus a moment later.
                (Movement::None, Some(seen)) if at - seen >= Duration::from_millis(200) => {
                    return Effect::Seen;
                }
                (Movement::None, Some(_)) => {}
                (Movement::None, None) if at >= START || out_of_time => {
                    return if leaves {
                        Effect::Loads
                    } else {
                        Effect::Nothing
                    };
                }
                (Movement::None, None) => {}
            }
        }
    }

    /// Watches for what a click did: the control's own state, the focus in a
    /// text field, a dialog, or the page a link leads to. `idle` says that the
    /// tab loaded nothing before the click.
    pub(super) fn watch(&self, control: Option<&Control<D::Node>>, count: u8, idle: bool) -> Took {
        let stateful = control
            .is_some_and(|control| control.state.shows_a_click() || control.number.is_some());
        let editable = control.is_some_and(|control| takes_text(&control.node));
        let deadline = self.desk.now()
            + if stateful || editable {
                Duration::from_secs(1)
            } else {
                DIALOG_WAIT
            };
        let mut leaves = false;
        loop {
            self.desk.sleep(Duration::from_millis(80));
            let now = control.and_then(Control::now);
            let state = now.map(|(state, _)| state);
            let seen = control.zip(now).is_some_and(|(before, (state, number))| {
                stateful && (state.answers(&before.state, before.role) || number != before.number)
                    || editable && self.has_focus(&before.node)
            });
            leaves = leaves || !self.page.lives() || idle && self.desk.busy() == Some(true);
            let led = leaves && control.is_some_and(|control| control.leads);
            if seen || led || self.opened_a_dialog() {
                return Took {
                    seen: Ok(()),
                    state,
                    done: true,
                };
            }
            if self.desk.now() < deadline {
                continue;
            }
            let role = control.map_or("", |control| control.role);
            let (reason, done) = if control.is_some_and(|control| control.state.disabled) {
                (
                    "The control is disabled, and nothing changed.".to_owned(),
                    false,
                )
            } else if leaves {
                (loads("click"), true)
            } else if control.is_some() && now.is_none() {
                (
                    "The click was sent. The page has removed the control since or made it anew, so its state after the click could not be read. If that was between the press and the release, the page got no click. Take a new snapshot.".to_owned(),
                    true,
                )
            } else if stateful {
                // A second click undoes the first, what a button opens can be
                // more than its own state, and a slider can stand where it was
                // clicked already.
                let kept = ["checkbox", "switch", "radio", "tab", OPTION].contains(&role);
                (
                    "The click was sent, but the control's state did not change within a second."
                        .to_owned(),
                    count > 1 || !kept,
                )
            } else if editable {
                (
                    "The click was sent, but the field did not take the keyboard focus.".to_owned(),
                    false,
                )
            } else {
                (
                    "The click was sent, but what was clicked shows no state of its own. Read the page, or the events after this action, for what it did.".to_owned(),
                    true,
                )
            };
            return Took {
                seen: Err(reason),
                state,
                done,
            };
        }
    }

    /// Whether a field, or a part of one, has the keyboard focus.
    fn has_focus(&self, node: &D::Node) -> bool {
        node.focused() == Some(true) || self.focus().is_some_and(|focus| focus.within(node))
    }

    /// The options of a select are drawn by macOS in a menu of its own, away
    /// from where the page says they are, so one is chosen through
    /// accessibility: the page gets the same `input` and `change` events as for
    /// a person.
    pub(super) fn choose(
        &mut self,
        mark: &Mark<D::Node>,
        option: &Control<D::Node>,
        until: Instant,
    ) -> Result<Seen> {
        let select = option
            .select()
            .ok_or_else(|| lost("That option's select is gone. Nothing was chosen."))?;
        if option.state.disabled {
            return Err(lost("That option is disabled, so it was not chosen."));
        }
        let name = option.node.value_text().unwrap_or_default();
        let stays = self.is_told_apart(mark).map_err(unsent)?;
        self.refuse_under_dialog()?;
        if !(stays && self.is_itself(mark, false).map_err(unsent)?) {
            return Err(lost(
                "The page has taken that option out or made it anew. Nothing was chosen. Take a new snapshot.",
            ));
        }
        if !option.node.press() {
            return Err(lost(
                "The browser refused to choose that option. Nothing was chosen.",
            ));
        }
        let wait = |done: &dyn Fn() -> bool| {
            let deadline = self.desk.now() + self.left(until, Duration::from_secs(1));
            while !done() {
                if self.desk.now() >= deadline {
                    return false;
                }
                self.desk.sleep(Duration::from_millis(80));
            }
            true
        };
        // A dialog of the page's change handler stops the page, which then
        // shows the old value until it is answered. Only a choice runs that
        // handler.
        let asked = std::cell::Cell::new(false);
        let chosen = wait(&|| {
            asked.set(self.opened_a_dialog());
            asked.get() || select.value_text().as_deref() == Some(name.as_str())
        });
        if asked.get() {
            return Ok(Ok(()));
        }
        // Choosing leaves the list open; pressing the select closes it.
        self.desk.sleep(Duration::from_millis(150));
        if select.expanded() == Some(true) && !self.opened_a_dialog() {
            select.press();
        }
        let closed = wait(&|| select.expanded() != Some(true) || self.opened_a_dialog());
        Ok(match (chosen, closed) {
            (true, true) => Ok(()),
            (true, false) => Err(
                "The option was chosen, but the list is still open. press Escape closes it.".into(),
            ),
            (false, _) => Err("The select does not show that option as its value.".into()),
        })
    }
}
