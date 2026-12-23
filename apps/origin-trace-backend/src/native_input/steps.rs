//! What puts the steps of one input together: find the control, bring the
//! pointer or the focus to it, look once more, send, and watch what follows.
//! It asks the browser through `Desk` and `Live`, so that a test can stand in
//! for the browser, change it between any two questions and see what was sent
//! all the same.
//!
//! The rule of every step: what is needed later is read first, then a dialog
//! is looked for, and the last question before the button goes down is what
//! lies under the pointer, and before a key where the keyboard focus is.
use super::hands::{Hands, Screen};
use super::*;
use crate::browser_page::{Dialog, PageNode};
use refs::Kept;
use std::time::{Duration, Instant};

mod aim;
mod hover;
mod input;
mod label;
mod living;
mod own;
pub(super) mod refs;
mod typing;
mod watch;

#[cfg(test)]
mod tests;

/// What the steps ask of an element beyond what a snapshot reads of it.
pub(super) trait Live: Node {
    /// Whether both are the same element, which is known without the browser.
    fn same(&self, other: &Self) -> bool;
    fn parent(&self) -> Option<Self>;
    /// Where the selection of a field starts and how long it is, in UTF-16
    /// units.
    fn selection(&self) -> Option<(usize, usize)>;
    fn select(&self, length: usize);
    /// Where one character of a static text is on screen.
    fn character(&self, at: usize) -> Option<Rect>;
    /// Scrolls the element into view, or answers false when the browser does
    /// not do that for it.
    fn reveal(&self) -> bool;
    fn press(&self) -> bool;
    fn take_focus(&self);

    /// Whether the page or the browser still has this element.
    fn lives(&self) -> bool {
        self.role().is_some()
    }
    /// Whether `ancestor` is this element or encloses it.
    fn within(&self, ancestor: &Self) -> bool {
        let mut current = self.clone_handle();
        for _ in 0..96 {
            if current.same(ancestor) {
                return true;
            }
            match current.parent() {
                Some(parent) => current = parent,
                None => return false,
            }
        }
        false
    }
}

/// The nodes of a page that show, with their refs.
pub(super) struct Showing {
    pub nodes: Vec<(u64, PageNode)>,
    /// The page was not read to its end.
    pub cut: bool,
}

/// The browser, the pointer and the clock, as the steps ask for them. Every
/// method but `now`, `sleep`, `pointer` and `owns` asks the browser or macOS,
/// which takes time in which the page can change.
pub(super) trait Desk {
    type Node: Live;
    type Screen: Screen;
    fn now(&self) -> Instant;
    fn sleep(&self, time: Duration);
    fn pointer(&self) -> (f64, f64);
    /// Whether an element is one of this browser's.
    fn owns(&self, node: &Self::Node) -> bool;
    /// The topmost element at a screen point, across all applications.
    fn hit(&self, point: (f64, f64)) -> Option<Self::Node>;
    /// Whether this browser is the app in front.
    fn in_front(&self) -> bool;
    /// The element with the keyboard focus, across all applications.
    fn focused(&self) -> Option<Self::Node>;
    /// Whether the tab in front loads something.
    fn busy(&self) -> Option<bool>;
    /// The open dialogs, each with the window it is in, the one that matters
    /// most first.
    fn dialogs(&self) -> Vec<(Dialog<Self::Node>, Self::Node)>;
    /// The dialog that `window` still is or holds.
    fn dialog_in(&self, window: &Self::Node) -> Option<Dialog<Self::Node>>;
    /// Brings a window of the browser to the front.
    fn raise(&self, window: &Self::Node, until: Instant) -> Result<()>;
    /// Whether a dialog that holds the window it lies on lies on this one.
    fn covers(&self, dialog: &Dialog<Self::Node>, on: &Self::Node) -> bool;
    /// What a ref names.
    fn kept(&self, number: u64) -> Result<Kept<Self::Node>>;
    /// The same, once `page` has made its element anew and the ref names the
    /// one that took its place. `place` is where the old one was last seen, if
    /// it was since the snapshot.
    fn again(
        &self,
        number: u64,
        page: &Self::Node,
        place: Option<Rect>,
        until: Instant,
    ) -> Result<Kept<Self::Node>>;
    /// The ref of an element, or of the one around it that has one.
    fn ref_of(&self, node: &Self::Node) -> Option<u64>;
    fn showing(&self, page: &Self::Node, until: Instant) -> Result<Showing>;
}

/// Everything an action works on: the browser, its page, what was asked, and
/// the keys and the button it holds.
pub(super) struct Scene<D: Desk> {
    pub desk: D,
    pub page: D::Node,
    pub input: Input,
    /// A dialog was open when this was last looked at before an event.
    pub dialog: bool,
    pub hands: Hands<D::Screen>,
}

