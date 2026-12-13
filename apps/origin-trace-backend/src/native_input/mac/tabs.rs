//! The tab strip, tab selection and closing, the history menu commands and
//! the two halves of navigate.
use super::*;

/// The tab strip, read for up to three seconds and never past an action's
/// deadline `until`.
fn strip(window: &Ax, until: Option<Instant>) -> Result<Vec<(crate::browser_page::Tab, Ax)>> {
    let limit = Instant::now() + Duration::from_secs(3);
    let tabs = crate::browser_page::tab_strip(
        window.retain(),
        Some(until.map_or(limit, |until| until.min(limit))),
    );
    if until.is_some_and(|until| Instant::now() >= until) {
        return Err(out_of_time("Nothing was changed."));
    }
    if tabs.is_empty() {
        return Err(lost(
            "The capture browser's window shows no tab strip, so its tabs could not be read.",
        ));
    }
    Ok(tabs)
}

/// The active tab's HTTP(S) page, if it shows one, searched for at most
/// two seconds and never past `until`.
fn active_page(window: &Ax, until: Option<Instant>) -> Option<Ax> {
    let limit = Instant::now() + Duration::from_secs(2);
    find_page(
        window.retain(),
        Some(until.map_or(limit, |until| until.min(limit))),
    )
}

pub fn tabs(pid: i32) -> Result<Value> {
    ready()?;
    let (_, window) = browser(pid)?;
    let tabs = strip(&window, None)?;
    let page = active_page(&window, None);
    let url = page.as_ref().and_then(Node::url);
    let loaded = page.as_ref().and_then(Node::loaded);
    let mut document = crate::browser_page::tabs_document(&tabs, url, loaded);
    document["action"] = json!("tabs");
    Ok(document)
}

/// Polls the tab strip until `done` holds, for at most `limit`.
fn wait_for_strip(
    window: &Ax,
    limit: Duration,
    done: impl Fn(&[(crate::browser_page::Tab, Ax)]) -> bool,
) -> Option<Vec<(crate::browser_page::Tab, Ax)>> {
    let deadline = Instant::now() + limit;
    loop {
        // A read cut short by the deadline finds no tab group rather
        // than part of one, so done never sees a partial strip.
        let read_by = (Instant::now() + Duration::from_secs(2)).min(deadline);
        let tabs = crate::browser_page::tab_strip(window.retain(), Some(read_by));
        if done(&tabs) {
            return Some(tabs);
        }
        if Instant::now() >= deadline {
            return None;
        }
        sleep(Duration::from_millis(150));
    }
}

/// Selects a tab with the tab element's own press action, and if the
/// browser ignores that, by setting it selected, which Chromium maps to
/// the same tab selection. Neither wait runs past `until`.
fn select(window: &Ax, tab: &Ax, index: usize, until: Instant) -> bool {
    let selected = |tabs: &[(crate::browser_page::Tab, Ax)]| {
        tabs.get(index).is_some_and(|(tab, _)| tab.active)
    };
    let _ = tab.perform("AXPress");
    if wait_for_strip(window, left(until, Duration::from_millis(1500)), selected).is_some() {
        return true;
    }
    if Instant::now() >= until {
        return false;
    }
    tab.set_true("AXValue");
    wait_for_strip(window, left(until, Duration::from_millis(1000)), selected).is_some()
}

pub fn switch_tab(pid: i32, index: usize, until: Instant) -> Result<Value> {
    ready()?;
    let (_, window) = browser(pid)?;
    let _lock = InputLock::acquire_until(until)?;
    let tabs = strip(&window, Some(until))?;
    let Some((tab, element)) = tabs.get(index) else {
        return Err(Error::bad(format!(
            "index {index} is past the {} tabs. Nothing was changed.",
            tabs.len()
        )));
    };
    if !tab.active && !select(&window, element, index, until) {
        return Err(Error::conflict(
            "The browser did not select that tab. Call get_browser_tabs to see which tab is active.",
        )
        .with_code(Code::CommandOutcomeUnknown));
    }
    Ok(json!({
        "ok": true,
        "action": "switch_tab",
        "index": index,
        "title": tab.title,
        "already_active": tab.active,
    }))
}

/// Presses a tab's own close button. A narrow inactive tab hides its
/// button, so that tab is selected first, and a refusal after that says the
/// active tab moved.
fn close(
    window: &Ax,
    tabs: &[(crate::browser_page::Tab, Ax)],
    index: usize,
    until: Instant,
) -> Result<()> {
    let mut button = crate::browser_page::close_button(&tabs[index].1);
    let tried = button.is_none() && !tabs[index].0.active;
    let selected = tried && select(window, &tabs[index].1, index, until);
    if selected {
        button = crate::browser_page::close_button(&tabs[index].1);
    }
    let moved = moved_note(tried, selected);
    if button.is_none() && Instant::now() >= until {
        return Err(out_of_time(&format!("Nothing was closed.{moved}")));
    }
    let Some(button) = button else {
        return Err(Error::conflict(format!(
            "No button in that tab is identified as its close button in the accessibility tree, so nothing was closed.{moved}"
        ))
        .with_code(Code::DependencyUnavailable));
    };
    let status = button.perform("AXPress");
    if status != AX_SUCCESS {
        return Err(Error::conflict(format!(
            "The browser refused to press that tab's close button, so nothing was closed.{moved}"
        ))
        .with_code(Code::TargetUnavailable));
    }
    Ok(())
}

