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
    /// The first picture inside it, by its alternative text or file.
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
        let control = within.control(&role, subrole.as_deref());
        let inside = within.child(&node, &role, subrole.as_deref());
        let kind = match role.as_str() {
            _ if control == Some(native_input::OPTION) => control.map(Kind::Control),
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

fn describe<N: Node>(
    node: &N,
    kind: Kind,
    frame: Rect,
    clip: Rect,
    frame_depth: u32,
    within: Within,
) -> PageNode {
    let mut item = PageNode {
        kind,
        name: String::new(),
        text: None,
        value: None,
        cut: false,
        masked: false,
        level: None,
        url: None,
        hint: None,
        state: State::default(),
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
            item.state = State::read(node, "link", within);
        }
        Kind::Control(role) => {
            item.name = native_input::control_name(node, role);
            item.state = State::read(node, role, within);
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
                "color" => item.value = node.value_text().map(|value| native_input::hex(&value)),
                "datefield" | "timefield" => {
                    item.value = native_input::moment(node).map(|value| text(value, &mut item));
                }
                role if FieldKind::of(role).is_some() => {
                    let value = node
                        .value_text()
                        .or_else(|| node.value_number().map(|value| format!("{value}")));
                    item.value = value.map(|value| text(value, &mut item));
                }
                _ => {}
            }
        }
    }
    if kind.actionable() && item.name.is_empty() {
        item.hint = Hint::read(node);
    }
    item
}

/// Addresses are returned at every level, as elsewhere, but bounded and
/// without embedded credentials: navigate and new_tab refuse a URL with
/// `user:pass@`, and a link, frame or tab address carrying one would
/// otherwise reach the model even in the passive setup.
pub(crate) fn bounded_url(url: &str) -> String {
    native_input::clean_text(&without_userinfo(url), 2048).0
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

/// Which node of a new snapshot stands for `old[at]`, when the page has made
/// its elements anew: the one with the same role, name, text and address. Of
/// several such it is the one between the same neighbours, so that in a list
/// where a row went away the button of another row is never taken for it, or
/// the one in the same position while nothing else about them changed. `None`
/// when that does not settle it.
pub fn again(old: &[PageNode], at: usize, new: &[PageNode]) -> Option<usize> {
    let same = |a: &PageNode, b: &PageNode| {
        a.kind == b.kind
            && a.name == b.name
            && a.text == b.text
            && a.url == b.url
            && a.hint == b.hint
    };
    let wanted = old.get(at)?;
    let alike = |nodes: &[PageNode]| {
        (0..nodes.len())
            .filter(|index| same(wanted, &nodes[*index]))
            .collect::<Vec<_>>()
    };
    let (before, now) = (alike(old), alike(new));
    if before.len() == 1 && now.len() == 1 {
        return now.first().copied();
    }
    let beside = |nodes: &[PageNode], index: usize| {
        let near = |index: Option<usize>| index.and_then(|index| nodes.get(index)).cloned();
        [near(index.checked_sub(1)), near(index.checked_add(1))]
    };
    let [above, below] = beside(old, at);
    let alike = |a: &Option<PageNode>, b: &Option<PageNode>| match (a, b) {
        (Some(a), Some(b)) => same(a, b),
        (None, None) => true,
        _ => false,
    };
    let between = |nodes: &[PageNode], found: &[usize]| {
        found
            .iter()
            .copied()
            .filter(|index| {
                let [over, under] = beside(nodes, *index);
                alike(&above, &over) && alike(&below, &under)
            })
            .collect::<Vec<_>>()
    };
    // Neighbours that several had before tell none of them from another.
    if let ([_], [only]) = (&between(old, &before)[..], &between(new, &now)[..]) {
        return Some(*only);
    }
    // A list of rows that all read alike, redrawn as it was.
    let nth = before.iter().position(|index| *index == at)?;
    now.get(nth)
        .copied()
        .filter(|index| before.len() == now.len() && new[*index].frame == wanted.frame)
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
                if let Some(value) = value {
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
