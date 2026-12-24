//! The page snapshot: a bounded walk of the active page's accessibility
//! tree into nodes with refs that stay with their element, and its pages.
use super::*;
use crate::native_input::{FieldKind, State, Within};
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
const URL_CHARS: usize = 2048;
/// Text gathered from a nameless heading's or link's descendants.
const DESCENDANT_NODES: usize = 40;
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
    /// Things an agent clicks or types into.
    pub fn actionable(self) -> bool {
        matches!(self, Self::Control(_) | Self::Link)
    }
}

/// What is known of a control the page gives no name, such as a button that is
/// only an icon.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hint {
    /// The element's `id` in the page.
    pub id: Option<String>,
    /// Its classes, which often name the icon.
    pub classes: Option<String>,
    /// The first picture inside it, by its alternative text or file. An
    /// image's description is page text, so it is returned only with that.
    pub image: Option<String>,
}

impl Hint {
    fn read<N: Node>(node: &N) -> Option<Self> {
        let clean =
            |text: String| Some(native_input::clean_name(&text)).filter(|text| !text.is_empty());
        let mut queue = std::collections::VecDeque::from(node.children());
        let mut image = None;
        for _ in 0..DESCENDANT_NODES {
            let Some(child) = queue.pop_front() else {
                break;
            };
            if child.role().as_deref() == Some("AXImage") {
                image = clean(child.name());
                break;
            }
            queue.extend(child.children());
        }
        let hint = Self {
            id: node.dom_id().and_then(clean),
            classes: clean(node.classes().join(" ")),
            image,
        };
        (hint != Self::default()).then_some(hint)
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
    /// A digest of each name, text and address that was cut, in full, and one
    /// of a value that was: two that begin alike can end differently.
    pub whole: Option<u64>,
    pub whole_value: Option<u64>,
    pub masked: bool,
    pub level: Option<u32>,
    /// A link's target or a frame's document address.
    pub url: Option<String>,
    /// What the page's markup says of a control without a name.
    pub hint: Option<Hint>,
    pub state: State,
    pub focused: bool,
    pub frame: Rect,
    pub clip: Rect,
    pub frame_depth: u32,
}

impl PageNode {
    /// What a screenshot labels: the things an agent acts on. macOS draws
    /// the options of a select in a menu of its own, so where the page says
    /// they are holds something else.
    pub fn drawn(&self) -> bool {
        self.kind.actionable()
            && !(self.kind == Kind::Control("menuitem") && self.state.selected.is_some())
    }
    /// Where a checkbox's or a radio button's words are, when `frame` is
    /// where it is now: the browser gives them as its name only, and pages
    /// put them to its right. A guess, so only for keeping labels off them.
    pub fn words(&self, frame: &Rect) -> Option<Rect> {
        let beside = matches!(self.kind, Kind::Control("checkbox" | "radio" | "switch"));
        (beside && !self.name.is_empty()).then(|| Rect {
            x: frame.x + frame.width,
            y: frame.y - 2.0,
            width: self.name.chars().count().min(40) as f64 * 7.0,
            height: frame.height + 4.0,
        })
    }
    pub fn visible(&self) -> bool {
        self.clip.shows(&self.frame)
    }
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
    /// What its tab showed right after the page was read.
    pub state: PageState,
    pub nodes: Vec<PageNode>,
    /// Why the walk stopped before the end of the page, if it did.
    pub truncated: Option<&'static str>,
    /// Text kinds past `TEXT_NODES` were left out while the walk went on.
    pub text_dropped: bool,
}

impl Snapshot {
    /// Whether anything of the page was left out, so that two snapshots of the
    /// same page can differ.
    pub fn is_cut(&self) -> bool {
        self.truncated.is_some() || self.text_dropped
    }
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
        state: PageState::Unknown,
        nodes: Vec::new(),
        truncated: None,
        text_dropped: false,
    };
    let mut handles = Vec::new();
    let mut texts = 0;
    // (node, depth, frame depth, clip, root, inside a named node, inside a
    // list or select)
    let mut stack = vec![(page, 0usize, 0u32, viewport, true, false, Within::Page)];
    let mut visited = 0;
    while let Some((node, depth, frame_depth, clip, root, named, within)) = stack.pop() {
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
        let inside = within.child(&node, &role, subrole.as_deref());
        // The words inside a control are its name, and the page is no frame.
        let kind = kind_of(&role, subrole.as_deref(), within).filter(|kind| match kind {
            Kind::Text => !named,
            Kind::Frame => !root,
            _ => true,
        });
        let mut inside_named = named;
        if let Some(kind) = kind
            && let Some(frame) = node.frame()
            // What is scrolled out of view may keep no height or no width.
            && (frame.width > 0.0 || frame.height > 0.0)
        {
            let item = describe(&node, kind, frame, clip, frame_depth, within);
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
                    inside,
                )
            }));
        } else if snapshot.truncated.is_none() {
            snapshot.truncated = Some("depth");
        }
    }
    Some((snapshot, handles))
}

