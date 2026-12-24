//! Trusted mouse and keyboard input for an agent's own capture browser.
//!
//! Pages tell script events (`isTrusted` false) from user input, so input is
//! sent the way a person sends it: macOS Quartz events, after the capture
//! browser is brought to the front. The browser's accessibility tree locates
//! the page and its controls, including inside cross-origin frames. There is
//! no Chrome DevTools Protocol and no page JavaScript.
//!
//! Input must never reach browser controls, browser dialogs or another
//! application, and must never leave a key or the mouse button down (see
//! `hands`). So a click is sent only after a hit test shows the element
//! under the point belongs to the page (and to the named control), and a key
//! only while the keyboard focus is inside the page, each asked as the last
//! thing before the event (see `steps`). Only left clicks exist,
//! since a context menu would reach browser features. macOS must grant
//! Accessibility to the app that started the session; without it nothing is
//! sent. Input moves the real pointer, so one lock serializes it across every
//! session on the machine.
//!
//! The macOS frameworks are loaded at run time, only when input is used. The
//! backend binary also runs as the sandboxed JavaScript analysis worker, and
//! that process must not load window-server frameworks.
// The platform-independent parts below are used by the macOS layer and the
// tests; other platforms only validate requests and refuse.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
use crate::browser_page::Own;
use crate::error::{Code, Error, Result};
use serde_json::{Value, json};

pub const MAX_ELEMENTS: usize = 200;
const MAX_NODES: usize = 6000;
const MAX_DEPTH: usize = 64;
pub(crate) const NAME_CHARS: usize = 120;
/// Keeps one typing action well inside a client's 30-second call timeout.
pub const MAX_TEXT: usize = 200;
const MAX_COORDINATE: f64 = 100_000.0;
const MAX_SCROLL: i64 = 10_000;

/// Apple accessibility roles of controls an agent can act on, with the short
/// names agents use. A subrole can refine a role.
const ROLES: [(&str, Option<&str>, &str); 20] = [
    ("AXCheckBox", Some("AXSwitch"), "switch"),
    ("AXCheckBox", None, "checkbox"),
    ("AXRadioButton", Some("AXTabButton"), "tab"),
    ("AXRadioButton", None, "radio"),
    ("AXTextField", Some("AXSecureTextField"), "password"),
    ("AXTextField", Some("AXSearchField"), "searchfield"),
    ("AXTextField", None, "textfield"),
    ("AXButton", None, "button"),
    ("AXLink", None, "link"),
    ("AXTextArea", None, "textarea"),
    ("AXPopUpButton", None, "popup"),
    ("AXComboBox", None, "combobox"),
    ("AXMenuItem", None, "menuitem"),
    ("AXMenuButton", None, "menubutton"),
    ("AXSlider", None, "slider"),
    ("AXIncrementor", None, "spinbutton"),
    ("AXDateField", None, "datefield"),
    ("AXTimeField", None, "timefield"),
    ("AXColorWell", None, "color"),
    ("AXDisclosureTriangle", None, "disclosure"),
];

/// An option of a list box. The browser gives it no role of its own.
pub(crate) const OPTION: &str = "option";

const ESCAPE: u16 = 53;
const SPACE: u16 = 49;
const BACKSPACE: u16 = 51;
const ENTER: u16 = 36;

