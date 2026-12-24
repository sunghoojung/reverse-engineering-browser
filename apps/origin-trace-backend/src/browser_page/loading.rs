//! Whether the tab a window shows loads something, read in a way that also
//! holds while another app is in front.
//!
//! The reload button turns into a stop button for as long as the tab loads, in
//! every window by itself, and says so in its tooltip. Chromium draws it from
//! the same state that enables its Stop command, which says as much only for
//! the app in front: macOS disables the menu commands of every other one.
use super::*;

/// The tooltips of the button in every language of the browser, one to a line
/// after what it stands for (`tools/reload-button-texts.py`). A text that is
/// not among them says nothing.
const TEXTS: &str = include_str!("reload_button.txt");
/// The view class of that button. A popup window has none.
const CLASS: &str = "ReloadButton";

/// The reload button of a window, looked for outside every web page, or `None`
/// also when `deadline` comes first.
pub fn reload_button<N: Node>(window: N, deadline: Option<std::time::Instant>) -> Option<N> {
    let mut queue = std::collections::VecDeque::from([(window, 0usize)]);
    let mut visited = 0;
    while let Some((node, depth)) = queue.pop_front() {
        visited += 1;
        if visited > 4000 || native_input::expired(deadline) {
            return None;
        }
        let role = node.role().unwrap_or_default();
        if role == "AXWebArea" || depth == 30 {
            continue;
        }
        for child in node.children() {
            if role == "AXToolbar"
                && child.role().as_deref() == Some("AXButton")
                && child.classes().iter().any(|class| class == CLASS)
            {
                return Some(child);
            }
            queue.push_back((child, depth + 1));
        }
    }
    None
}

/// Whether the tab loads something, as its window's reload button says.
pub fn loads<N: Node>(button: &N) -> Option<bool> {
    button.described().iter().find_map(|said| {
        TEXTS.lines().find_map(|line| {
            let (says, text) = line.split_once('\t')?;
            (text == said.trim()).then_some(says == "stop")
        })
    })
}

/// What the Stop command says, for the window in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub enabled: bool,
    /// The browser was the app in front before the command was read and after.
    pub in_front: bool,
}

/// Whether the tab a window shows loads something, from the surest sign on, or
/// `None` when nothing tells. `button` is what `loads` says, and `awaited` how
/// many pages the session recorded a request for and no answer yet. One of them
/// can be another tab's, so only none at all says something of this one.
pub fn busy(
    button: Option<bool>,
    command: impl FnOnce() -> Option<Command>,
    awaited: impl FnOnce() -> Option<usize>,
) -> Option<bool> {
    button
        .or_else(|| {
            let command = command()?;
            (command.enabled || command.in_front).then_some(command.enabled)
        })
        .or_else(|| (awaited()? == 0).then_some(false))
}
