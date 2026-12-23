//! What an input did, as far as the page shows it.
use super::input::{Control, DIALOG_WAIT, Scene, Seen, takes_text};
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
pub(super) struct Look {
    at: At,
    /// Whether the tab loads something.
    pub busy: Option<bool>,
}
impl Look {
    /// Whether `now` shows that a key did something. A tab that finishes
    /// loading does that by itself, unless the key was Escape, which stops it.
    fn answered(&self, now: &Self, stops: bool) -> bool {
        self.at != now.at
            || match (self.busy, now.busy) {
                (Some(false), Some(true)) => true,
                (Some(true), Some(false)) => stops,
                _ => false,
            }
    }
}
#[derive(PartialEq)]
struct At {
    focus: Option<Spot>,
    state: Option<State>,
    text: Option<Reading>,
    caret: Option<(CFIndex, CFIndex)>,
}
/// An element, equal to another handle of the same one.
struct Spot(Ax);
impl PartialEq for Spot {
    fn eq(&self, other: &Self) -> bool {
        self.0.same(&other.0)
    }
}

/// Elements spread over the page, and where each has been.
pub(super) struct Tracks {
    nodes: Vec<Ax>,
    tracks: Vec<Track>,
    clip: Rect,
}

impl Tracks {
    fn see(&mut self, at: Duration) {
        for (node, track) in self.nodes.iter().zip(&mut self.tracks) {
            track.see(node.frame(), at);
        }
    }
}

/// What followed a key or the wheel.
pub(super) enum Effect {
    Seen,
    /// Something moves, which the page may do of its own accord.
    Moving,
    Nothing,
}

impl Scene {
    pub(super) fn busy(&self) -> Option<bool> {
        tabs::busy(&self.app, Instant::now() + Duration::from_secs(1))
    }

    pub(super) fn look(&self) -> Look {
        let focus = self.focus();
        let node = focus.as_ref();
        let state = node.and_then(Control::of).map(|control| control.state);
        let text = node.map(reading);
        let caret = node
            .and_then(Ax::selection)
            .map(|range| (range.location, range.length));
        Look {
            at: At {
                state,
                text,
                caret,
                focus: focus.map(Spot),
            },
            busy: self.busy(),
        }
    }