/// Named keys for `press`, with their macOS virtual key codes.
pub const KEYS: [(&str, u16); 13] = [
    ("Enter", ENTER),
    ("Tab", 48),
    ("Escape", ESCAPE),
    ("Backspace", BACKSPACE),
    ("Space", SPACE),
    ("ArrowLeft", 123),
    ("ArrowRight", 124),
    ("ArrowDown", 125),
    ("ArrowUp", 126),
    ("PageDown", 121),
    ("PageUp", 116),
    ("Home", 115),
    ("End", 119),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl Rect {
    /// Whether `frame` can be seen and clicked here, its center included.
    /// The browser cuts a frame to what its scrolled containers show, and
    /// reports one that is scrolled out at their edge, with no height or
    /// width left or with one point of it.
    pub(crate) fn shows(&self, frame: &Rect) -> bool {
        let (x, y) = (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
        frame.width > 1.0 && frame.height > 1.0 && self.contains(x, y)
    }
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
    fn intersect(&self, other: &Rect) -> Rect {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Rect {
            x,
            y,
            width: ((self.x + self.width).min(other.x + other.width) - x).max(0.0),
            height: ((self.y + self.height).min(other.y + other.height) - y).max(0.0),
        }
    }
}

/// One control of the page. Frames are in screen points; `clip` is the part
/// of the screen its enclosing frames leave visible.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub role: &'static str,
    pub name: String,
    pub frame: Rect,
    pub clip: Rect,
    pub frame_depth: u32,
    pub state: State,
}

impl Element {
    /// A box to tick that a page has shrunk to nothing, so that its label or a
    /// drawing of the page's own stands for it. It is clicked through those.
    fn is_hidden_box(&self) -> bool {
        let (x, y) = (
            self.frame.x + self.frame.width / 2.0,
            self.frame.y + self.frame.height / 2.0,
        );
        matches!(self.role, "checkbox" | "radio" | "switch")
            && (self.frame.width <= 1.0 || self.frame.height <= 1.0)
            && self.clip.contains(x, y)
    }
}

/// The controls of the page, and the page viewport in screen points.
#[derive(Debug, PartialEq)]
pub struct Listing {
    pub viewport: Rect,
    pub elements: Vec<Element>,
    pub truncated: bool,
}

/// What the accessibility tree must answer for one node. The attributes with
/// a default are read only by the page snapshot, tab strip and menu lookups
/// in `browser_page`.
pub trait Node: Sized {
    fn role(&self) -> Option<String>;
    fn subrole(&self) -> Option<String>;
    fn name(&self) -> String;
    fn frame(&self) -> Option<Rect>;
    fn checked(&self) -> Option<bool>;
    /// The document address of a web area, or a link's target.
    fn url(&self) -> Option<String>;
    fn children(&self) -> Vec<Self>;
    /// Another reference to the same element, kept for refs.
    fn clone_handle(&self) -> Self;
    /// A number that stays the same for one element. Two elements have two, but
    /// for a rare chance.
    fn identity(&self) -> Option<u64> {
        None
    }
    /// `AXValue` when it is text: static text, a field's value, a pop-up's
    /// selected item.
    fn value_text(&self) -> Option<String> {
        None
    }
    /// `AXValue` when it is a number: a slider, or 1 for a selected tab.
    fn value_number(&self) -> Option<f64> {
        None
    }
    /// The smallest and the largest number it takes, and its value as the page
    /// words it.
    fn least(&self) -> Option<f64> {
        None
    }
    fn limit(&self) -> Option<f64> {
        None
    }
    fn value_shown(&self) -> Option<String> {
        None
    }
    /// A heading's level, from 1.
    fn level(&self) -> Option<u32> {
        None
    }
    fn enabled(&self) -> Option<bool> {
        None
    }
    fn focused(&self) -> Option<bool> {
        None
    }
    /// Whether an option or a tab is the selected one.
    fn selected(&self) -> Option<bool> {
        None
    }
    /// Whether a control that opens something has it open; `None` for one
    /// that opens nothing.
    fn expanded(&self) -> Option<bool> {
        None
    }
    /// Whether a window keeps the whole app waiting for an answer.
    fn modal(&self) -> bool {
        false
    }
    /// The buttons macOS presses for Return and Escape in an alert.
    fn default_button(&self) -> Option<Self> {
        None
    }
    fn cancel_button(&self) -> Option<Self> {
        None
    }
    /// Whether a web area has finished loading (`AXLoaded`).
    fn loaded(&self) -> Option<bool> {
        None
    }
    /// A menu item's key equivalent and its modifier mask, where 0 means
    /// Command alone; `None` unless both were read.
    fn key_equivalent(&self) -> Option<(String, i64)> {
        None
    }
    /// `AXIdentifier`, a name the app gives the element for automation.
    fn identifier(&self) -> Option<String> {
        None
    }
    /// The `id` and the classes an element of a page has in its markup, or the
    /// view class of one of the browser's own.
    fn dom_id(&self) -> Option<String> {
        None
    }
    fn classes(&self) -> Vec<String> {
        Vec::new()
    }
    /// What describes the element to a screen reader beside its name: its help
    /// text, and what the browser gives as custom content.
    fn described(&self) -> Vec<String> {
        Vec::new()
    }
}

pub(crate) fn short_role(role: &str, subrole: Option<&str>) -> Option<&'static str> {
    ROLES
        .iter()
        .find(|(apple, refined, _)| {
            *apple == role && refined.is_none_or(|refined| subrole == Some(refined))
        })
        .map(|(_, _, short)| *short)
}

