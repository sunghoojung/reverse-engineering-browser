//! The platform-independent half of the browser tools an agent drives its own
//! capture browser with: the page snapshot and its element refs, the tab
//! strip, the menu commands for history, and the `browser_action` requests.
//!
//! Everything here reads the browser's accessibility tree through the
//! `native_input::Node` trait, so the macOS layer only answers attributes and
//! performs the few actions this module chooses. There is no Chrome DevTools
//! Protocol and no page JavaScript.
//!
//! Browser UI is touched in exactly three ways, each on an element the
//! browser itself exposes: a tab in the tab strip is selected, a tab's own
//! close button is pressed, and the menu items with the fixed Back, Forward
//! and Reload key equivalents are pressed. Nothing types into the address
//! bar, and no free-form text reaches browser UI; navigation hands a
//! validated http(s) URL to the browser through the same relay as `open_url`.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
use crate::{
    error::{Error, Result},
    native_input::{self, Node, Rect, Surface},
    validation,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Links, controls and frames kept for one snapshot. Paging serves them from
/// memory, so a later page of the same snapshot sees exactly the same nodes
/// and refs.
pub const SNAPSHOT_NODES: usize = 2000;
/// Headings, text and images, the nodes page_text gates, kept apart from
/// `SNAPSHOT_NODES`, so a page of text never takes refs from the controls
/// after it, whether or not the text is returned.
pub const TEXT_NODES: usize = 2000;
/// Accessibility nodes visited before a snapshot stops with a marker.
const WALK_NODES: usize = 10_000;
const WALK_DEPTH: usize = 96;
pub const PAGE_DEFAULT: usize = 200;
pub const PAGE_MAX: usize = 1000;
/// One text node, heading or field value is cut here, with a marker.
pub const TEXT_CHARS: usize = 400;
/// The page text one page may carry before it stops early with a next offset.
pub const PAGE_TEXT_CHARS: usize = 60_000;
/// Text gathered from a nameless heading's or link's descendants.
const DESCENDANT_NODES: usize = 40;
const TABS: usize = 200;
/// A screenshot draws at most this many refs, the visible actionable ones.
pub const DRAWN_REFS: usize = 150;

/// What a snapshot node is. Structural kinds come back at every content
/// level; text kinds only when the request may read page text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A control from `native_input`'s role list, by its short name.
    Control(&'static str),
    Link,
    Frame,
    Heading,
    Text,
    Image,
}
impl Kind {
    pub fn role(self) -> &'static str {
        match self {
            Self::Control(role) => role,
            Self::Link => "link",
            Self::Frame => "frame",
            Self::Heading => "heading",
            Self::Text => "text",
            Self::Image => "image",
        }
    }
    /// Page text beyond control and link names.
    pub fn is_text(self) -> bool {
        matches!(self, Self::Heading | Self::Text | Self::Image)
    }
    /// What a screenshot labels: things an agent clicks or types into.
    pub fn actionable(self) -> bool {
        matches!(self, Self::Control(_) | Self::Link)
    }
}

/// One node of a page snapshot. Frames are screen points.
#[derive(Clone, Debug, PartialEq)]
pub struct PageNode {
    pub kind: Kind,
    /// A control's, link's or frame's name: the same text `list_inputs`
    /// returns.
    pub name: String,
    /// Page text: a text run, a heading, an image's alternative text.
    pub text: Option<String>,
    /// A field's current value. Never read for a password field.
    pub value: Option<String>,
    /// The text or value was longer than `TEXT_CHARS` and was cut.
    pub cut: bool,
    pub masked: bool,
    pub level: Option<u32>,
    /// A link's target or a frame's document address.
    pub url: Option<String>,
    pub checked: Option<bool>,
    pub disabled: bool,
    pub focused: bool,
    pub frame: Rect,
    pub clip: Rect,
    pub frame_depth: u32,
}

impl PageNode {
    fn visible(&self) -> bool {
        let frame = self.frame;
        frame.width > 0.0
            && frame.height > 0.0
            && contains(
                &self.clip,
                frame.x + frame.width / 2.0,
                frame.y + frame.height / 2.0,
            )
    }
}

fn contains(rect: &Rect, x: f64, y: f64) -> bool {
    x >= rect.x && y >= rect.y && x < rect.x + rect.width && y < rect.y + rect.height
}

fn intersect(a: &Rect, b: &Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    Rect {
        x,
        y,
        width: ((a.x + a.width).min(b.x + b.width) - x).max(0.0),
        height: ((a.y + a.height).min(b.y + b.height) - y).max(0.0),
    }
}

/// A page's nodes in document order, nested frames included.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub viewport: Rect,
    pub url: Option<String>,
    pub nodes: Vec<PageNode>,
    /// Why the walk stopped before the end of the page, if it did.
    pub truncated: Option<&'static str>,
    /// Text kinds past `TEXT_NODES` were left out while the walk went on.
    pub text_dropped: bool,
}

/// Text from a nameless heading's or link's static text descendants.
fn descendant_text<N: Node>(node: &N) -> String {
    let mut queue = std::collections::VecDeque::from(node.children());
    let mut parts = Vec::new();
    let mut seen = 0;
    while let Some(child) = queue.pop_front() {
        seen += 1;
        if seen > DESCENDANT_NODES {
            break;
        }
        match child.role().as_deref() {
            Some("AXStaticText") => {
                if let Some(text) = child.value_text().filter(|text| !text.trim().is_empty()) {
                    parts.push(text);
                }
            }
            Some("AXWebArea") => {}
            _ => queue.extend(child.children()),
        }
    }
    parts.join(" ")
}