/// What a node with this role is in a snapshot, or `None` for one that is left
/// out of it.
fn kind_of(role: &str, subrole: Option<&str>, within: Within) -> Option<Kind> {
    let control = within.control(role, subrole).map(Kind::Control);
    match role {
        _ if control == Some(Kind::Control(native_input::OPTION)) => control,
        "AXWebArea" => Some(Kind::Frame),
        "AXHeading" => Some(Kind::Heading),
        "AXStaticText" => Some(Kind::Text),
        "AXLink" => Some(Kind::Link),
        "AXImage" => Some(Kind::Image),
        _ => control,
    }
}

fn describe<N: Node>(
    node: &N,
    kind: Kind,
    frame: Rect,
    clip: Rect,
    frame_depth: u32,
    within: Within,
) -> PageNode {
    let mut item = PageNode {
        frame,
        clip,
        frame_depth,
        ..read(node, kind)
    };
    match kind {
        Kind::Link => item.state = State::read(node, "link", within),
        Kind::Control(role) => {
            item.state = State::read(node, role, within);
            item.focused = node.focused() == Some(true);
            read_value(node, role, &mut item);
        }
        _ => {}
    }
    item
}

/// Notes the digest of something that was cut.
fn note_whole(whole: &mut Option<u64>, text: &str) {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    (*whole, text).hash(&mut hasher);
    *whole = Some(hasher.finish());
}

/// What a node says of itself: its name or text, its address and, without a
/// name, what the markup says of it. Its value, state and place are not in it.
fn read<N: Node>(node: &N, kind: Kind) -> PageNode {
    const NOWHERE: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };
    let mut item = PageNode {
        kind,
        name: String::new(),
        text: None,
        value: None,
        cut: false,
        whole: None,
        whole_value: None,
        masked: false,
        level: None,
        url: None,
        hint: None,
        state: State::default(),
        focused: false,
        frame: NOWHERE,
        clip: NOWHERE,
        frame_depth: 0,
    };
    let mut whole = None;
    let mut clean = |raw: &str, limit: usize| {
        let (text, cut) = native_input::clean_text(raw, limit);
        if cut {
            note_whole(&mut whole, raw);
        }
        (text, cut)
    };
    let or_inside = || {
        Some(node.name())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| descendant_text(node))
    };
    let name = match kind {
        Kind::Frame => Some(node.name()),
        Kind::Link => Some(or_inside()),
        Kind::Control(role) => Some(native_input::whole_name(node, role)),
        _ => None,
    };
    if let Some(name) = name {
        item.name = clean(&name, native_input::NAME_CHARS).0;
    }
    let text = match kind {
        Kind::Heading => {
            item.level = node.level();
            Some(or_inside())
        }
        Kind::Text => node
            .value_text()
            .filter(|text| !text.trim().is_empty())
            .or_else(|| Some(node.name())),
        Kind::Image => Some(node.name()),
        _ => None,
    };
    if let Some(text) = text {
        let (text, cut) = clean(&text, TEXT_CHARS);
        (item.text, item.cut) = (Some(text), cut);
    }
    if matches!(kind, Kind::Frame | Kind::Link) {
        item.url = node.url().map(|url| {
            let url = without_userinfo(&url);
            clean(&url, URL_CHARS).0
        });
    }
    item.whole = whole;
    if kind.actionable() && item.name.is_empty() {
        item.hint = Hint::read(node);
    }
    item
}

/// Adds a field's value, which is never read for a password.
fn read_value<N: Node>(node: &N, role: &str, item: &mut PageNode) {
    let value = match role {
        "password" => {
            item.masked = true;
            None
        }
        "textfield" | "searchfield" | "textarea" | "combobox" | "popup" => node.value_text(),
        "slider" => node.value_number().map(|value| format!("{value}")),
        "color" => node.value_text().map(|value| native_input::hex(&value)),
        "datefield" | "timefield" => native_input::moment(node),
        role if FieldKind::of(role).is_some() => node
            .value_text()
            .or_else(|| node.value_number().map(|value| format!("{value}"))),
        _ => None,
    };
    item.value = value.map(|value| {
        let (text, cut) = native_input::clean_text(&value, TEXT_CHARS);
        if cut {
            item.cut = true;
            note_whole(&mut item.whole_value, &value);
        }
        text
    });
}

/// How an element that a snapshot read reads now.
pub enum Now {
    /// It has left the page.
    Gone,
    /// As it did.
    Same,
    /// As something else, or as nothing a snapshot has.
    Other(Option<Box<PageNode>>),
}