/// Page text is untrusted data: keep it short, single-line and printable.
pub(crate) fn clean_name(text: &str) -> String {
    clean_text(text, NAME_CHARS).0
}

/// Single-line printable text of at most `limit` characters, and whether
/// any was cut.
pub(crate) fn clean_text(text: &str, limit: usize) -> (String, bool) {
    let mut out = String::new();
    let mut count = 0usize;
    for word in text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
    {
        let separator = usize::from(count > 0);
        let length = word.chars().count();
        if count + separator + length > limit {
            if count < limit {
                out.extend(std::iter::repeat_n(' ', separator));
                out.extend(word.chars().take(limit - count - separator));
            }
            return (out.trim_end().to_owned(), true);
        }
        if separator == 1 {
            out.push(' ');
        }
        out.push_str(word);
        count += separator + length;
    }
    (out, false)
}

pub(crate) fn expired(deadline: Option<std::time::Instant>) -> bool {
    deadline.is_some_and(|deadline| std::time::Instant::now() > deadline)
}

/// The tab's web page: the largest HTTP(S) web area in the window. DevTools,
/// side panels and browser pages (`chrome://`, `brave://`) are never chosen,
/// and the search does not enter a page's own frames.
pub fn find_page<N: Node>(window: N, deadline: Option<std::time::Instant>) -> Option<N> {
    let mut queue = std::collections::VecDeque::from([(window, 0usize)]);
    let mut visited = 0;
    let mut best: Option<(f64, N)> = None;
    while let Some((node, depth)) = queue.pop_front() {
        visited += 1;
        if visited > 2000 || expired(deadline) {
            break;
        }
        if node.role().as_deref() == Some("AXWebArea") {
            let web = node
                .url()
                .is_some_and(|url| url.starts_with("http://") || url.starts_with("https://"));
            if web
                && let Some(frame) = node.frame()
                && best
                    .as_ref()
                    .is_none_or(|(area, _)| frame.width * frame.height > *area)
            {
                best = Some((frame.width * frame.height, node));
            }
            continue;
        }
        if depth < 30 {
            for child in node.children() {
                queue.push_back((child, depth + 1));
            }
        }
    }
    best.map(|(_, node)| node)
}

/// The page's controls in document order, nested frames included, within
/// fixed node, depth, element and time budgets. The second vector holds the
/// node of each listed control, for hit tests.
pub fn collect<N: Node>(
    page: N,
    deadline: Option<std::time::Instant>,
) -> Option<(Listing, Vec<N>)> {
    let viewport = page.frame()?;
    let mut listing = Listing {
        viewport,
        elements: Vec::new(),
        truncated: false,
    };
    let mut nodes = Vec::new();
    let mut stack = vec![(page, 0usize, 0u32, viewport, true, Within::Page)];
    let mut visited = 0;
    while let Some((node, depth, frame_depth, clip, root, within)) = stack.pop() {
        visited += 1;
        if visited > MAX_NODES || expired(deadline) {
            listing.truncated = true;
            break;
        }
        let role = node.role().unwrap_or_default();
        let (frame_depth, clip) = if role == "AXWebArea" && !root {
            // A frame shows only the part of itself that its parent shows.
            let clip = node.frame().map_or(clip, |frame| clip.intersect(&frame));
            (frame_depth + 1, clip)
        } else {
            (frame_depth, clip)
        };
        let children = if depth < MAX_DEPTH {
            node.children()
        } else {
            Vec::new()
        };
        let subrole = node.subrole();
        let inside = within.child(&node, &role, subrole.as_deref());
        if let Some(short) = within.control(&role, subrole.as_deref())
            && let Some(frame) = node.frame()
        {
            if listing.elements.len() == MAX_ELEMENTS {
                listing.truncated = true;
                break;
            }
            listing.elements.push(Element {
                role: short,
                name: control_name(&node, short),
                frame,
                clip,
                frame_depth,
                state: State::read(&node, short, within),
            });
            nodes.push(node);
        }
        stack.extend(
            children
                .into_iter()
                .rev()
                .map(|child| (child, depth + 1, frame_depth, clip, false, inside)),
        );
    }
    Some((listing, nodes))
}