/// The page's headings, text, links, images, frames and controls, within
/// fixed node, depth and time budgets. The second vector holds each node's
/// accessibility element, for refs.
pub fn snapshot<N: Node>(
    page: N,
    deadline: Option<std::time::Instant>,
) -> Option<(Snapshot, Vec<N>)> {
    let viewport = page.frame()?;
    let mut snapshot = Snapshot {
        viewport,
        url: page.url().map(|url| bounded_url(&url)),
        nodes: Vec::new(),
        truncated: None,
        text_dropped: false,
    };
    let mut handles = Vec::new();
    let mut texts = 0;
    // (node, depth, frame depth, clip, root, inside a named node)
    let mut stack = vec![(page, 0usize, 0u32, viewport, true, false)];
    let mut visited = 0;
    while let Some((node, depth, frame_depth, clip, root, named)) = stack.pop() {
        visited += 1;
        if visited > WALK_NODES {
            snapshot.truncated = Some("nodes");
            break;
        }
        if native_input::expired(deadline) {
            snapshot.truncated = Some("time");
            break;
        }
        let role = node.role().unwrap_or_default();
        let subrole = node.subrole();
        let (frame_depth, clip) = if role == "AXWebArea" && !root {
            let clip = node.frame().map_or(clip, |frame| intersect(&clip, &frame));
            (frame_depth + 1, clip)
        } else {
            (frame_depth, clip)
        };
        let control = native_input::short_role(&role, subrole.as_deref());
        let kind = match role.as_str() {
            "AXWebArea" if !root => Some(Kind::Frame),
            "AXHeading" => Some(Kind::Heading),
            "AXStaticText" if !named => Some(Kind::Text),
            "AXLink" => Some(Kind::Link),
            "AXImage" => Some(Kind::Image),
            _ => control.map(Kind::Control),
        };
        let mut inside_named = named;
        if let Some(kind) = kind
            && let Some(frame) = node.frame()
            && frame.width > 0.0
            && frame.height > 0.0
        {
            let item = describe(&node, kind, frame, clip, frame_depth);
            if matches!(kind, Kind::Heading | Kind::Link | Kind::Control(_)) {
                inside_named = true;
            }
            let mut keep = match kind {
                Kind::Text | Kind::Image => item.text.as_ref().is_some_and(|t| !t.is_empty()),
                _ => true,
            };
            if keep && kind.is_text() {
                if texts == TEXT_NODES {
                    snapshot.text_dropped = true;
                    keep = false;
                } else {
                    texts += 1;
                }
            } else if keep && snapshot.nodes.len() - texts == SNAPSHOT_NODES {
                snapshot.truncated = Some("nodes");
                break;
            }
            if keep {
                snapshot.nodes.push(item);
                handles.push(node.clone_handle());
            }
        }
        if depth < WALK_DEPTH {
            let children = node.children();
            stack.extend(children.into_iter().rev().map(|child| {
                (
                    child,
                    depth + 1,
                    frame_depth,
                    clip,
                    false,
                    inside_named && role != "AXWebArea",
                )
            }));
        } else if snapshot.truncated.is_none() {
            snapshot.truncated = Some("depth");
        }
    }
    Some((snapshot, handles))
}

fn describe<N: Node>(node: &N, kind: Kind, frame: Rect, clip: Rect, frame_depth: u32) -> PageNode {
    let mut item = PageNode {
        kind,
        name: String::new(),
        text: None,
        value: None,
        cut: false,
        masked: false,
        level: None,
        url: None,
        checked: None,
        disabled: false,
        focused: false,
        frame,
        clip,
        frame_depth,
    };
    let text = |raw: String, item: &mut PageNode| {
        let (text, cut) = native_input::clean_text(&raw, TEXT_CHARS);
        item.cut |= cut;
        text
    };
    match kind {
        Kind::Frame => {
            item.name = native_input::clean_name(&node.name());
            item.url = node.url().map(|url| bounded_url(&url));
        }
        Kind::Heading => {
            let name = Some(node.name())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| descendant_text(node));
            item.text = Some(text(name, &mut item));
            item.level = node.level();
        }
        Kind::Text => {
            let raw = node
                .value_text()
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| node.name());
            item.text = Some(text(raw, &mut item));
        }
        Kind::Image => {
            item.text = Some(text(node.name(), &mut item));
        }
        Kind::Link => {
            let name = Some(node.name())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| descendant_text(node));
            item.name = native_input::clean_name(&name);
            item.url = node.url().map(|url| bounded_url(&url));
        }
        Kind::Control(role) => {
            item.name = native_input::clean_name(&node.name());
            item.disabled = node.enabled() == Some(false);
            item.focused = node.focused() == Some(true);
            match role {
                "password" => item.masked = true,
                "textfield" | "searchfield" | "textarea" | "combobox" | "popup" => {
                    if let Some(value) = node.value_text() {
                        item.value = Some(text(value, &mut item));
                    }
                }
                "slider" => {
                    item.value = node.value_number().map(|value| format!("{value}"));
                }
                "checkbox" | "switch" | "radio" | "tab" => item.checked = node.checked(),
                _ => {}
            }
        }
    }
    item
}

/// Addresses are returned at every level, as elsewhere, but bounded.
pub(crate) fn bounded_url(url: &str) -> String {
    native_input::clean_text(url, 2048).0
}

/// Gives each element of a new snapshot its ref: the ref it had in the
/// previous snapshot when it is the same accessibility element, so refs stay
/// stable while an element lives, or else the next unused number.
pub fn assign_refs<H>(
    previous: &[(H, u64)],
    current: &[H],
    next: &mut u64,
    hash: impl Fn(&H) -> u64,
    same: impl Fn(&H, &H) -> bool,
) -> Vec<u64> {
    let mut buckets: HashMap<u64, Vec<usize>> = HashMap::new();
    for (index, (handle, _)) in previous.iter().enumerate() {
        buckets.entry(hash(handle)).or_default().push(index);
    }
    let mut used = HashSet::new();
    current
        .iter()
        .map(|handle| {
            let reused = buckets.get(&hash(handle)).and_then(|candidates| {
                candidates
                    .iter()
                    .find(|index| !used.contains(*index) && same(&previous[**index].0, handle))
                    .copied()
            });
            match reused {
                Some(index) => {
                    used.insert(index);
                    previous[index].1
                }
                None => {
                    let assigned = *next;
                    *next += 1;
                    assigned
                }
            }
        })
        .collect()
}

pub fn ref_name(number: u64) -> String {
    format!("e{number}")
}

fn round(value: f64) -> f64 {
    value.round()
}

/// What one page of a snapshot shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageRequest {
    pub snapshot_id: Option<u64>,
    pub offset: usize,
    pub limit: usize,
    /// Text beyond control names: headings, text runs, image text and field
    /// values. Only a caller allowed captured content passes it.
    pub page_text: bool,
}

