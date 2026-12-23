//! A page's own title in what the browser calls its tab.
use super::*;

/// The page titles seen while their tabs were selected.
///
/// The browser names a tab for screen readers with its page's title and what
/// else there is to say about it: "Inbox - Memory usage - 80 MB", "Inbox -
/// Crashed". Only a selected tab also shows the page, whose own title is
/// exact. For the others the additions are taken off again, and a title seen
/// before is never cut further, since a page may end its title the same way.
#[derive(Default)]
pub struct Titles(std::collections::VecDeque<String>);

/// Titles kept, the oldest forgotten first.
const TITLES: usize = 512;
const TITLE_CHARS: usize = 4096;

/// What can follow a title, in the order the browser adds it. After the
/// first of the last three it adds nothing more. `Some(true)` marks one that
/// goes on with a name or a key.
const ADDED: [(u8, &str, bool); 28] = [
    (1, "Left view", false),
    (1, "Right view", false),
    (1, "Top view", false),
    (1, "Bottom view", false),
    (2, "Part of unnamed group", false),
    (2, "Part of group ", true),
    (3, "Pinned", false),
    (4, "Camera and microphone recording", false),
    (4, "Audio recording", false),
    (4, "Camera recording", false),
    (4, "Tab content shared", false),
    (4, "Video playing in picture-in-picture mode", false),
    (4, "Audio playing", false),
    (4, "Audio muted", false),
    (4, "Bluetooth device connected", false),
    (4, "Bluetooth scan active", false),
    (4, "USB device connected", false),
    (4, "HID device connected", false),
    (4, "Serial port connected", false),
    (4, "Desktop content shared", false),
    (4, "VR presenting to headset", false),
    (5, "Inactive tab", false),
    (7, "Memory usage", false),
    (7, "High memory usage", false),
    (LAST, "Crashed", false),
    (LAST, "Network error", false),
    (LAST, "Permission requested, press ", true),
    (LAST, "Permission requested", false),
];
const LAST: u8 = 9;

/// "80.5 MB", as the browser writes an amount of memory in any language.
fn is_size(text: &str) -> bool {
    let Some((number, unit)) = text.split_once([' ', '\u{a0}', '\u{202f}']) else {
        return false;
    };
    number.starts_with(|first: char| first.is_ascii_digit())
        && number
            .chars()
            .all(|letter| letter.is_ascii_digit() || matches!(letter, '.' | ','))
        && (1..=3).contains(&unit.chars().count())
        && unit.chars().all(char::is_alphabetic)
}

/// The label without its last addition, when that is one the browser puts
/// before what `limit` stands for.
fn shorter(label: &str, limit: u8) -> Option<(&str, u8)> {
    let (rest, last) = label.rsplit_once(" - ")?;
    // "175 MB freed up", for a tab put to sleep.
    if limit > 6 && last.strip_suffix(" freed up").is_some_and(is_size) {
        return Some((rest, 6));
    }
    let (rest, last) = if is_size(last) {
        rest.rsplit_once(" - ")?
    } else {
        (rest, last)
    };
    let sized = label.len() > rest.len() + last.len() + 3;
    ADDED
        .iter()
        .find(|(place, words, more)| {
            sized == (*place == 7)
                && if *more {
                    last.starts_with(words)
                } else {
                    last == *words
                }
        })
        .map(|(place, _, _)| *place)
        .filter(|place| *place < limit)
        // Nothing that comes after them was added.
        .map(|place| (rest, if place == LAST { 4 } else { place }))
}

impl Titles {
    pub const fn new() -> Self {
        Self(std::collections::VecDeque::new())
    }

    /// Remembers a selected tab's page title, unless the tab is already
    /// named after another page than the one still shown.
    pub fn see(&mut self, title: &str, label: &str) {
        let (title, _) = native_input::clean_text(title, TITLE_CHARS);
        let (label, _) = native_input::clean_text(label, TITLE_CHARS);
        let names = label
            .strip_prefix(title.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(" - "));
        if title.is_empty() || !names {
            return;
        }
        self.0.retain(|seen| *seen != title);
        if self.0.len() == TITLES {
            self.0.pop_front();
        }
        self.0.push_back(title);
    }

    /// The page's own title in a tab's label.
    pub fn of(&self, label: &str) -> String {
        let (label, _) = native_input::clean_text(label, TITLE_CHARS);
        let seen = |text: &str| self.0.iter().any(|title| title == text);
        let (mut text, mut limit) = (label.as_str(), u8::MAX);
        while !seen(text)
            && let Some((rest, place)) = shorter(text, limit)
        {
            (text, limit) = (rest, place);
        }
        // Another language's words for the memory a page uses.
        if text == label
            && !seen(text)
            && label.rsplit(" - ").next().is_some_and(is_size)
            && let Some(title) = self
                .0
                .iter()
                .filter(|title| {
                    label
                        .strip_prefix(title.as_str())
                        .is_some_and(|rest| rest.starts_with(" - "))
                })
                .max_by_key(|title| title.len())
        {
            return title.clone();
        }
        text.to_owned()
    }
}