impl Listing {
    fn visible(&self, element: &Element) -> bool {
        element.clip.shows(&element.frame)
    }
    pub fn document(&self) -> Value {
        let round = |value: f64| (value * 10.0).round() / 10.0;
        json!({
            "viewport": {"width": round(self.viewport.width), "height": round(self.viewport.height)},
            "elements": self.elements.iter().enumerate().map(|(index, element)| {
                let mut item = json!({
                    "index": index,
                    "role": element.role,
                    "name": element.name,
                    "x": round(element.frame.x - self.viewport.x),
                    "y": round(element.frame.y - self.viewport.y),
                    "width": round(element.frame.width),
                    "height": round(element.frame.height),
                    "visible": self.visible(element),
                    "frame_depth": element.frame_depth,
                });
                element.state.write(&mut item);
                item
            }).collect::<Vec<_>>(),
            "truncated": self.truncated,
        })
    }
}

mod aim;
mod fill;
mod grant;
mod hands;
mod motion;
mod parse;
mod readback;
mod state;
mod steps;

pub(crate) use fill::{FieldKind, hex, moment};
pub use grant::*;
pub use parse::*;
pub use state::*;

fn untrusted() -> Error {
    let named = grant_subject();
    Error::conflict(format!(
        "macOS has not granted Accessibility to the app that started this session{named}, so nothing was sent to the browser. Grant it in System Settings > Privacy & Security > Accessibility: Origin Trace for app sessions, or the terminal or T3 Code app for sessions started from reb-api. Then retry.",
    ))
    .with_code(Code::DependencyUnavailable)
}

/// The refusal while a dialog of the page waits for an answer: the page and
/// its input stand still until then.
fn dialog_open(kind: crate::browser_page::DialogKind) -> Error {
    Error::conflict(format!(
        "The page's {} dialog is open and nothing else reaches the page until it is answered, so nothing was sent. get_browser_snapshot shows it under dialog; answer it with browser_action answer_dialog.",
        kind.name()
    ))
    .with_code(Code::DialogOpen)
}

/// The refusal while a box of the browser's own takes what is meant for the
/// page. Without it a click, a key and a menu command are all sent, answered as
/// done, and dropped.
fn own_dialog_open(own: Own, title: &str) -> Error {
    let named = if title.is_empty() {
        String::new()
    } else {
        format!(" ({title})")
    };
    let what = match own {
        // The menu commands that act on the page are disabled.
        Own::Sheet { .. } => {
            "The browser has a box of its own open on this window{named}, which takes every click and key, and Back, Forward and Reload, until it closes"
        }
        Own::Alert => {
            "macOS shows an alert of the browser's own over every window{named}, which takes every click, key and menu command until it closes"
        }
        Own::Print => {
            "The browser's print preview is open over the page{named} and takes every click, key and menu command until it closes"
        }
        Own::SignIn => {
            "The browser asks for a user name and a password{named} before it shows this page, and takes every click and key until that is answered"
        }
        Own::Question | Own::Unknown => "The browser has a box of its own open{named}",
    }
    .replace("{named}", &named);
    let next = match own {
        Own::Sheet { saves: true } => {
            "It asks where to save a file the page sent. browser_action answer_dialog with accept false cancels it, and the download with it; saving the file is for the researcher."
        }
        Own::Sheet { saves: false } => {
            "browser_action answer_dialog with accept false cancels it; answering it is for the researcher."
        }
        Own::Alert => {
            "get_browser_snapshot shows it under dialog. browser_action press Escape closes some alerts; otherwise ask the researcher to answer it."
        }
        Own::Print => {
            "browser_action answer_dialog with accept false closes it, and nothing is printed."
        }
        Own::SignIn => {
            "Signing in is for the researcher. browser_action answer_dialog with accept false goes on without, to the page the server shows then."
        }
        Own::Question | Own::Unknown => "Ask the researcher to answer it.",
    };
    Error::conflict(format!("{what}, so nothing was sent. {next}")).with_code(Code::DialogOpen)
}