impl PageRequest {
    /// Validates the snapshot query before anything platform specific runs.
    pub fn parse(query: &crate::app::Query) -> Result<Self> {
        query.only(&["snapshot_id", "offset", "limit", "page_text"], &[])?;
        let snapshot_id = match query.one("snapshot_id")? {
            None => None,
            Some(_) => Some(query.number("snapshot_id", None, 64, true)?),
        };
        let offset = query.number("offset", Some("0"), 32, false)? as usize;
        if snapshot_id.is_none() && offset != 0 {
            return Err(Error::bad(
                "offset continues a snapshot; pass the snapshot_id it came from",
            ));
        }
        let default = PAGE_DEFAULT.to_string();
        let limit = query.number("limit", Some(&default), 32, true)? as usize;
        if limit > PAGE_MAX {
            return Err(Error::bad(format!(
                "limit must be between 1 and {PAGE_MAX}"
            )));
        }
        let page_text = query.flag("page_text")?;
        Ok(Self {
            snapshot_id,
            offset,
            limit,
            page_text,
        })
    }
}

/// One page of a stored snapshot. Below page text, text nodes are left out
/// and counted, and fields carry no value; refs are the same either way.
pub fn render_page(snapshot: &Snapshot, refs: &[u64], id: u64, request: &PageRequest) -> Value {
    let viewport = snapshot.viewport;
    let shown = snapshot
        .nodes
        .iter()
        .zip(refs)
        .filter(|(node, _)| request.page_text || !node.kind.is_text())
        .collect::<Vec<_>>();
    let withheld = snapshot.nodes.len() - shown.len();
    // Dropped text is a truncation only to a caller that reads text.
    let truncation = snapshot
        .truncated
        .or((request.page_text && snapshot.text_dropped).then_some("text"));
    let mut nodes = Vec::new();
    let mut characters = 0usize;
    let mut next = None;
    for (position, (node, number)) in shown.iter().enumerate().skip(request.offset) {
        if nodes.len() == request.limit {
            next = Some(position);
            break;
        }
        let mut item = json!({
            "ref": ref_name(**number),
            "role": node.kind.role(),
            "x": round(node.frame.x - viewport.x),
            "y": round(node.frame.y - viewport.y),
            "width": round(node.frame.width),
            "height": round(node.frame.height),
            "visible": node.visible(),
        });
        if !node.name.is_empty() {
            item["name"] = json!(node.name);
        }
        if node.frame_depth > 0 {
            item["frame_depth"] = json!(node.frame_depth);
        }
        if let Some(url) = &node.url {
            item["url"] = json!(url);
        }
        if let Some(level) = node.level {
            item["level"] = json!(level);
        }
        if let Some(checked) = node.checked {
            item["checked"] = json!(checked);
        }
        if node.disabled {
            item["disabled"] = json!(true);
        }
        if node.focused {
            item["focused"] = json!(true);
        }
        if node.masked {
            item["masked"] = json!(true);
        }
        if request.page_text {
            let mut used = 0;
            if let Some(text) = &node.text {
                used += text.chars().count();
                item["text"] = json!(text);
            }
            if let Some(value) = &node.value {
                used += value.chars().count();
                item["value"] = json!(value);
            }
            if node.cut {
                item["text_truncated"] = json!(true);
            }
            if !nodes.is_empty() && characters + used > PAGE_TEXT_CHARS {
                next = Some(position);
                break;
            }
            characters += used;
        }
        nodes.push(item);
    }
    json!({
        "ok": true,
        "snapshot_id": id.to_string(),
        "url": snapshot.url,
        "viewport": {"width": round(viewport.width), "height": round(viewport.height)},
        "page_text": request.page_text,
        "nodes": nodes,
        "offset": request.offset,
        "returned": nodes.len(),
        "total": shown.len(),
        "next_offset": next,
        "text_nodes_withheld": withheld,
        "truncated": truncation.is_some(),
        "truncation": truncation,
    })
}

/// One tab of the tab strip, in strip order.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub title: String,
    pub active: bool,
}

fn is_tab<N: Node>(node: &N) -> bool {
    node.role().as_deref() == Some("AXRadioButton")
        && node.subrole().as_deref() == Some("AXTabButton")
}

/// The browser window's tab strip: the tab group outside every web page with
/// the most tabs. A page's own tab lists are inside its web area, which the
/// search never enters, so they are never taken for browser tabs.
pub fn tab_strip<N: Node>(window: N, deadline: Option<std::time::Instant>) -> Vec<(Tab, N)> {
    let mut queue = std::collections::VecDeque::from([(window, 0usize)]);
    let mut visited = 0;
    let mut best: Vec<(Tab, N)> = Vec::new();
    while let Some((node, depth)) = queue.pop_front() {
        visited += 1;
        if visited > 4000 || native_input::expired(deadline) {
            break;
        }
        let role = node.role().unwrap_or_default();
        if role == "AXWebArea" {
            continue;
        }
        if role == "AXTabGroup" {
            let tabs = tabs_in(&node);
            if tabs.len() > best.len() {
                best = tabs;
            }
            continue;
        }
        if depth < 30 {
            queue.extend(node.children().into_iter().map(|child| (child, depth + 1)));
        }
    }
    best
}

/// Tabs directly in a tab group or in its groups, such as a tab group's
/// container, never inside a web area.
fn tabs_in<N: Node>(group: &N) -> Vec<(Tab, N)> {
    let mut tabs = Vec::new();
    let mut stack = group
        .children()
        .into_iter()
        .rev()
        .map(|child| (child, 0usize))
        .collect::<Vec<_>>();
    while let Some((node, depth)) = stack.pop() {
        if tabs.len() == TABS {
            break;
        }
        if is_tab(&node) {
            let active = node
                .value_number()
                .map(|value| value == 1.0)
                .or_else(|| node.checked())
                .unwrap_or(false);
            tabs.push((
                Tab {
                    title: native_input::clean_name(&node.name()),
                    active,
                },
                node,
            ));
            continue;
        }
        if depth < 3 && node.role().as_deref() != Some("AXWebArea") {
            stack.extend(
                node.children()
                    .into_iter()
                    .rev()
                    .map(|child| (child, depth + 1)),
            );
        }
    }
    tabs
}

