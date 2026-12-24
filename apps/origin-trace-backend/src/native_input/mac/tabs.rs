//! The browser's tabs and popup windows: listing, selecting and closing them,
//! the history menu commands, and the two halves of opening a page.
use super::dialog::{covers, open_dialog};
use super::*;
use crate::browser_page::{
    self, Command, Entry, History, Open, STOP, Sight, Titles, Window, menu_item, note_marks,
    note_place, read_window,
};
use crate::count_text::plural;
use std::sync::{Mutex, MutexGuard, PoisonError};

type Tabs = Open<Ax>;

/// The browser's windows in the order they were first seen. macOS lists the
/// one in front first, and an index has to keep its meaning when another
/// window comes to the front.
static WINDOWS: Mutex<(i32, Vec<Ax>)> = Mutex::new((0, Vec::new()));
static TITLES: Mutex<Titles> = Mutex::new(Titles::new());

/// The Stop item of the browser's menu, kept because finding it reads the whole
/// menu bar.
static STOP_ITEM: Mutex<Option<(i32, Ax)>> = Mutex::new(None);
/// A window and its reload button, kept because finding it reads the window.
static RELOAD_BUTTON: Mutex<Option<(Ax, Ax)>> = Mutex::new(None);

fn held<T>(state: &'static Mutex<T>) -> MutexGuard<'static, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the tab that `window` shows loads something, or `None` when nothing
/// tells. `front` says that this window is the browser's own in front.
pub(super) fn busy(app: &Ax, window: &Ax, front: bool, deadline: Instant) -> Option<bool> {
    let limit = deadline.min(Instant::now() + Duration::from_secs(1));
    browser_page::busy(
        reload_button_says(window, limit),
        || front.then(|| stop_command(app, limit)).flatten(),
        awaited_pages,
    )
}

fn reload_button_says(window: &Ax, limit: Instant) -> Option<bool> {
    let mut kept = held(&RELOAD_BUTTON);
    let known = kept
        .as_ref()
        .filter(|(of, _)| of.same(window))
        .and_then(|(_, button)| browser_page::loads(button));
    if known.is_some() {
        return known;
    }
    let button = browser_page::reload_button(window.retain(), Some(limit))?;
    let says = browser_page::loads(&button);
    *kept = Some((window.retain(), button));
    says
}

fn stop_command(app: &Ax, limit: Instant) -> Option<Command> {
    let pid = app.pid()?;
    let before = focused_app(pid);
    let mut kept = held(&STOP_ITEM);
    let known = kept
        .as_ref()
        .filter(|(of, _)| *of == pid)
        .and_then(|(_, item)| item.enabled());
    let enabled = match known {
        Some(enabled) => enabled,
        None => {
            let item = menu_item(app.element("AXMenuBar")?, STOP, Some(limit))?;
            let enabled = item.enabled();
            *kept = Some((pid, item));
            enabled?
        }
    };
    Some(Command {
        enabled,
        in_front: before && focused_app(pid),
    })
}

/// A window seen earlier that is still open while macOS names none: a page in
/// full screen has a Space of its own, and the last window outside it closed.
pub(super) fn elsewhere(pid: i32) -> Option<Ax> {
    let known = held(&WINDOWS);
    let open = |window: &&Ax| window.lives() && window.boolean("AXMinimized") != Some(true);
    (known.0 == pid)
        .then(|| known.1.iter().find(open).map(Ax::retain))
        .flatten()
}

/// The tabs and popups now, or `None` when `deadline` cut the read short, so
/// that a part of the list never says what is gone.
fn read(pid: i32, app: &Ax, front: &Ax, deadline: Instant) -> Option<Tabs> {
    let mut shown = app.elements("AXWindows");
    {
        let mut known = held(&WINDOWS);
        if known.0 != pid {
            *known = (pid, Vec::new());
        }
        // A window that is closed answers nothing any more.
        known.1.retain(Ax::lives);
        // macOS leaves out the windows of another Space, which is where all
        // others are while a page is in full screen.
        for seen in &known.1 {
            if !shown.iter().any(|window| window.same(seen)) {
                shown.push(seen.retain());
            }
        }
    }
    let mut windows: Vec<Window<Ax>> = Vec::new();
    for node in shown {
        // Menus and bubbles are windows too. The browser's own window counts
        // as a dialog itself while the question before leaving is over it.
        if !matches!(
            node.subrole().as_deref(),
            Some("AXStandardWindow" | "AXDialog")
        ) {
            continue;
        }
        let busy = busy(app, &node, node.same(front), deadline);
        let view = read_window(node.retain(), Some(deadline));
        if !view.is_complete() {
            return None;
        }
        if view.is_listed() {
            windows.push(Window { node, view, busy });
        }
    }
    let mut known = held(&WINDOWS);
    // Of those not seen before the ones in front are the newest, and a popup
    // comes after the window that opened it.
    let mut new: Vec<&Window<Ax>> = windows
        .iter()
        .rev()
        .filter(|window| !known.1.iter().any(|seen| seen.same(&window.node)))
        .collect();
    new.sort_by_key(|window| window.view.is_popup());
    let new: Vec<Ax> = new.iter().map(|window| window.node.retain()).collect();
    known.1.extend(new);
    windows.sort_by_key(|window| known.1.iter().position(|seen| seen.same(&window.node)));
    let front = windows
        .iter()
        .position(|window| window.node.same(front))
        .unwrap_or(0);
    Some(browser_page::open(windows, front, &mut held(&TITLES)))
}

/// The same, once the window in front is part of the list: one that has just
/// opened shows its toolbar a moment later. A window that never does, such as
/// one of developer tools, is waited for only shortly.
fn read_settled(pid: i32, deadline: Instant) -> Result<(Ax, Option<Tabs>)> {
    let patience = Instant::now() + Duration::from_millis(600);
    loop {
        let (app, front) = browser(pid)?;
        let tabs = read(pid, &app, &front, deadline);
        let listed = tabs.as_ref().is_some_and(|tabs| {
            tabs.entries
                .iter()
                .any(|entry| entry.window_node.same(&front))
        });
        if listed || Instant::now() >= patience.min(deadline) {
            return Ok((app, tabs));
        }
        sleep(Duration::from_millis(80));
    }
}

/// The tabs and popups, read for up to three seconds and never past an
/// action's deadline `until`.
fn listed(pid: i32, until: Option<Instant>) -> Result<(Ax, Tabs)> {
    let limit = Instant::now() + Duration::from_secs(3);
    let (app, tabs) = read_settled(pid, until.map_or(limit, |until| until.min(limit)))?;
    if until.is_some_and(|until| Instant::now() >= until) {
        return Err(out_of_time("Nothing was changed."));
    }
    match tabs {
        Some(tabs) if !tabs.entries.is_empty() => Ok((app, tabs)),
        _ => Err(lost(
            "The capture browser's windows show no tab strip and no popup window, so its tabs could not be read. Try again; if it stays so, open a page with browser_action new_tab.",
        )),
    }
}

pub fn tabs(pid: i32) -> Result<Value> {
    ready()?;
    let (_, tabs) = listed(pid, None)?;
    let mut document = tabs.document();
    document["action"] = json!("tabs");
    Ok(document)
}

/// The tabs now, when what they are is not worth failing for.
fn seen(pid: i32) -> Option<Tabs> {
    read_settled(pid, Instant::now() + Duration::from_millis(1500))
        .ok()?
        .1
}

/// Does `work`, and adds to its result what it changed about which tab is in
/// front and how many there are: a link can open a popup or a tab, a popup can
/// close itself, and a leave question answered with yes closes its tab.
fn watching(pid: i32, work: impl FnOnce() -> Result<Value>) -> Result<Value> {
    let before = ready().ok().and_then(|()| seen(pid));
    let mut result = work()?;
    let Some(before) = before else {
        return Ok(result);
    };
    let front = |tabs: &Tabs| tabs.active().map(|index| tabs.entries[index].node.retain());
    let changed = |after: &Tabs| {
        let same = match (front(&before), front(after)) {
            (Some(before), Some(after)) => before.same(&after),
            (before, after) => before.is_none() == after.is_none(),
        };
        !same || before.entries.len() != after.entries.len()
    };
    // The tab goes a moment after its dialog.
    let leaves = result["kind"] == "beforeunload" && result["accepted"] == true;
    let after = if leaves {
        wait_for(pid, Duration::from_millis(800), changed)
    } else {
        let after = seen(pid);
        // What the browser blocked is only marked in its address bar.
        if let Some(after) = &after
            && after.marks != before.marks
        {
            note_marks(&mut result, &after.marks);
        }
        after.filter(changed)
    };
    if let Some(after) = after {
        browser_page::note_tabs(&mut result, after.place());
    }
    Ok(result)
}

pub fn act_watching_tabs(pid: i32, input: Input, until: Instant) -> Result<Value> {
    watching(pid, || act(pid, input, until))
}

pub fn answer_dialog(pid: i32, accept: bool, text: Option<&str>, until: Instant) -> Result<Value> {
    watching(pid, || {
        super::dialog::answer_dialog(pid, accept, text, until)
    })
}

/// Polls the tabs until `done` holds, for at most `limit`.
fn wait_for(pid: i32, limit: Duration, done: impl Fn(&Tabs) -> bool) -> Option<Tabs> {
    let deadline = Instant::now() + limit;
    loop {
        let read_by = (Instant::now() + Duration::from_secs(2)).min(deadline);
        let tabs = browser(pid)
            .ok()
            .and_then(|(app, front)| read(pid, &app, &front, read_by));
        if let Some(tabs) = tabs.filter(|tabs| done(tabs)) {
            return Some(tabs);
        }
        if Instant::now() >= deadline {
            return None;
        }
        sleep(Duration::from_millis(100));
    }
}

fn find<'a>(tabs: &'a Tabs, node: &Ax) -> Option<&'a Entry<Ax>> {
    tabs.entries.iter().find(|entry| entry.node.same(node))
}