/// An open dialog and the window it is in.
type Opened<D> = (Dialog<<D as Desk>::Node>, <D as Desk>::Node);

/// What an action could see of its own effect: nothing against it, or why it
/// cannot be confirmed.
type Seen = std::result::Result<(), String>;

/// How long a click or a key has to open a dialog before the answer.
const DIALOG_WAIT: Duration = Duration::from_millis(400);

/// The answer when an action's deadline passed before a step could finish.
/// `done` says what was or was not sent.
pub(super) fn out_of_time(done: &str) -> Error {
    Error::new(
        408,
        format!(
            "The browser answered too slowly for this action to finish within its 25 seconds. {done}"
        )
        .trim_end(),
    )
    .with_code(Code::Timeout)
}

/// Adds to a failure of a step before the first event that nothing was sent,
/// unless it says so itself.
pub(super) fn unsent(error: Error) -> Error {
    let said = ["o input was sent", "othing was sent"]
        .iter()
        .any(|said| error.message.contains(said));
    if said {
        error
    } else {
        error.with_note(" No input was sent.")
    }
}

/// A ref the latest snapshot does not hold, or whose element has left
/// the page. The page is still there, so the answer is a new snapshot,
/// not a new session.
pub(super) fn stale(number: u64) -> Error {
    Error::conflict(format!(
        "{} is not in the latest page snapshot. Call get_browser_snapshot and use a ref from it.",
        crate::browser_page::ref_name(number)
    ))
    .with_code(Code::StateConflict)
}

fn center(frame: &Rect) -> (f64, f64) {
    (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0)
}

/// Adds where the pointer went, in points of the page.
fn place(result: &mut Value, point: (f64, f64), viewport: Rect) {
    result["x"] = json!(point.0 - viewport.x);
    result["y"] = json!(point.1 - viewport.y);
}

pub(super) fn report(result: &mut Value, seen: Seen) {
    result["confirmed"] = json!(seen.is_ok());
    if let Err(reason) = seen {
        result["unconfirmed"] = json!(reason);
    }
}

fn frame_of(node: &impl Node) -> Rect {
    node.frame().unwrap_or(Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    })
}