/// Chromium names a tab's close button with its localized "Close"
/// (`IDS_ACCNAME_CLOSE`). These are that word in Chromium's most used
/// languages; a button named anything else is never taken for it.
const CLOSE_NAMES: [&str; 19] = [
    "Close",
    "Schließen",
    "Fermer",
    "Cerrar",
    "Chiudi",
    "Fechar",
    "Sluiten",
    "Stäng",
    "Luk",
    "Lukk",
    "Sulje",
    "Zamknij",
    "Zavřít",
    "Закрыть",
    "Kapat",
    "閉じる",
    "닫기",
    "关闭",
    "關閉",
];

/// Whether a button inside a tab is its close button: by the close subrole,
/// an identifier that says close, or its accessible name. A tab can hold
/// other buttons, such as the audio indicator, which this never matches.
fn is_close_button<N: Node>(node: &N) -> bool {
    if node.role().as_deref() != Some("AXButton") {
        return false;
    }
    if node.subrole().as_deref() == Some("AXCloseButton")
        || node
            .identifier()
            .is_some_and(|id| id.to_ascii_lowercase().contains("close"))
    {
        return true;
    }
    let name = node.name();
    let name = name.trim();
    CLOSE_NAMES.iter().any(|close| {
        name.eq_ignore_ascii_case(close)
            || name
                .get(..close.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(close))
                && name[close.len()..].starts_with(' ')
    })
}

/// A tab's own close button among the buttons inside the tab element, or
/// none when no button there is identified as one.
pub fn close_button<N: Node>(tab: &N) -> Option<N> {
    let mut stack = tab
        .children()
        .into_iter()
        .map(|child| (child, 0usize))
        .collect::<Vec<_>>();
    while let Some((node, depth)) = stack.pop() {
        if is_close_button(&node) {
            return Some(node);
        }
        if depth < 3 {
            stack.extend(node.children().into_iter().map(|child| (child, depth + 1)));
        }
    }
    None
}

/// The browser history commands, each one menu item identified by its fixed
/// key equivalent rather than its localized title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum History {
    Back,
    Forward,
    Reload,
}
impl History {
    pub fn name(self) -> &'static str {
        match self {
            Self::Back => "back",
            Self::Forward => "forward",
            Self::Reload => "reload",
        }
    }
    /// Chromium's menu accelerators: Command-[, Command-] and Command-R.
    /// Modifiers 0 means Command alone, so Shift-Command-R (reload bypassing
    /// the cache) never matches.
    pub fn key_equivalent(self) -> (&'static str, i64) {
        match self {
            Self::Back => ("[", 0),
            Self::Forward => ("]", 0),
            Self::Reload => ("r", 0),
        }
    }
    /// The menu Chromium puts the command in, by its English title. Titles
    /// are localized, so this only settles a tie between items that share
    /// the key equivalent.
    fn menu(self) -> &'static str {
        match self {
            Self::Back | Self::Forward => "History",
            Self::Reload => "View",
        }
    }
}

/// The one menu item with this key equivalent in the menu bar's top-level
/// menus. An item matches only when its modifier mask was read and is equal,
/// so an unreadable mask never passes for Command alone. Several matches are
/// narrowed to the command's own menu, and anything but exactly one left
/// matches nothing, so no other command is ever pressed in its place.
pub fn menu_item<N: Node>(menu_bar: N, command: History) -> Option<N> {
    const MATCHES: usize = 8;
    let (key, modifiers) = command.key_equivalent();
    let mut matches = Vec::new();
    for bar_item in menu_bar.children() {
        let title = bar_item.name();
        for menu in bar_item.children() {
            for item in menu.children() {
                if item.role().as_deref() != Some("AXMenuItem") {
                    continue;
                }
                if item.key_equivalent().is_some_and(|(character, mask)| {
                    character.eq_ignore_ascii_case(key) && mask == modifiers
                }) {
                    if matches.len() == MATCHES {
                        return None;
                    }
                    matches.push((title.clone(), item));
                }
            }
        }
    }
    if matches.len() > 1 {
        matches.retain(|(title, _)| title == command.menu());
    }
    match matches.len() {
        1 => matches.pop().map(|(_, item)| item),
        _ => None,
    }
}

pub fn tabs_document(
    tabs: &[(Tab, impl Sized)],
    page_url: Option<String>,
    loaded: Option<bool>,
) -> Value {
    let active = tabs.iter().position(|(tab, _)| tab.active);
    json!({
        "ok": true,
        "tabs": tabs.iter().enumerate().map(|(index, (tab, _))| {
            let mut item = json!({"index": index, "title": tab.title, "active": tab.active});
            if tab.active && let Some(url) = &page_url {
                item["url"] = json!(bounded_url(url));
            }
            item
        }).collect::<Vec<_>>(),
        "tab_count": tabs.len(),
        "active_index": active,
        "url": page_url.map(|url| bounded_url(&url)),
        "loaded": loaded,
    })
}

/// How a `wait` decides the page has settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    /// The active tab's page reports it finished loading, then the network
    /// is quiet.
    Load,
    /// No new network record reaches the event store for `quiet_ms`.
    NetworkIdle,
}

/// Every browser action answers within this, below reb-api's default
/// 30-second client timeout, so the agent receives the outcome (settled,
/// events_after, why a replaced tab stayed open) instead of a client timeout
/// while the work goes on without it. The work runs on blocking threads that
/// cannot be stopped from outside, so each step takes its share of this
/// deadline instead.
pub const ACTION_BUDGET: std::time::Duration = std::time::Duration::from_secs(25);
pub const WAIT_DEFAULT_MS: u64 = 10_000;
/// The longest wait, its final poll included, well inside `ACTION_BUDGET`.
pub const WAIT_MAX_MS: u64 = 20_000;
pub const QUIET_DEFAULT_MS: u64 = 500;
pub const QUIET_MAX_MS: u64 = 10_000;

/// One validated `browser_action`.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// click, type, press and scroll, which `native_input` sends.
    Input(native_input::Input),
    Navigate(url::Url),
    NewTab(url::Url),
    History(History),
    SwitchTab(usize),
    CloseTab(Option<usize>),
    Wait {
        until: Until,
        quiet_ms: u64,
        timeout_ms: u64,
    },
}

/// An HTTP or HTTPS URL without embedded credentials, as `open_url` takes.
pub fn web_url(value: &Value) -> Result<url::Url> {
    let text = validation::text(value, "URL", 4096, false, false)?;
    url::Url::parse(text)
        .ok()
        .filter(|url| {
            ["http", "https"].contains(&url.scheme())
                && url.username().is_empty()
                && url.password().is_none()
        })
        .ok_or_else(|| Error::bad("URL must be HTTP or HTTPS without embedded credentials"))
}