fn in_front(tabs: &Tabs, node: &Ax) -> bool {
    find(tabs, node).is_some_and(|entry| entry.active)
}

/// Brings an entry to the front: its window with the window's own raise
/// action, then its tab with the tab's own press action, and if the browser
/// ignores that, by setting it selected, which Chromium maps to the same tab
/// selection. No wait runs past `until`.
fn select(pid: i32, app: &Ax, entry: &Entry<Ax>, until: Instant) -> bool {
    let done = |tabs: &Tabs| in_front(tabs, &entry.node);
    let raise = || {
        entry.window_node.set_true("AXMain");
        let _ = entry.window_node.perform("AXRaise");
    };
    raise();
    let steps: &[&dyn Fn()] = &[
        &|| {
            if !entry.popup {
                let _ = entry.node.perform("AXPress");
            }
        },
        &|| {
            if !entry.popup {
                entry.node.set_true("AXValue");
            }
            // A window of an app behind another does not always take the
            // focus within it.
            app.set_true("AXFrontmost");
            raise();
        },
    ];
    for step in steps {
        step();
        if wait_for(pid, left(until, Duration::from_millis(1500)), done).is_some() {
            return true;
        }
        if Instant::now() >= until {
            break;
        }
    }
    false
}

fn at<'a>(tabs: &'a Tabs, index: usize, nothing: &str) -> Result<&'a Entry<Ax>> {
    tabs.entries.get(index).ok_or_else(|| {
        Error::bad(format!(
            "index {index} is past the {}. {nothing}",
            plural(tabs.entries.len(), "tab", "tabs")
        ))
    })
}

