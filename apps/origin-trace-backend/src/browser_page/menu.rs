//! The browser's menu commands, found in the menu bar by key equivalent.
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
    /// Why the command was not given: its menu item is disabled. That says
    /// something of the tab only while the browser is the app in front.
    pub fn disabled(self, in_front: bool) -> String {
        let name = self.name();
        if !in_front {
            return format!(
                "Another app came to the front before the browser's {name} command could be pressed, and macOS disables the commands of every app behind it. Nothing was pressed. Ask the researcher to leave that app, then try again."
            );
        }
        let why = match self {
            Self::Back | Self::Forward => ": there is no page to go to",
            Self::Reload => "",
        };
        format!("The browser's {name} command is disabled{why}, so nothing was pressed.")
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

/// A menu item by its fixed key equivalent, and the menu Chromium puts it in.
#[derive(Clone, Copy, Debug)]
pub struct Shortcut {
    key: &'static str,
    modifiers: i64,
    menu: &'static str,
}
impl From<History> for Shortcut {
    fn from(command: History) -> Self {
        let (key, modifiers) = command.key_equivalent();
        Self {
            key,
            modifiers,
            menu: command.menu(),
        }
    }
}

/// Command-period, which stops what the tab in front loads. The browser enables
/// it only while that tab loads something, so it also says whether one does,
/// for as long as the browser is the app in front (`Command`).
pub const STOP: Shortcut = Shortcut {
    key: ".",
    modifiers: 0,
    menu: "View",
};

/// The one menu item with this key equivalent in the menu bar's top-level
/// menus. An item matches only when its modifier mask was read and is equal,
/// so an unreadable mask never passes for Command alone. Several matches are
/// narrowed to the command's own menu, and anything but exactly one left
/// matches nothing, so no other command is ever pressed in its place. A
/// search that reaches `deadline` matches nothing too: an item not yet read
/// could be a second match.
pub fn menu_item<N: Node>(
    menu_bar: N,
    command: impl Into<Shortcut>,
    deadline: Option<std::time::Instant>,
) -> Option<N> {
    const MATCHES: usize = 8;
    let Shortcut {
        key,
        modifiers,
        menu: own,
    } = command.into();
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
        matches.retain(|(title, _)| title == own);
    }
    match matches.len() {
        1 => matches.pop().map(|(_, item)| item),
        _ => None,
    }
}
