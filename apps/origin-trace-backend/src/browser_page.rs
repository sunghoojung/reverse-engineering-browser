//! The platform-independent half of the browser tools an agent drives its own
//! capture browser with: the page snapshot and its element refs, the tab
//! strip, the menu commands for history, and the `browser_action` requests.
//!
//! Everything here reads the browser's accessibility tree through the
//! `native_input::Node` trait, so the macOS layer only answers attributes and
//! performs the few actions this module chooses. There is no Chrome DevTools
//! Protocol and no page JavaScript.
//!
//! Browser UI is touched in exactly five ways, each on an element the
//! browser itself exposes: a tab in the tab strip is selected, a browser
//! window is brought to the front, the own close button of a tab or of a
//! popup window is pressed, the menu items with the fixed Back, Forward and
//! Reload key equivalents are pressed, and a dialog is answered: one the
//! page's script opened is accepted or dismissed, and one of the browser's own
//! that keeps input from the page (the question where to save a file, the print
//! preview, a sign-in) is cancelled and never accepted. Nothing types into the
//! address bar, and the only free-form text that reaches a dialog is the answer
//! to the page's own prompt; navigation hands a validated http(s) URL to the
//! browser through the same relay as `open_url`.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
use crate::{
    error::{Error, Result},
    native_input::{self, Node, Rect, Surface},
    validation,
};
use serde_json::{Value, json};

mod actions;
mod again;
mod dialog;
mod loading;
mod menu;
mod shown;
mod snapshot;
mod tabs;
mod titles;

pub use actions::*;
pub use again::*;
pub use dialog::*;
// Only the macOS half asks whether a tab loads.
#[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
pub use loading::*;
pub use menu::*;
pub use shown::*;
pub use snapshot::*;
pub use tabs::*;
pub use titles::*;

#[cfg(test)]
mod tests;