fn only(request: &Value, allowed: &[&str]) -> Result<()> {
    let object = request
        .as_object()
        .ok_or_else(|| Error::bad("Browser action must be an object"))?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::bad(format!(
            "{key} is not a field of this browser action"
        )));
    }
    Ok(())
}

fn tab_index(value: &Value) -> Result<usize> {
    value
        .as_u64()
        .filter(|index| *index < TABS as u64)
        .map(|index| index as usize)
        .ok_or_else(|| Error::bad(format!("index must be a tab index below {TABS}")))
}

fn milliseconds(
    request: &Value,
    key: &str,
    default: u64,
    minimum: u64,
    maximum: u64,
) -> Result<u64> {
    match request.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|value| (minimum..=maximum).contains(value))
            .ok_or_else(|| Error::bad(format!("{key} must be between {minimum} and {maximum}"))),
    }
}

/// Validates a `browser_action` before anything platform specific runs.
pub fn parse_action(request: &Value) -> Result<Action> {
    match request["action"].as_str() {
        Some("click" | "type" | "press" | "scroll") => {
            native_input::parse_on(request, Surface::Browser).map(Action::Input)
        }
        Some("navigate") => {
            only(request, &["action", "url"])?;
            web_url(&request["url"]).map(Action::Navigate)
        }
        Some("new_tab") => {
            only(request, &["action", "url"])?;
            web_url(&request["url"]).map(Action::NewTab)
        }
        Some("back") => only(request, &["action"]).map(|()| Action::History(History::Back)),
        Some("forward") => only(request, &["action"]).map(|()| Action::History(History::Forward)),
        Some("reload") => only(request, &["action"]).map(|()| Action::History(History::Reload)),
        Some("switch_tab") => {
            only(request, &["action", "index"])?;
            tab_index(&request["index"]).map(Action::SwitchTab)
        }
        Some("close_tab") => {
            only(request, &["action", "index"])?;
            match request.get("index") {
                None => Ok(Action::CloseTab(None)),
                Some(value) => tab_index(value).map(|index| Action::CloseTab(Some(index))),
            }
        }
        Some("wait") => {
            only(request, &["action", "until", "quiet_ms", "timeout_ms"])?;
            let until = match request.get("until").map(Value::as_str) {
                None | Some(Some("network_idle")) => Until::NetworkIdle,
                Some(Some("load")) => Until::Load,
                _ => return Err(Error::bad("until must be load or network_idle")),
            };
            let quiet_ms = milliseconds(request, "quiet_ms", QUIET_DEFAULT_MS, 100, QUIET_MAX_MS)?;
            let timeout_ms =
                milliseconds(request, "timeout_ms", WAIT_DEFAULT_MS, 100, WAIT_MAX_MS)?;
            Ok(Action::Wait {
                until,
                quiet_ms,
                timeout_ms,
            })
        }
        _ => Err(Error::bad("Browser action is invalid")),
    }
}