pub fn switch_tab(pid: i32, index: usize, until: Instant) -> Result<Value> {
    ready()?;
    let _lock = InputLock::acquire_until(until)?;
    let (app, tabs) = listed(pid, Some(until))?;
    let entry = at(&tabs, index, "Nothing was changed.")?;
    if !entry.active && !select(pid, &app, entry, until) {
        return Err(Error::conflict(
            "The browser did not select that tab. Call get_browser_tabs to see which tab is active.",
        )
        .with_code(Code::CommandOutcomeUnknown));
    }
    let mut result = json!({
        "ok": true,
        "action": "switch_tab",
        "index": index,
        "title": entry.title,
        "already_active": entry.active,
    });
    note_place(&mut result, seen(pid).unwrap_or(tabs).place());
    Ok(result)
}

/// How a press of a close button ended.
enum Closed {
    Gone(Tabs),
    /// The page asks before it is left, or another dialog holds it.
    Asked,
    NotSeen,
}

/// Presses a close button and waits until its tab or window is gone, which
/// only a list that shows the others can say.
fn press_close(pid: i32, button: &Ax, node: &Ax, until: Instant) -> Option<Closed> {
    if button.perform("AXPress") != AX_SUCCESS {
        return None;
    }
    let deadline = Instant::now() + left(until, Duration::from_secs(2));
    loop {
        if let Some(tabs) = wait_for(pid, left(deadline, Duration::from_millis(300)), |tabs| {
            !tabs.entries.is_empty() && find(tabs, node).is_none()
        }) {
            return Some(Closed::Gone(tabs));
        }
        let asked = browser(pid).is_ok_and(|(app, window)| {
            open_dialog(&app, &window).is_some_and(|(dialog, _)| dialog.kind.is_from_page())
        });
        if asked {
            return Some(Closed::Asked);
        }
        if Instant::now() >= deadline {
            return Some(Closed::NotSeen);
        }
    }
}