/// What a node sits in, from its ancestors.
fn within<N: Live>(node: &N) -> Within {
    let mut parent = node.parent();
    for _ in 0..8 {
        let Some(current) = parent else { break };
        let role = current.role().unwrap_or_default();
        if !matches!(role.as_str(), "AXMenu" | "AXGroup") {
            return Within::Page.child(&current, &role, current.subrole().as_deref());
        }
        parent = current.parent();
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
fn takes_text(node: &impl Node) -> bool {
    node.role()
        .is_some_and(|role| EDITABLE.contains(&role.as_str()))
}

/// Whether an element is a control of its own, which a click acts on.
fn is_control(node: &impl Node) -> bool {
    node.role()
        .is_some_and(|role| short_role(&role, node.subrole().as_deref()).is_some())
}

/// The short role of a control, or `None` for anything else.
fn role_of<N: Live>(node: &N) -> Option<&'static str> {
    let role = node.role()?;
    let within = match role.as_str() {
        // What these are depends on what they sit in.
        "AXMenuItem" | "AXStaticText" | "AXIncrementor" => within(node),
        _ => Within::Page,
    };
    within.control(&role, node.subrole().as_deref())
}

/// A control with its role and the state it showed when it was looked at.
struct Control<N> {
    node: N,
    role: &'static str,
    within: Within,
    state: State,
    /// Where a slider stands.
    number: Option<f64>,
    /// A link to a page, which a click on it loads.
    leads: bool,
}

impl<N: Live> Control<N> {
    fn of(node: &N) -> Option<Self> {
        let within = within(node);
        let role = within.control(&node.role()?, node.subrole().as_deref())?;
        Some(Self {
            node: node.clone_handle(),
            role,
            within,
            state: State::read(node, role, within),
            number: number_of(node, role),
            leads: role == "link"
                && node
                    .url()
                    .is_some_and(|url| !url.starts_with("javascript:")),
        })
    }
    /// The control a node is or is in.
    fn around(node: &N) -> Option<Self> {
        let mut node = node.clone_handle();
        for _ in 0..6 {
            if let Some(control) = Self::of(&node) {
                return Some(control);
            }
            node = node.parent()?;
        }
        None
    }
    /// Its state and where a slider stands now, unless the page has dropped it.
    fn now(&self) -> Option<(State, Option<f64>)> {
        self.node.lives().then(|| {
            (
                State::read(&self.node, self.role, self.within),
                number_of(&self.node, self.role),
            )
        })
    }
    /// The select an option belongs to.
    fn select(&self) -> Option<N> {
        let mut node = self.node.parent()?;
        for _ in 0..8 {
            if node.role().as_deref() == Some("AXPopUpButton") {
                return Some(node);
            }
            node = node.parent()?;
        }
        None
    }
}

fn number_of(node: &impl Node, role: &str) -> Option<f64> {
    (role == "slider").then(|| node.value_number()).flatten()
}

impl<D: Desk> Scene<D> {
    /// What is left of `most` before an action's deadline.
    fn left(&self, until: Instant, most: Duration) -> Duration {
        most.min(until.saturating_duration_since(self.desk.now()))
    }

    /// Whether `done` holds within a second and a half: the browser reports a
    /// change to a field a moment after the page has it.
    fn settles(&self, until: Instant, done: impl Fn() -> bool) -> bool {
        let deadline = self.desk.now() + self.left(until, Duration::from_millis(1500));
        loop {
            if done() {
                return true;
            }
            if self.desk.now() >= deadline {
                return false;
            }
            self.desk.sleep(Duration::from_millis(60));
        }
    }

    fn viewport(&self) -> Result<Rect> {
        self.page
            .frame()
            .ok_or_else(|| lost("The page has no position on screen."))
    }

    fn in_page(&self, node: &D::Node) -> bool {
        self.desk.owns(node) && node.within(&self.page)
    }

    /// The element of the page that has the keyboard focus, which is not in
    /// the address bar, a browser dialog or a menu.
    fn focus(&self) -> Option<D::Node> {
        let focus = self.desk.focused()?;
        (self.desk.in_front() && self.in_page(&focus)).then_some(focus)
    }

    /// Looks again for a dialog that keeps this input from the page. One can
    /// open while the control is looked for, brought into view and aimed at,
    /// and the browser then drops the click or the key without a word.
    /// Answers with those that do not.
    fn refuse_under_dialog(&mut self) -> Result<Vec<Opened<D>>> {
        let open = self.not_held()?;
        self.dialog = !open.is_empty();
        Ok(open)
    }
    fn not_held(&self) -> Result<Vec<Opened<D>>> {
        let open = self.desk.dialogs();
        let held = open.iter().find_map(|(dialog, on)| {
            held_by(dialog, Some(&self.input), || self.desk.covers(dialog, on))
        });
        held.map_or(Ok(open), Err)
    }

    /// A dialog opened since the input was sent. One of the page's was not
    /// open before: it keeps every input out.
    fn opened_a_dialog(&self) -> bool {
        self.desk
            .dialogs()
            .first()
            .is_some_and(|(dialog, _)| !self.dialog || dialog.kind.is_from_page())
    }

    /// Waits a moment for a dialog, which a click or a key can make the page
    /// open.
    fn await_dialog(&self) {
        let deadline = self.desk.now() + DIALOG_WAIT;
        while self.desk.dialogs().is_empty() && self.desk.now() < deadline {
            self.desk.sleep(Duration::from_millis(80));
        }
    }

    /// Presses a key where `allowed` says that it may go, and answers whether
    /// it did. `known` is the element already allowed, and is kept from one key
    /// to the next. The last question before the key is what has the focus.
    fn key(
        &mut self,
        known: &mut Option<D::Node>,
        (code, text): (u16, &[u16]),
        allowed: impl Fn(&Self, &D::Node) -> bool,
    ) -> bool {
        for _ in 0..5 {
            let Some(focus) = self.desk.focused() else {
                self.desk.sleep(Duration::from_millis(40));
                continue;
            };
            if known.as_ref().is_some_and(|known| known.same(&focus)) {
                self.hands.key(code, text);
                return true;
            }
            if !(self.desk.owns(&focus) && allowed(self, &focus)) {
                return false;
            }
            *known = Some(focus);
        }
        false
    }

    /// The page's controls, read for up to four seconds and never past `until`.
    fn controls(&self, until: Instant) -> Result<(Listing, Vec<D::Node>)> {
        controls(&self.page, self.desk.now(), until, || self.desk.now())
    }
}

/// The page's controls, read for up to four seconds and never past `until`.
/// A listing cut short by the deadline is not resolved against, so a name
/// is never matched in part of the page.
pub(super) fn controls<N: Node>(
    page: &N,
    start: Instant,
    until: Instant,
    now: impl Fn() -> Instant,
) -> Result<(Listing, Vec<N>)> {
    let limit = (start + Duration::from_secs(4)).min(until);
    let listing = collect(page.clone_handle(), Some(limit));
    if now() >= until {
        return Err(out_of_time(""));
    }
    listing.ok_or_else(|| lost("The page has no position on screen."))
}
