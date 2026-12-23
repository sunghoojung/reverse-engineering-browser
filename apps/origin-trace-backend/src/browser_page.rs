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
//! Reload key equivalents are pressed, and a dialog the page's script opened
//! is accepted or dismissed. Nothing types into the address bar, and the only
//! free-form text that reaches a dialog is the answer to the page's own
//! prompt; navigation hands a validated http(s) URL to the browser through
//! the same relay as `open_url`.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
use crate::{
    error::{Error, Result},
    native_input::{self, Node, Rect, Surface},
    validation,
};
use serde_json::{Value, json};

mod actions;
mod dialog;
mod menu;
mod snapshot;
mod tabs;
mod titles;

pub use actions::*;
pub use dialog::*;
pub use menu::*;
pub use snapshot::*;
pub use tabs::*;
pub use titles::*;

/// Network quiet: the store has had no new network record for `quiet`.
/// `last_network` is when the last one was seen, or the wait's start.
pub fn settled(
    now: std::time::Duration,
    last_network: std::time::Duration,
    quiet: std::time::Duration,
) -> bool {
    now.saturating_sub(last_network) >= quiet
}

#[cfg(test)]
mod tests;