/// A popup window's own close button, or a tab's. The browser shows a tab's
/// button only while the tab is selected or under the pointer.
fn button_of(entry: &Entry<Ax>) -> Option<Ax> {
    if entry.popup {
        entry.window_node.element("AXCloseButton")
    } else {
        browser_page::close_button(&entry.node)
    }
}

pub fn close_tab(pid: i32, index: Option<usize>, until: Instant) -> Result<Value> {
    ready()?;
    let _lock = InputLock::acquire_until(until)?;
    let (app, tabs) = listed(pid, Some(until))?;
    // Closing the last one leaves the session no page to capture.
    if tabs.entries.len() < 2 {
        return Err(Error::conflict(
            "The capture browser has one tab, and closing it would close its window. Nothing was closed; open another tab first or end the session.",
        )
        .with_code(Code::StateConflict));
    }
    let index = match index {
        Some(index) => index,
        None => tabs
            .active()
            .ok_or_else(|| lost("No tab is active, so pass the index of the tab to close."))?,
    };
    let entry = at(&tabs, index, "Nothing was closed.")?;
    // The tab an agent works in, which closing another one must not change.
    let kept = tabs
        .active()
        .filter(|active| *active != index)
        .map(|active| &tabs.entries[active]);
    let mut button = button_of(entry);
    let mut note = "";
    if button.is_none() && !entry.selected {
        // Selected for as long as it takes to find the button, which stays
        // the tab's own after the tab is behind another again.
        if select(pid, &app, entry, until) {
            button = button_of(entry);
        }
        if let Some(kept) = kept
            && !select(pid, &app, kept, until)
        {
            note = " The active tab may have changed; call get_browser_tabs.";
        }
    }
    if button.is_none() && Instant::now() >= until {
        return Err(out_of_time(&format!("Nothing was closed.{note}")));
    }
    let Some(button) = button else {
        return Err(Error::conflict(format!(
            "No button in that tab is identified as its close button in the accessibility tree, so nothing was closed.{note}"
        ))
        .with_code(Code::DependencyUnavailable));
    };
    let Some(closed) = press_close(pid, &button, &entry.node, until) else {
        return Err(lost(format!(
            "The browser refused to press that tab's close button, so nothing was closed.{note}"
        )));
    };
    let mut result = json!({
        "action": "close_tab",
        "index": index,
        "title": entry.title,
    });
    let (closed, reason) = match closed {
        Closed::Gone(mut now) => {
            if let Some(kept) = kept
                && !in_front(&now, &kept.node)
                && select(pid, &app, kept, until)
            {
                now = seen(pid).unwrap_or(now);
            }
            note_place(&mut result, now.place());
            (true, None)
        }
        Closed::Asked => (
            false,
            Some(
                "The close button was pressed, and the page has a dialog open, so the tab is still there. dialog names it: answer it with browser_action answer_dialog, where accept true on a beforeunload dialog closes the tab.",
            ),
        ),
        Closed::NotSeen => (
            false,
            Some("The close button was pressed, but the tab was not seen to close."),
        ),
    };
    if !closed {
        note_place(&mut result, seen(pid).unwrap_or(tabs).place());
    }
    result["ok"] = json!(closed);
    result["closed"] = json!(closed);
    result["confirmed"] = json!(closed);
    if let Some(reason) = reason {
        result["unconfirmed"] = json!(reason);
    }
    Ok(result)
}

