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

/// Whether a click on `found` reaches `part`, which stands for a box, and not
/// a control of its own in between.
pub(super) fn stands_for<N: Live>(found: &N, part: &N) -> bool {
    let mut node = found.clone_handle();
    for _ in 0..32 {
        if node.same(part) {
            return true;
        }
        if is_control(&node) {
            return false;
        }
        let Some(parent) = node.parent() else {
            break;
        };
        node = parent;
    }
    false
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