/// Network quiet: the store has had no new network record for `quiet`.
/// `last_network` is when the last one was seen, or the wait's start.
pub fn settled(
    now: std::time::Duration,
    last_network: std::time::Duration,
    quiet: std::time::Duration,
) -> bool {
    now.saturating_sub(last_network) >= quiet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct Fake {
        role: &'static str,
        subrole: Option<&'static str>,
        name: &'static str,
        value: Option<&'static str>,
        number: Option<f64>,
        url: Option<&'static str>,
        frame: Option<Rect>,
        level: Option<u32>,
        checked: Option<bool>,
        key: Option<(&'static str, i64)>,
        identifier: Option<&'static str>,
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
        fn value_text(&self) -> Option<String> {
            self.value.map(str::to_owned)
        }
        fn value_number(&self) -> Option<f64> {
            self.number
        }
        fn level(&self) -> Option<u32> {
            self.level
        }
        fn key_equivalent(&self) -> Option<(String, i64)> {
            self.key.map(|(key, mask)| (key.to_owned(), mask))
        }
        fn identifier(&self) -> Option<String> {
            self.identifier.map(str::to_owned)
        }
        fn clone_handle(&self) -> Self {
            self.clone()
        }
    }
    fn node(role: &'static str, name: &'static str, frame: (f64, f64, f64, f64)) -> Fake {
        Fake {
            role,
            name,
            frame: Some(Rect {
                x: frame.0,
                y: frame.1,
                width: frame.2,
                height: frame.3,
            }),
            ..Fake::default()
        }
    }
    fn text(value: &'static str, frame: (f64, f64, f64, f64)) -> Fake {
        Fake {
            value: Some(value),
            ..node("AXStaticText", "", frame)
        }
    }
    fn page() -> Fake {
        let mut heading = node("AXHeading", "", (110.0, 110.0, 300.0, 30.0));
        heading.level = Some(1);
        heading.children = vec![text("Sign in", (110.0, 110.0, 100.0, 30.0))];
        let mut link = node("AXLink", "Forgot password?", (110.0, 300.0, 120.0, 20.0));
        link.url = Some("https://demo.example/reset");
        link.children = vec![text("Forgot password?", (110.0, 300.0, 120.0, 20.0))];
        let mut email = node("AXTextField", "Email", (110.0, 160.0, 200.0, 20.0));
        email.value = Some("person@example.test");
        let mut password = node("AXTextField", "Password", (110.0, 190.0, 200.0, 20.0));
        password.subrole = Some("AXSecureTextField");
        password.value = Some("hunter2");
        let mut remember = node("AXCheckBox", "Remember me", (110.0, 220.0, 16.0, 16.0));
        remember.checked = Some(true);
        let mut frame = node("AXWebArea", "Widget", (100.0, 600.0, 300.0, 50.0));
        frame.url = Some("https://widget.example/frame");
        frame.children = vec![node("AXButton", "Inside frame", (110.0, 610.0, 80.0, 20.0))];
        let mut page = node("AXWebArea", "Demo", (100.0, 100.0, 800.0, 600.0));
        page.url = Some("https://demo.example/login");
        let mut group = node("AXGroup", "", (100.0, 100.0, 800.0, 600.0));
        group.children = vec![
            heading,
            text(
                "Use your work account. ".repeat(40).leak(),
                (110.0, 140.0, 600.0, 18.0),
            ),
            email,
            password,
            remember,
            node("AXButton", "Continue", (110.0, 250.0, 80.0, 24.0)),
            link,
            node("AXImage", "Company logo", (700.0, 110.0, 64.0, 64.0)),
            node("AXImage", "", (700.0, 200.0, 64.0, 64.0)),
            frame,
            text("Far below", (110.0, 2000.0, 80.0, 18.0)),
        ];
        page.children = vec![group];
        page
    }

    #[test]
    fn snapshots_read_text_fields_and_frames_without_password_values() {
        let (snapshot, handles) = snapshot(page(), None).unwrap();
        assert_eq!(handles.len(), snapshot.nodes.len());
        // The page's own address is bounded like every link's.
        let long = Box::leak(format!("https://demo.example/{}", "a".repeat(9000)).into_boxed_str());
        let (bounded, _) = super::snapshot(
            Fake {
                url: Some(long),
                ..page()
            },
            None,
        )
        .unwrap();
        let url = bounded.url.unwrap();
        assert!(url.chars().count() <= 2048 && url.starts_with("https://demo.example/"));
        let roles = snapshot
            .nodes
            .iter()
            .map(|node| node.kind.role())
            .collect::<Vec<_>>();
        assert_eq!(
            roles,
            [
                "heading",
                "text",
                "textfield",
                "password",
                "checkbox",
                "button",
                "link",
                "image",
                "frame",
                "button",
                "text"
            ]
        );
        let heading = &snapshot.nodes[0];
        assert_eq!(heading.text.as_deref(), Some("Sign in"));
        assert_eq!(heading.level, Some(1));
        // Text inside a named heading or link is not repeated.
        assert!(
            !snapshot
                .nodes
                .iter()
                .any(|node| node.text.as_deref() == Some("Forgot password?"))
        );
        let long = &snapshot.nodes[1];
        assert!(long.cut);
        // Cut at the bound; a cut that lands on a space drops the space.
        let kept = long.text.as_ref().unwrap().chars().count();
        assert!((TEXT_CHARS - 1..=TEXT_CHARS).contains(&kept), "{kept}");
        assert_eq!(
            snapshot.nodes[2].value.as_deref(),
            Some("person@example.test")
        );
        assert!(snapshot.nodes[3].masked);
        assert_eq!(snapshot.nodes[3].value, None);
        assert_eq!(snapshot.nodes[4].checked, Some(true));
        assert_eq!(
            snapshot.nodes[6].url.as_deref(),
            Some("https://demo.example/reset")
        );
        assert_eq!(snapshot.nodes[9].frame_depth, 1);
        assert_eq!(snapshot.url.as_deref(), Some("https://demo.example/login"));
        assert_eq!(snapshot.truncated, None);
        let text = format!("{snapshot:?}");
        assert!(!text.contains("hunter2"));
    }

    #[test]
    fn pages_withhold_page_text_unless_asked_and_keep_refs() {
        let (snapshot, _) = snapshot(page(), None).unwrap();
        let refs = (1..=snapshot.nodes.len() as u64).collect::<Vec<_>>();
        let structural = PageRequest {
            snapshot_id: None,
            offset: 0,
            limit: 100,
            page_text: false,
        };
        let document = render_page(&snapshot, &refs, 7, &structural);
        let text = document.to_string();
        assert!(!text.contains("person@example.test"), "{text}");
        assert!(!text.contains("Sign in"), "{text}");
        assert!(!text.contains("Company logo"), "{text}");
        assert!(text.contains("Remember me"));
        assert_eq!(document["text_nodes_withheld"], 4);
        assert_eq!(document["total"], 7);
        assert_eq!(document["snapshot_id"], "7");
        let email = &document["nodes"][0];
        assert_eq!(email["ref"], "e3");
        assert_eq!(email["role"], "textfield");
        assert_eq!(email["x"], 10.0);
        assert_eq!(email["y"], 60.0);
        assert!(email.get("value").is_none());
        let full = render_page(
            &snapshot,
            &refs,
            7,
            &PageRequest {
                page_text: true,
                ..structural
            },
        );
        assert_eq!(full["nodes"][0]["text"], "Sign in");
        assert_eq!(full["nodes"][2]["value"], "person@example.test");
        assert_eq!(full["nodes"][2]["ref"], "e3");
        assert_eq!(full["nodes"][3]["masked"], true);
        assert!(full["nodes"][3].get("value").is_none());
        assert_eq!(full["nodes"][1]["text_truncated"], true);
        // Below the viewport.
        assert_eq!(full["nodes"][10]["visible"], false);
        assert!(!full.to_string().contains("hunter2"));
    }

    #[test]
    fn text_has_its_own_budget_so_late_controls_keep_their_refs() {
        let mut page = node("AXWebArea", "Long", (0.0, 0.0, 800.0, 600.0));
        page.children = (0..TEXT_NODES + 50)
            .map(|_| text("Paragraph", (0.0, 0.0, 100.0, 10.0)))
            .collect();
        page.children
            .push(node("AXButton", "Submit", (0.0, 500.0, 80.0, 20.0)));
        let (snapshot, handles) = super::snapshot(page, None).unwrap();
        assert_eq!(handles.len(), TEXT_NODES + 1);
        assert_eq!(snapshot.truncated, None);
        assert!(snapshot.text_dropped);
        let submit = snapshot.nodes.last().unwrap();
        assert_eq!(
            (submit.kind.role(), submit.name.as_str()),
            ("button", "Submit")
        );
        let refs = (1..=handles.len() as u64).collect::<Vec<_>>();
        let request = |page_text| PageRequest {
            snapshot_id: None,
            offset: 0,
            limit: PAGE_MAX,
            page_text,
        };
        // Without page text the dropped text was never going to be shown.
        let hidden = render_page(&snapshot, &refs, 1, &request(false));
        assert_eq!(hidden["truncated"], false);
        assert_eq!(hidden["nodes"][0]["name"], "Submit");
        let shown = render_page(&snapshot, &refs, 1, &request(true));
        assert_eq!(shown["truncated"], true);
        assert_eq!(shown["truncation"], "text");
    }

    #[test]
    fn pages_continue_by_offset_and_stop_at_the_character_budget() {
        let mut nodes = Vec::new();
        for index in 0..300 {
            nodes.push(PageNode {
                kind: Kind::Text,
                name: String::new(),
                text: Some("x".repeat(TEXT_CHARS)),
                value: None,
                cut: false,
                masked: false,
                level: None,
                url: None,
                checked: None,
                disabled: false,
                focused: false,
                frame: Rect {
                    x: 0.0,
                    y: index as f64,
                    width: 10.0,
                    height: 1.0,
                },
                clip: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 100.0,
                },
                frame_depth: 0,
            });
        }
        let snapshot = Snapshot {
            viewport: Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 100.0,
            },
            url: None,
            nodes,
            truncated: Some("nodes"),
            text_dropped: false,
        };
        let refs = (1..=300).collect::<Vec<_>>();
        let request = PageRequest {
            snapshot_id: Some(1),
            offset: 0,
            limit: 1000,
            page_text: true,
        };
        let first = render_page(&snapshot, &refs, 1, &request);
        assert_eq!(first["returned"], PAGE_TEXT_CHARS / TEXT_CHARS);
        assert_eq!(first["next_offset"], PAGE_TEXT_CHARS / TEXT_CHARS);
        assert_eq!(first["truncated"], true);
        assert_eq!(first["truncation"], "nodes");
        let second = render_page(
            &snapshot,
            &refs,
            1,
            &PageRequest {
                offset: 290,
                ..request
            },
        );
        assert_eq!(second["returned"], 10);
        assert_eq!(second["next_offset"], Value::Null);
        assert_eq!(second["nodes"][0]["ref"], "e291");
    }

    #[test]
    fn refs_stay_with_the_same_element_across_snapshots() {
        let mut next = 1;
        let first = assign_refs(&[], &[10, 20, 30], &mut next, |h| *h / 10, |a, b| a == b);
        assert_eq!(first, [1, 2, 3]);
        let previous = [(10, 1), (20, 2), (30, 3)];
        // 20 is gone, 40 is new, 30 moved first; the same hash twice gets
        // one reused ref and one new one.
        let second = assign_refs(
            &previous,
            &[30, 10, 40, 10],
            &mut next,
            |h| *h / 10,
            |a, b| a == b,
        );
        assert_eq!(second, [3, 1, 4, 5]);
        assert_eq!(next, 6);
        assert_eq!(ref_name(12), "e12");
        assert_eq!(native_input::parse_ref(&json!("e12")).unwrap(), 12);
        for bad in [
            json!("12"),
            json!("e0"),
            json!("e012"),
            json!("e"),
            json!(12),
            json!("e1234567890"),
        ] {
            assert!(native_input::parse_ref(&bad).is_err(), "{bad}");
        }
    }

    fn window() -> Fake {
        let tab = |name: &'static str, selected: bool| Fake {
            subrole: Some("AXTabButton"),
            number: Some(if selected { 1.0 } else { 0.0 }),
            children: vec![node("AXButton", "Close", (0.0, 0.0, 10.0, 10.0))],
            ..node("AXRadioButton", name, (0.0, 0.0, 200.0, 30.0))
        };
        let mut strip = node("AXTabGroup", "", (0.0, 0.0, 800.0, 30.0));
        let mut group = node("AXGroup", "Research", (0.0, 0.0, 400.0, 30.0));
        group.children = vec![tab("Second", true)];
        strip.children = vec![
            tab("First", false),
            group,
            tab("Third", false),
            node("AXButton", "New Tab", (0.0, 0.0, 30.0, 30.0)),
        ];
        // A page's own tab list is never the browser's.
        let mut page_tabs = node("AXTabGroup", "", (0.0, 100.0, 800.0, 30.0));
        page_tabs.children = (0..5).map(|_| tab("Page tab", false)).collect();
        let mut page = node("AXWebArea", "Demo", (0.0, 100.0, 800.0, 600.0));
        page.url = Some("https://demo.example/");
        page.children = vec![page_tabs];
        let mut root = node("AXWindow", "Demo", (0.0, 0.0, 800.0, 700.0));
        root.children = vec![strip, page];
        root
    }

    #[test]
    fn the_tab_strip_is_the_browsers_never_the_pages() {
        let tabs = tab_strip(window(), None);
        let titles = tabs
            .iter()
            .map(|(tab, _)| tab.title.as_str())
            .collect::<Vec<_>>();
        assert_eq!(titles, ["First", "Second", "Third"]);
        assert_eq!(tabs.iter().position(|(tab, _)| tab.active), Some(1));
        assert_eq!(close_button(&tabs[0].1).unwrap().name, "Close");
        // The audio indicator is a button in the tab too, and is never
        // pressed for the close button, wherever it sits.
        let button = |name: &'static str| node("AXButton", name, (0.0, 0.0, 10.0, 10.0));
        let tab_with = |children: Vec<Fake>| Fake {
            subrole: Some("AXTabButton"),
            children,
            ..node("AXRadioButton", "Playing", (0.0, 0.0, 200.0, 30.0))
        };
        assert!(close_button(&tab_with(vec![button("Mute tab")])).is_none());
        assert!(close_button(&tab_with(vec![button("Closed captions")])).is_none());
        for (children, name) in [
            (vec![button("Schließen"), button("Mute tab")], "Schließen"),
            (vec![button("Close tab"), button("Mute tab")], "Close tab"),
            (
                vec![
                    Fake {
                        subrole: Some("AXCloseButton"),
                        ..button("x")
                    },
                    button("Mute tab"),
                ],
                "x",
            ),
            (
                vec![
                    Fake {
                        identifier: Some("TabCloseButton"),
                        ..button("")
                    },
                    button("Mute tab"),
                ],
                "",
            ),
        ] {
            assert_eq!(close_button(&tab_with(children)).unwrap().name, name);
        }
        let document = tabs_document(&tabs, Some("https://demo.example/".into()), Some(true));
        assert_eq!(document["active_index"], 1);
        assert_eq!(document["tabs"][1]["url"], "https://demo.example/");
        assert!(document["tabs"][0].get("url").is_none());
        assert_eq!(document["tab_count"], 3);
    }

    #[test]
    fn history_commands_match_key_equivalents_not_titles() {
        let item = |title: &'static str, key: &'static str, mask: i64| Fake {
            key: Some((key, mask)),
            ..node("AXMenuItem", title, (0.0, 0.0, 1.0, 1.0))
        };
        let mut view = node("AXMenu", "", (0.0, 0.0, 1.0, 1.0));
        view.children = vec![item("Force Reload", "R", 1), item("Recharger", "R", 0)];
        let mut history = node("AXMenu", "", (0.0, 0.0, 1.0, 1.0));
        history.children = vec![item("Zurück", "[", 0), item("Vor", "]", 0)];
        let mut bar = node("AXMenuBar", "", (0.0, 0.0, 1.0, 1.0));
        bar.children = [view, history]
            .into_iter()
            .map(|menu| Fake {
                children: vec![menu],
                ..node("AXMenuBarItem", "", (0.0, 0.0, 1.0, 1.0))
            })
            .collect();
        assert_eq!(
            menu_item(bar.clone(), History::Reload).unwrap().name,
            "Recharger"
        );
        assert_eq!(
            menu_item(bar.clone(), History::Back).unwrap().name,
            "Zurück"
        );
        assert_eq!(
            menu_item(bar.clone(), History::Forward).unwrap().name,
            "Vor"
        );
        // An item whose mask could not be read is no match, not Command alone.
        let mut unread = item("Force Reload", "R", 0);
        unread.key = None;
        let mut view = node("AXMenu", "", (0.0, 0.0, 1.0, 1.0));
        view.children = vec![unread];
        let only_unread = Fake {
            children: vec![Fake {
                children: vec![view],
                ..node("AXMenuBarItem", "View", (0.0, 0.0, 1.0, 1.0))
            }],
            ..node("AXMenuBar", "", (0.0, 0.0, 1.0, 1.0))
        };
        assert!(menu_item(only_unread, History::Reload).is_none());
        // Two items share Command-R: the one in the View menu is pressed, and
        // with neither there, nothing is.
        let bar_with = |titles: [&'static str; 2]| Fake {
            children: titles
                .into_iter()
                .zip(["first", "second"])
                .map(|(title, name)| {
                    let mut menu = node("AXMenu", "", (0.0, 0.0, 1.0, 1.0));
                    menu.children = vec![item(name, "R", 0)];
                    Fake {
                        children: vec![menu],
                        ..node("AXMenuBarItem", title, (0.0, 0.0, 1.0, 1.0))
                    }
                })
                .collect(),
            ..node("AXMenuBar", "", (0.0, 0.0, 1.0, 1.0))
        };
        assert_eq!(
            menu_item(bar_with(["Develop", "View"]), History::Reload)
                .unwrap()
                .name,
            "second"
        );
        assert!(menu_item(bar_with(["Ansicht", "Entwickler"]), History::Reload).is_none());
    }

    #[test]
    fn browser_actions_are_validated_before_any_platform_call() {
        assert!(matches!(
            parse_action(&json!({"action":"click","ref":"e4"})).unwrap(),
            Action::Input(native_input::Input::Click {
                target: native_input::Target::Ref(4),
                count: 1
            })
        ));
        assert_eq!(
            parse_action(
                &json!({"action":"type","text":"hello","ref":"e2","clear":true,"submit":true})
            )
            .unwrap(),
            Action::Input(native_input::Input::Type {
                text: "hello".into(),
                target: Some(2),
                clear: true,
                submit: true
            })
        );
        assert_eq!(
            parse_action(&json!({"action":"scroll","ref":"e9"})).unwrap(),
            Action::Input(native_input::Input::Scroll {
                dx: 0,
                dy: 0,
                target: Some(9)
            })
        );
        assert_eq!(
            parse_action(&json!({"action":"navigate","url":"https://example.test/a"})).unwrap(),
            Action::Navigate(url::Url::parse("https://example.test/a").unwrap())
        );
        assert_eq!(
            parse_action(&json!({"action":"back"})).unwrap(),
            Action::History(History::Back)
        );
        assert_eq!(
            parse_action(&json!({"action":"close_tab"})).unwrap(),
            Action::CloseTab(None)
        );
        assert_eq!(
            parse_action(&json!({"action":"wait"})).unwrap(),
            Action::Wait {
                until: Until::NetworkIdle,
                quiet_ms: QUIET_DEFAULT_MS,
                timeout_ms: WAIT_DEFAULT_MS
            }
        );
        // The longest wait, its last poll included, leaves the action inside
        // its budget, and the budget inside reb-api's default client timeout.
        assert_eq!(
            parse_action(&json!({"action":"wait","timeout_ms":WAIT_MAX_MS})).unwrap(),
            Action::Wait {
                until: Until::NetworkIdle,
                quiet_ms: QUIET_DEFAULT_MS,
                timeout_ms: WAIT_MAX_MS
            }
        );
        const { assert!(WAIT_MAX_MS + 2_000 < ACTION_BUDGET.as_millis() as u64) };
        const { assert!(ACTION_BUDGET.as_secs() + 3 < 30) };
        for bad in [
            json!({"action":"list_inputs"}),
            json!({"action":"wait","timeout_ms":WAIT_MAX_MS + 1}),
            json!({"action":"click","ref":"e1","x":1,"y":1}),
            json!({"action":"click","ref":"button"}),
            json!({"action":"type","text":"a","clear":"yes"}),
            json!({"action":"scroll","ref":"e1","dy":5}),
            json!({"action":"navigate","url":"javascript:alert(1)"}),
            json!({"action":"navigate","url":"chrome://settings"}),
            json!({"action":"navigate","url":"https://user:pw@example.test/"}),
            json!({"action":"navigate","url":"https://example.test/","text":"x"}),
            json!({"action":"back","url":"https://example.test/"}),
            json!({"action":"switch_tab"}),
            json!({"action":"switch_tab","index":-1}),
            json!({"action":"wait","until":"idle"}),
            json!({"action":"wait","timeout_ms":60000}),
            json!({"action":"wait","quiet_ms":10}),
            json!({"action":"open_url","url":"https://example.test/"}),
            json!({"action":"end","confirm":true}),
        ] {
            assert_eq!(parse_action(&bad).unwrap_err().status, 400, "{bad}");
        }
    }

    #[test]
    fn network_quiet_needs_the_whole_quiet_period() {
        use std::time::Duration;
        let ms = Duration::from_millis;
        assert!(!settled(ms(400), ms(0), ms(500)));
        assert!(settled(ms(500), ms(0), ms(500)));
        assert!(!settled(ms(900), ms(600), ms(500)));
    }
}