/// Compares what `node` reads now with what it read in a snapshot: what it is,
/// its name or text and its address, and its value when `was` has one. A page
/// can keep an element and make another control of it. `within` says what it
/// sits in, and is asked only when that decides what it is.
pub fn reads_now<N: Node>(node: &N, was: &PageNode, within: impl FnOnce() -> Within) -> Now {
    let Some(role) = node.role() else {
        return Now::Gone;
    };
    let within = match was.kind {
        Kind::Control(native_input::OPTION | "menuitem") => within(),
        _ => Within::Page,
    };
    let subrole = node.subrole();
    let kind = kind_of(&role, subrole.as_deref(), within);
    // What is an option of a closed select is no control of its own.
    let Some(kind) = kind.or((within == Within::ClosedSelect).then_some(was.kind)) else {
        return Now::Other(None);
    };
    let mut now = read(node, kind);
    if was.value.is_some()
        && let Kind::Control(role) = kind
    {
        read_value(node, role, &mut now);
    }
    let same = was.kind == now.kind
        && (&was.name, &was.text, &was.url) == (&now.name, &now.text, &now.url)
        && was.whole == now.whole
        && (&was.value, was.whole_value) == (&now.value, now.whole_value)
        && keeps_hint(was.hint.as_ref(), now.hint.as_ref(), node);
    // It can have left while it was read.
    match (same, node.role()) {
        (_, None) => Now::Gone,
        (true, _) => Now::Same,
        (false, _) => Now::Other(Some(Box::new(now))),
    }
}

/// Whether a control without a name has the markup it had. A page adds classes
/// to what the pointer or the focus is on, so only those it had count.
fn keeps_hint<N: Node>(was: Option<&Hint>, now: Option<&Hint>, node: &N) -> bool {
    let Some(was) = was else {
        return now.is_none_or(|now| now.id.is_none() && now.image.is_none());
    };
    let had = was.classes.as_deref().unwrap_or_default();
    let mut words = had.split(' ').collect::<Vec<_>>();
    // The last one can have been cut.
    if had.chars().count() >= native_input::NAME_CHARS {
        words.pop();
    }
    let classes = node.classes();
    let has = |word: &str| word.is_empty() || classes.iter().any(|class| class == word);
    let known = |hint: Option<&Hint>| hint.map(|hint| (hint.id.clone(), hint.image.clone()));
    words.into_iter().all(has)
        && known(now).unwrap_or_default() == (was.id.clone(), was.image.clone())
}

/// Addresses are returned at every level, as elsewhere, but bounded and
/// without embedded credentials: navigate and new_tab refuse a URL with
/// `user:pass@`, and a link, frame or tab address carrying one would
/// otherwise reach the model even in the passive setup.
pub(crate) fn bounded_url(url: &str) -> String {
    native_input::clean_text(&without_userinfo(url), URL_CHARS).0
}

/// The address with any `user:pass@` before its host removed and nothing
/// else changed, so an address without credentials comes back as it was.
/// The authority ends at the first `/`, `\`, `?` or `#`, as URL parsers end
/// it, so text after the host is never taken for credentials. A nested
/// address such as `view-source:https://` or `blob:https://` is a chain of
/// schemes and is stripped the same way.
fn without_userinfo(url: &str) -> std::borrow::Cow<'_, str> {
    let Some(scheme_end) = url.find("://") else {
        return url.into();
    };
    let valid_scheme = |scheme: &str| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    };
    if !url[..scheme_end].split(':').all(valid_scheme) {
        return url.into();
    }
    let host_start = scheme_end + 3;
    let rest = &url[host_start..];
    let authority = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    match rest[..authority].rfind('@') {
        Some(at) => format!("{}{}", &url[..host_start], &rest[at + 1..]).into(),
        None => url.into(),
    }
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

/// What shows in `after` and did not in `before`, both as nodes with their
/// refs. A control the page only made anew looks as before and is not new.
pub fn appeared(before: &[(u64, PageNode)], after: &[(u64, PageNode)]) -> Vec<(u64, PageNode)> {
    let known = before
        .iter()
        .map(|(number, _)| *number)
        .collect::<HashSet<_>>();
    let looks = |one: &PageNode, other: &PageNode| {
        one.kind == other.kind
            && one.name == other.name
            && one.text == other.text
            && one.frame == other.frame
    };
    after
        .iter()
        .filter(|(number, node)| {
            !known.contains(number) && !before.iter().any(|(_, old)| looks(old, node))
        })
        .cloned()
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
        if let Some(hint) = &node.hint {
            for (key, value) in [
                ("dom_id", &hint.id),
                ("dom_class", &hint.classes),
                ("image", &hint.image),
            ] {
                if let Some(value) = value
                    && (request.page_text || key != "image")
                {
                    item[key] = json!(value);
                }
            }
        }
        if let Some(level) = node.level {
            item["level"] = json!(level);
        }
        node.state.write(&mut item);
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
        "page_state": snapshot.state.name(),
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