    /// What is at a few points of the page and the page's own first and last
    /// parts, looked at twice, so that what moves already is known.
    pub(super) fn track(&self) -> Tracks {
        let clip = super::input::frame_of(&self.page);
        let points = (0..12).filter_map(|index| {
            let across = [0.15, 0.5, 0.85][index % 3];
            let down = [0.1, 0.35, 0.6, 0.85][index / 3];
            hit((clip.x + clip.width * across, clip.y + clip.height * down))
        });
        let mut parts = self.page.children();
        if parts.len() > 32 {
            parts.drain(16..parts.len() - 16);
        }
        let mut nodes: Vec<Ax> = Vec::new();
        for node in points.chain(parts) {
            if !node.same(&self.page) && !nodes.iter().any(|known| known.same(&node)) {
                nodes.push(node);
            }
        }
        let first = nodes.iter().map(Node::frame).collect::<Vec<_>>();
        sleep(Duration::from_millis(120));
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
    /// what a key could change at the focus, and whether the key was Escape.
    pub(super) fn follow(
        &self,
        before: Option<(&Look, bool)>,
        tracks: &mut Tracks,
        toward: Toward,
        until: Instant,
    ) -> Effect {
        let sent = Instant::now();
        let mut seen: Option<Duration> = None;
        loop {
            sleep(left(until, Duration::from_millis(80)));
            if self.opened_a_dialog() {
                return Effect::Seen;
            }
            let at = sent.elapsed();
            tracks.see(at);
            if seen.is_none()
                && before.is_some_and(|(before, stops)| before.answered(&self.look(), stops))
            {
                seen = Some(at);
            }
            let out_of_time = Instant::now() >= until;
            match (movement(&tracks.tracks, toward, &tracks.clip, at), seen) {
                (Movement::Done, _) => return Effect::Seen,
                (Movement::Under, None) if at >= REST || out_of_time => return Effect::Moving,
                (Movement::Under, Some(seen)) if at - seen >= SETTLE || out_of_time => {
                    return Effect::Seen;
                }
                (Movement::Under, _) => {}
                // A page scrolls to what got the focus a moment later.
                (Movement::None, Some(seen)) if at - seen >= Duration::from_millis(200) => {
                    return Effect::Seen;
                }
                (Movement::None, Some(_)) => {}
                (Movement::None, None) if at >= START || out_of_time => return Effect::Nothing,
                (Movement::None, None) => {}
            }
        }
    }

    /// Watches for what a click did: the control's own state, the focus in a
    /// text field, a dialog, or a page that is left. `idle` says that the tab
    /// loaded nothing before the click. Also says whether the click counts as
    /// done, which is false for a control that shows it took no click.
    pub(super) fn watch(
        &self,
        control: Option<&Control>,
        count: u8,
        idle: bool,
    ) -> (Seen, Option<State>, bool) {
        let stateful = control
            .is_some_and(|control| control.state.shows_a_click() || control.number.is_some());
        let editable = control.is_some_and(|control| takes_text(&control.node));
        let deadline = Instant::now()
            + if stateful || editable {
                Duration::from_secs(1)
            } else {
                DIALOG_WAIT
            };
        loop {
            sleep(Duration::from_millis(80));
            let now = control.and_then(Control::now);
            let state = now.as_ref().map(|now| now.state);
            let seen = control.zip(now.as_ref()).is_some_and(|(before, now)| {
                stateful
                    && (now.state.answers(&before.state, before.role)
                        || now.number != before.number)
                    || editable && self.has_focus(&before.node)
            });
            let leaves = || !self.page.lives() || idle && self.busy() == Some(true);
            if seen || self.opened_a_dialog() || leaves() {
                return (Ok(()), state, true);
            }
            if Instant::now() < deadline {
                continue;
            }
            let role = control.map_or("", |control| control.role);
            let (reason, took) = if control.is_some_and(|control| control.state.disabled) {
                ("The control is disabled, and nothing changed.", false)
            } else if control.is_some() && now.is_none() {
                (
                    "The click was sent. The page has removed the control since or made it anew, so its state after the click could not be read. If that was between the press and the release, the page got no click. Take a new snapshot.",
                    true,
                )
            } else if stateful {
                // A second click undoes the first, what a button opens can be
                // more than its own state, and a slider can stand where it was
                // clicked already.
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

    /// Whether a field, or a part of one, has the keyboard focus.
    pub(super) fn has_focus(&self, node: &Ax) -> bool {
        node.focused() == Some(true) || self.focus().is_some_and(|focus| focus.within(node))
    }
}

/// The options of a select are drawn by macOS in a menu of its own, away
/// from where the page says they are, so one is chosen through accessibility:
/// the page gets the same `input` and `change` events as for a person.
pub(super) fn choose(scene: &Scene, option: &Control, until: Instant) -> Result<Seen> {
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
    // A dialog of the page's change handler stops the page, which then shows
    // the old value until it is answered. Only a choice runs that handler.
    let asked = std::cell::Cell::new(false);
    let chosen = wait(&|| {
        asked.set(scene.opened_a_dialog());
        asked.get() || select.value_text().as_deref() == Some(name.as_str())
    });
    if asked.get() {
        return Ok(Ok(()));
    }
    // Choosing leaves the list open; pressing the select closes it.
    sleep(Duration::from_millis(150));
    if select.expanded() == Some(true) && !scene.opened_a_dialog() {
        select.perform("AXPress");
    }
    let closed = wait(&|| select.expanded() != Some(true) || scene.opened_a_dialog());
    Ok(match (chosen, closed) {
        (true, true) => Ok(()),
        (true, false) => {
            Err("The option was chosen, but the list is still open. press Escape closes it.".into())
        }
        (false, _) => Err("The select does not show that option as its value.".into()),
    })
}
