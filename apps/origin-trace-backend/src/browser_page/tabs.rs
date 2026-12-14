//! The browser's own tab strip and a tab's close button, never a page's.
use super::*;

/// Tabs read from one strip, and the bound on a tab index.
pub(super) const TABS: usize = 200;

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
