//! What stands for a box to tick that the page has hidden: the words of its
//! label. The browser does not say which text is whose label, so a text counts
//! only when nothing else can own it: not a link or a button inside the label,
//! and not another box whose name has the same words.
use super::aim::walk_texts;
use super::*;

/// Nodes of a group looked at for boxes.
const NODES: usize = 160;

/// Whether a control is a box to tick, which pages often hide behind a drawing
/// of their own.
pub(super) fn is_box(node: &impl Node) -> bool {
    matches!(node.role().as_deref(), Some("AXCheckBox" | "AXRadioButton"))
}

/// The boxes to tick a node holds, itself included, or `None` when it holds
/// too much to say.
fn boxes_in<N: Live>(node: &N) -> Option<Vec<N>> {
    let mut stack = vec![node.clone_handle()];
    let mut boxes = Vec::new();
    for _ in 0..NODES {
        let Some(node) = stack.pop() else {
            return Some(boxes);
        };
        if is_box(&node) {
            boxes.push(node);
        } else {
            stack.extend(node.children());
        }
    }
    None
}

/// Whether a group holds no box but the one whose label it can be.
pub(super) fn holds_one_box<N: Live>(group: &N) -> bool {
    boxes_in(group).is_some_and(|boxes| boxes.len() < 2)
}

/// Whether a group is no higher than a box to tick with its words, which a part
/// of a page with an overlay of its own is.
pub(super) fn is_row(group: &impl Node) -> bool {
    frame_of(group).height < 200.0
}

/// The largest row around a hidden box that holds no other one, which is what
/// the page shows for it.
pub(super) fn own_group<N: Live>(node: &N) -> N {
    let mut own = node.clone_handle();
    for _ in 0..4 {
        match own.parent() {
            Some(group)
                if group.role().as_deref() != Some("AXWebArea")
                    && is_row(&group)
                    && holds_one_box(&group) =>
            {
                own = group;
            }
            _ => break,
        }
    }
    own
}

/// What gets a click on an element, seen from one that is around it.
pub(super) enum Reach<N> {
    /// The one around it.
    Itself,
    /// A control of its own in between.
    Inner(N),
    /// It is somewhere else.
    Outside,
}

pub(super) fn reach<N: Live>(found: &N, of: &N) -> Reach<N> {
    let mut node = found.clone_handle();
    let mut inner = None;
    for _ in 0..96 {
        if node.same(of) {
            return inner.map_or(Reach::Itself, Reach::Inner);
        }
        if inner.is_none() && is_control(&node) && !is_part(&node, of) {
            inner = Some(node.clone_handle());
        }
        let Some(parent) = node.parent() else {
            break;
        };
        node = parent;
    }
    Reach::Outside
}

/// Whether a click on `found` reaches `part` and not a control in between.
pub(super) fn stands_for<N: Live>(found: &N, part: &N) -> bool {
    matches!(reach(found, part), Reach::Itself)
}

/// Whether what has the role of a control is only a part of the one around it:
/// the day of a date, the option a select shows, the text field of a combobox.
fn is_part<N: Live>(inner: &N, of: &N) -> bool {
    let role = |node: &N| node.role().unwrap_or_default();
    match role(of).as_str() {
        "AXDateField" | "AXTimeField" => role(inner) == "AXIncrementor",
        "AXPopUpButton" => role(inner) == "AXMenuItem",
        _ => takes_text(of) && takes_text(inner),
    }
}

/// A text and its words.
type Words<N> = (N, String);

fn words_under<N: Live>(node: &N) -> Vec<Words<N>> {
    walk_texts(node, |node| !is_control(node))
        .into_iter()
        .map(|text| {
            let words = clean_name(&text.value_text().unwrap_or_default());
            (text, words)
        })
        .filter(|(_, words)| !words.is_empty())
        .collect()
}

/// The texts near a hidden box that are its label for certain, those that say
/// its whole name first: in the smallest group that holds no other box, or
/// right beside it in one that does.
pub(super) fn words<N: Live>(node: &N) -> Vec<N> {
    let name = clean_name(&node.name());
    let own = |texts: Vec<Words<N>>| {
        let mut texts = texts
            .into_iter()
            .filter(|(_, words)| name.contains(words.as_str()))
            .collect::<Vec<_>>();
        texts.sort_by_key(|(_, words)| *words != name);
        texts.into_iter().map(|(text, _)| text).collect::<Vec<_>>()
    };
    let mut inner = node.clone_handle();
    for _ in 0..4 {
        let Some(group) = inner.parent().filter(|group| {
            // A box inside a link or a button has no label of its own there.
            group.role().as_deref() != Some("AXWebArea") && !is_control(group)
        }) else {
            break;
        };
        let Some(boxes) = boxes_in(&group) else {
            break;
        };
        if boxes.len() > 1 {
            let others = boxes
                .iter()
                .filter(|other| !other.same(node))
                .map(|other| clean_name(&other.name()))
                .collect::<Vec<_>>();
            return own(beside(&group, &inner, &name, &others));
        }
        let texts = own(words_under(&group));
        if !texts.is_empty() {
            return texts;
        }
        inner = group;
    }
    Vec::new()
}

/// The texts right after `inner` in a group of several boxes, or else right
/// before it, without any that can be the label of one of the `others`.
fn beside<N: Live>(group: &N, inner: &N, name: &str, others: &[String]) -> Vec<Words<N>> {
    let children = group.children();
    let Some(at) = children.iter().position(|child| child.same(inner)) else {
        return Vec::new();
    };
    let all = words_under(group);
    // Another box has the words in its name as well. They are this one's only
    // when they are its whole name, and the other has a text with its own.
    let certain = |words: &str| {
        others
            .iter()
            .filter(|other| other.contains(words))
            .all(|other| {
                words == name && other != name && all.iter().any(|(_, text)| text == other)
            })
    };
    let run = |children: Vec<&N>| {
        let mut texts = Vec::new();
        for child in children {
            if boxes_in(child).is_none_or(|boxes| !boxes.is_empty()) {
                break;
            }
            texts.extend(
                words_under(child)
                    .into_iter()
                    .filter(|(_, words)| name.contains(words.as_str()) && certain(words)),
            );
        }
        texts
    };
    let after = run(children[at + 1..].iter().collect());
    let before = run(children[..at].iter().rev().collect());
    let whole = |texts: &[Words<N>]| texts.iter().any(|(_, words)| words == name);
    if after.is_empty() || whole(&before) && !whole(&after) {
        before
    } else {
        after
    }
}