pub fn history(pid: i32, command: History, until: Instant) -> Result<Value> {
    ready()?;
    let (app, window) = browser(pid)?;
    // Under an alert the menu takes the press and does nothing with it, and
    // under a box on the window it is disabled for another reason than the page.
    let refuse_under_dialog = || {
        open_dialog(&app, &window)
            .and_then(|(dialog, on)| held_by(&dialog, None, || covers(&dialog, &on, &window)))
            .map_or(Ok(()), Err)
    };
    refuse_under_dialog()?;
    let _lock = InputLock::acquire_until(until)?;
    // A menu command acts on the key window, so the capture browser is
    // brought to the front first, as for input.
    activate(&app, &window, pid, until)
        .map_err(|error| error.with_note(" Nothing was pressed."))?;
    let bar = app
        .element("AXMenuBar")
        .ok_or_else(|| lost("The capture browser shows no menu bar. Nothing was pressed."))?;
    let item = menu_item(bar, command, Some(until));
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
    // A disabled item can take the press, and then nothing happens. The browser
    // brings its menu up to date up to a second after it changed pages.
    let patience = Instant::now() + left(until, Duration::from_millis(1500));
    while item.enabled() == Some(false) {
        let in_front = focused_app(pid);
        if !in_front || Instant::now() >= patience {
            return Err(lost(command.disabled(in_front)));
        }
        sleep(Duration::from_millis(100));
    }
    // One can have opened while the browser came to the front.
    refuse_under_dialog()?;
    if item.perform("AXPress") != AX_SUCCESS {
        return Err(lost(format!(
            "The browser refused the {} command. Nothing changed.",
            command.name()
        )));
    }
    Ok(json!({"ok": true, "action": command.name(), "pressed": true}))
}

/// What the tab in front shows, read once.
pub fn sight(pid: i32, until: Instant) -> Result<Option<Sight>> {
    ready()?;
    let (app, window) = browser(pid)?;
    let deadline = until.min(Instant::now() + Duration::from_secs(2));
    Ok(look(&app, &window, deadline))
}

/// What the tab that the window in front shows is, read once, or `None` when
/// that took longer than until `deadline`.
pub(super) fn look(app: &Ax, window: &Ax, deadline: Instant) -> Option<Sight> {
    let busy = busy(app, window, true, deadline);
    browser_page::look(window.retain(), busy, Some(deadline))
}

