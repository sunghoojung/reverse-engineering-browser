//! The platform-independent half of the browser tools an agent drives its own
//! capture browser with: the page snapshot and its element refs, the tab
//! strip, the menu commands for history, and the `browser_action` requests.
//!
//! Everything here reads the browser's accessibility tree through the
//! `native_input::Node` trait, so the macOS layer only answers attributes and
//! performs the few actions this module chooses. There is no Chrome DevTools
//! Protocol and no page JavaScript.
//!
//! Browser UI is touched in exactly three ways, each on an element the
//! browser itself exposes: a tab in the tab strip is selected, a tab's own
//! close button is pressed, and the menu items with the fixed Back, Forward
//! and Reload key equivalents are pressed. Nothing types into the address
//! bar, and no free-form text reaches browser UI; navigation hands a
//! validated http(s) URL to the browser through the same relay as `open_url`.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
use crate::{
    error::{Error, Result},
    native_input::{self, Node, Rect, Surface},
    validation,
};
use serde_json::{Value, json};

mod actions;
mod menu;
mod snapshot;
mod tabs;

pub use actions::*;
pub use menu::*;
pub use snapshot::*;
pub use tabs::*;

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