/// Why `dialog` keeps `input`, or a command of the browser's menu when that is
/// `None`, from the page, or `None` when it gets through. `on_window` says
/// whether the dialog lies on the window the work is for, and is asked only
/// when that matters.
pub(crate) fn held_by<N>(
    dialog: &crate::browser_page::Dialog<N>,
    input: Option<&Input>,
    on_window: impl FnOnce() -> bool,
) -> Option<Error> {
    if dialog.kind.is_from_page() {
        return Some(dialog_open(dialog.kind));
    }
    // Escape closes a dialog, so it is always worth sending.
    if matches!(input, Some(Input::Press(_, ESCAPE))) {
        return None;
    }
    let own = dialog.own?;
    let holds = match own {
        Own::Alert => return Some(own_dialog_open(own, &dialog.title)),
        // The wheel still scrolls the page behind a sheet. Back, Forward and
        // Reload are disabled in the menu while it is open.
        Own::Sheet { .. } => !matches!(input, Some(Input::Scroll { .. })),
        // A page loaded again under its own print preview has crashed the
        // browser.
        Own::Print => true,
        // The menu can leave the page that asks.
        Own::SignIn => input.is_some(),
        Own::Question | Own::Unknown => false,
    };
    (holds && on_window()).then(|| own_dialog_open(own, &dialog.title))
}

fn lost(message: impl Into<String>) -> Error {
    Error::conflict(message).with_code(Code::TargetUnavailable)
}

#[cfg(not(target_os = "macos"))]
fn unsupported() -> Error {
    Error::conflict("Browser control is available only on macOS. Nothing was sent.")
        .with_code(Code::DependencyUnavailable)
}

/// Runs one validated input action against the capture browser `pid`. Each
/// step, the wait for another session's input included, gives up at `until`
/// with 504 `timeout`.
pub fn act(
    pid: i32,
    request: &Value,
    surface: Surface,
    until: std::time::Instant,
) -> Result<Value> {
    let input = parse_on(request, surface)?;
    #[cfg(target_os = "macos")]
    {
        match surface {
            Surface::Session => mac::act(pid, input, until),
            Surface::Browser => mac::act_watching_tabs(pid, input, until),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, input, until);
        Err(unsupported())
    }
}

/// A new snapshot of the page, or another page of the latest one.
pub fn snapshot(pid: i32, request: &crate::browser_page::PageRequest) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        mac::snapshot(pid, request)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, request);
        Err(unsupported())
    }
}

/// The dialog open in the browser, with its kind and heading, or `None`.
pub fn dialog(pid: i32) -> Result<Option<Value>> {
    #[cfg(target_os = "macos")]
    {
        mac::dialog(pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        Err(unsupported())
    }
}

/// Refuses work that a dialog of the page would hold up or that would answer
/// it: leaving the tab cancels a confirm or a prompt.
pub fn refuse_under_dialog(pid: i32) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        mac::refuse_under_dialog(pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        Ok(())
    }
}

/// Accepts or dismisses the page's open dialog with the dialog's own button,
/// after writing `text` into a prompt, giving up at `until`.
pub fn answer_dialog(
    pid: i32,
    accept: bool,
    text: Option<&str>,
    until: std::time::Instant,
) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        mac::answer_dialog(pid, accept, text, until)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, accept, text, until);
        Err(unsupported())
    }
}

/// Every tab and popup window, and what the one in front shows.
pub fn tabs(pid: i32) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        mac::tabs(pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        Err(unsupported())
    }
}

/// Brings a tab or a popup window to the front, giving up at `until`.
pub fn switch_tab(pid: i32, index: usize, until: std::time::Instant) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        mac::switch_tab(pid, index, until)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, index, until);
        Err(unsupported())
    }
}