pub fn opening(pid: i32, patience: Duration, until: Instant) -> Result<Opening> {
    ready()?;
    let patience_ends = Instant::now() + left(until, patience);
    let tabs = loop {
        match listed(pid, Some(until)) {
            Ok((_, tabs)) => break tabs,
            Err(error) if Instant::now() >= patience_ends => return Err(error),
            Err(_) => sleep(Duration::from_millis(150)),
        }
    };
    let active = tabs.active().ok_or_else(|| {
        lost("No tab is active, so there is no tab to navigate. Nothing was opened.")
    })?;
    let active = &tabs.entries[active];
    Ok(Opening {
        active: Handle(active.node.retain()),
        // Found now, while the tab is selected and shows it.
        close: button_of(active).map(Handle),
        before: tabs
            .entries
            .iter()
            .map(|entry| Handle(entry.node.retain()))
            .collect(),
        patience,
    })
}

/// Closes what `opening` found in front, now that another tab is.
fn replace(pid: i32, opening: &Opening, until: Instant) -> Option<&'static str> {
    let _lock = match InputLock::acquire_until(until) {
        Ok(lock) => lock,
        Err(_) => return Some("input_busy"),
    };
    let Some(tabs) = seen(pid).filter(|tabs| !tabs.entries.is_empty()) else {
        return Some("window_unavailable");
    };
    let Some(entry) = find(&tabs, &opening.active.0) else {
        return Some("previous_tab_gone");
    };
    if entry.active {
        return Some("previous_tab_still_active");
    }
    let Some(button) = opening
        .close
        .as_ref()
        .map(|button| button.0.retain())
        .or_else(|| button_of(entry))
    else {
        return Some("no_close_button");
    };
    match press_close(pid, &button, &entry.node, until) {
        Some(Closed::Gone(_)) => None,
        Some(Closed::Asked) => Some("dialog_open"),
        Some(Closed::NotSeen) => Some("close_not_seen"),
        None => Some("close_refused"),
    }
}

pub fn opened(pid: i32, opening: Opening, close: bool, until: Instant) -> Opened {
    let unseen = |kept| Opened {
        kept,
        state: None,
        url: None,
        place: Value::Null,
    };
    if ready().is_err() {
        return unseen(Some("accessibility_unavailable"));
    }
    if Instant::now() >= until {
        return unseen(Some("new_tab_not_seen"));
    }
    // The relay returns once the browser took the URL; the tab can appear a
    // moment later.
    let new = wait_for(pid, left(until, Duration::from_secs(5)), |tabs| {
        tabs.entries.iter().any(|entry| {
            entry.active
                && !opening
                    .before
                    .iter()
                    .any(|before| before.0.same(&entry.node))
        })
    });
    let new = new.and_then(|tabs| {
        let index = tabs.active()?;
        Some(tabs.entries[index].node.retain())
    });
    let Some(new) = new else {
        let mut opened = unseen(Some("new_tab_not_seen"));
        // A browser that used up the time answers no further question soon.
        if let Some(tabs) = (Instant::now() < until).then(|| seen(pid)).flatten() {
            opened.place = tabs.place();
        }
        return opened;
    };
    let kept = close.then(|| replace(pid, &opening, until)).flatten();
    // The browser shows the tab that asks, not the new one.
    if kept == Some("dialog_open") {
        let mut opened = unseen(kept);
        opened.place = seen(pid).map_or(Value::Null, |tabs| tabs.place());
        return opened;
    }
    // A server that refuses answers at once and one that is slow can take as
    // long as it likes, so this waits only for the first signs.
    let limit = Duration::from_millis(1500) + opening.patience;
    let shown = wait_for(pid, left(until, limit), |tabs| {
        in_front(tabs, &new) && (tabs.sight.url.is_some() || tabs.sight.state.failed())
    })
    .or_else(|| (Instant::now() < until).then(|| seen(pid)).flatten());
    let sight = shown
        .as_ref()
        .filter(|tabs| in_front(tabs, &new))
        .map(|tabs| tabs.sight.clone());
    Opened {
        kept,
        state: sight.as_ref().map(|sight| sight.state),
        url: sight.and_then(|sight| sight.url),
        place: shown.map_or(Value::Null, |tabs| tabs.place()),
    }
}
