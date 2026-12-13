//! The history commands, found in the menu bar by key equivalent.
use super::*;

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
/// matches nothing, so no other command is ever pressed in its place. A
/// search that reaches `deadline` matches nothing too: an item not yet read
/// could be a second match.
pub fn menu_item<N: Node>(
    menu_bar: N,
    command: History,
    deadline: Option<std::time::Instant>,
) -> Option<N> {
    const MATCHES: usize = 8;
    let (key, modifiers) = command.key_equivalent();
    let mut matches = Vec::new();
    for bar_item in menu_bar.children() {
        let title = bar_item.name();
        for menu in bar_item.children() {
            for item in menu.children() {
                if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                    return None;
                }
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