/// What a failed close adds when it had to select the tab first, so the
/// caller knows the active tab is no longer the one it was.
fn moved_note(tried: bool, selected: bool) -> &'static str {
    match (tried, selected) {
        (_, true) => {
            " The tab was selected first to show its close button, so it is the active tab now."
        }
        (true, false) => {
            " The tab was pressed to show its close button, so it may be the active tab now; call get_browser_tabs."
        }
        (false, false) => "",
    }
}

pub fn close_tab(pid: i32, index: Option<usize>, until: Instant) -> Result<Value> {
    ready()?;
    let (_, window) = browser(pid)?;
    let _lock = InputLock::acquire_until(until)?;
    let tabs = strip(&window, Some(until))?;
    // Closing the last tab closes the window, and with it what the
    // session captures.
    if tabs.len() < 2 {
        return Err(Error::conflict(
            "The capture browser has one tab, and closing it would close its window. Nothing was closed; open another tab first or end the session.",
        )
        .with_code(Code::StateConflict));
    }
    let index = match index {
        Some(index) if index < tabs.len() => index,
        Some(index) => {
            return Err(Error::bad(format!(
                "index {index} is past the {} tabs. Nothing was closed.",
                tabs.len()
            )));
        }
        None => tabs
            .iter()
            .position(|(tab, _)| tab.active)
            .ok_or_else(|| lost("No tab is active, so pass the index of the tab to close."))?,
    };
    let title = tabs[index].0.title.clone();
    let count = tabs.len();
    close(&window, &tabs, index, until)?;
    let closed = wait_for_strip(&window, left(until, Duration::from_secs(2)), |tabs| {
        !tabs.is_empty() && tabs.len() < count
    });
    Ok(json!({
        "ok": true,
        "action": "close_tab",
        "index": index,
        "title": title,
        "closed": closed.is_some(),
        "tab_count": closed.map_or(count, |tabs| tabs.len()),
    }))
}

pub fn history(pid: i32, command: crate::browser_page::History, until: Instant) -> Result<Value> {
    ready()?;
    let (app, window) = browser(pid)?;
    let _lock = InputLock::acquire_until(until)?;
    // A menu command acts on the key window, so the capture browser is
    // brought to the front first, as for input.
    activate(&app, &window, pid, until)?;
    let bar = app
        .element("AXMenuBar")
        .ok_or_else(|| lost("The capture browser shows no menu bar. Nothing was pressed."))?;
    let item = crate::browser_page::menu_item(bar, command, Some(until));
    if item.is_none() && Instant::now() >= until {
        return Err(out_of_time("Nothing was pressed."));
    }
    let Some(item) = item else {
        return Err(Error::conflict(format!(
            "The capture browser's menus have no single item with the {} key equivalent. Nothing was pressed.",
            command.name()
        ))
        .with_code(Code::DependencyUnavailable));
    };
    let enabled = item.enabled();
    let status = item.perform("AXPress");
    if status != AX_SUCCESS {
        return Err(Error::conflict(format!(
            "The browser refused the {} command{}. Nothing changed.",
            command.name(),
            if enabled == Some(false) {
                ": there may be no page to go to"
            } else {
                ""
            }
        ))
        .with_code(Code::TargetUnavailable));
    }
    Ok(json!({"ok": true, "action": command.name(), "pressed": true}))
}

pub fn page_loaded(pid: i32, until: Instant) -> Result<Option<bool>> {
    ready()?;
    let (_, window) = browser(pid)?;
    Ok(active_page(&window, Some(until)).map(|page| page.loaded().unwrap_or(false)))
}

pub fn navigation_start(pid: i32, until: Instant) -> Result<Replaced> {
    ready()?;
    let (_, window) = browser(pid)?;
    let tabs = strip(&window, Some(until))?;
    let (_, element) = tabs.iter().find(|(tab, _)| tab.active).ok_or_else(|| {
        lost("No tab is active, so there is no tab to navigate. Nothing was opened.")
    })?;
    Ok(Replaced {
        tab: Handle(element.retain()),
        count: tabs.len(),
    })
}

pub fn navigation_finish(
    pid: i32,
    replaced: Replaced,
    until: Instant,
) -> (bool, Option<&'static str>, usize) {
    let count = replaced.count;
    if ready().is_err() {
        return (false, Some("accessibility_unavailable"), count);
    }
    let Ok((_, window)) = browser(pid) else {
        return (false, Some("window_unavailable"), count);
    };
    let _lock = match InputLock::acquire_until(until) {
        Ok(lock) => lock,
        Err(_) => return (false, Some("input_busy"), count),
    };
    // The relay returns once the browser took the URL; the tab can
    // appear a moment later.
    let Some(tabs) = wait_for_strip(&window, left(until, Duration::from_secs(5)), |tabs| {
        tabs.len() > count
    }) else {
        return (false, Some("new_tab_not_seen"), count);
    };
    let Some(index) = tabs
        .iter()
        .position(|(_, element)| element.same(&replaced.tab.0))
    else {
        return (false, Some("previous_tab_gone"), tabs.len());
    };
    if tabs[index].0.active {
        return (false, Some("previous_tab_still_active"), tabs.len());
    }
    // The replaced tab is inactive now; a hidden close button is left
    // alone rather than selecting it away from the new page.
    let Some(button) = crate::browser_page::close_button(&tabs[index].1) else {
        return (false, Some("no_close_button"), tabs.len());
    };
    if button.perform("AXPress") != AX_SUCCESS {
        return (false, Some("close_refused"), tabs.len());
    }
    let total = tabs.len();
    match wait_for_strip(&window, left(until, Duration::from_secs(2)), |tabs| {
        !tabs.is_empty() && tabs.len() < total
    }) {
        Some(tabs) => (true, None, tabs.len()),
        None => (false, Some("close_not_seen"), total),
    }
}