/// Closes a tab or a popup window with its own close button, giving up at
/// `until`.
pub fn close_tab(pid: i32, index: Option<usize>, until: std::time::Instant) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        mac::close_tab(pid, index, until)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, index, until);
        Err(unsupported())
    }
}

/// Presses one history menu command, giving up at `until`.
pub fn history(
    pid: i32,
    command: crate::browser_page::History,
    until: std::time::Instant,
) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        mac::history(pid, command, until)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, command, until);
        Err(unsupported())
    }
}

/// How many pages the session recorded a request for, by any tab, and no answer
/// yet, or `None` when its record does not say.
type Awaited = Box<dyn Fn() -> Option<usize> + Send + Sync>;

/// Of this backend's one session, as all that is kept here of its browser.
static AWAITED: std::sync::RwLock<Option<Awaited>> = std::sync::RwLock::new(None);

/// Sets where the reads below learn of pages on their way, for a window that
/// does not say it itself.
pub fn await_pages(awaited: impl Fn() -> Option<usize> + Send + Sync + 'static) {
    *AWAITED
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Box::new(awaited));
}

fn awaited_pages() -> Option<usize> {
    let awaited = AWAITED.read();
    awaited
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()?()
}

/// What the tab in front shows, or `None` when `until` came before that was
/// read.
pub fn sight(pid: i32, until: std::time::Instant) -> Result<Option<crate::browser_page::Sight>> {
    #[cfg(target_os = "macos")]
    {
        mac::sight(pid, until)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, until);
        Err(unsupported())
    }
}

/// The tabs before a URL is handed to the browser, held until its new tab is
/// there: which are not new then, and the one in front with its close button.
pub struct Opening {
    #[cfg(target_os = "macos")]
    active: mac::Handle,
    #[cfg(target_os = "macos")]
    close: Option<mac::Handle>,
    #[cfg(target_os = "macos")]
    before: Vec<mac::Handle>,
    #[cfg(target_os = "macos")]
    patience: std::time::Duration,
}

/// What came of a URL handed to the browser.
pub struct Opened {
    /// Why the tab it was to replace is still open, or why the new one was
    /// not seen.
    pub kept: Option<&'static str>,
    pub state: Option<crate::browser_page::PageState>,
    /// The new page's address, after any redirect.
    pub url: Option<String>,
    /// Which tab is in front, or null when that could not be read.
    pub place: Value,
}

/// Checks Accessibility and the tabs before a URL opens anything, giving up at
/// `until`. `patience` is for a browser that has just started: how long it may
/// take to show its first window, and how much longer to show the page.
pub fn opening(
    pid: i32,
    patience: std::time::Duration,
    until: std::time::Instant,
) -> Result<Opening> {
    #[cfg(target_os = "macos")]
    {
        mac::opening(pid, patience, until)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, patience, until);
        Err(unsupported())
    }
}

/// After the browser took the URL: waits for its tab, closes the one it
/// replaces with that tab's own close button if `close`, and looks at what
/// the new one shows. Each step gives up at `until`.
pub fn opened(pid: i32, opening: Opening, close: bool, until: std::time::Instant) -> Opened {
    #[cfg(target_os = "macos")]
    {
        mac::opened(pid, opening, close, until)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, opening, close, until);
        Opened {
            kept: Some("unsupported"),
            state: None,
            url: None,
            place: Value::Null,
        }
    }
}

/// Where the page is on screen, for a screenshot, and the refs to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenLayout {
    /// The page viewport in screen points.
    pub viewport: Rect,
    pub url: Option<String>,
    /// Ref numbers and their current frames relative to the viewport.
    pub refs: Vec<(u64, Rect)>,
    /// Text of the page beside those, which a label should not cover.
    pub texts: Vec<Rect>,
    pub snapshot_id: Option<u64>,
    /// The open dialog, which is in a window of its own and so not in the
    /// picture.
    pub dialog: Option<Value>,
}

pub fn screen_layout(pid: i32, refs: bool) -> Result<ScreenLayout> {
    #[cfg(target_os = "macos")]
    {
        mac::screen_layout(pid, refs)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, refs);
        Err(unsupported())
    }
}

#[cfg(target_os = "macos")]
mod mac;

#[cfg(test)]
mod tests;
