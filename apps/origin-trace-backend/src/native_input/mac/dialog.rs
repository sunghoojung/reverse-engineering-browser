//! The dialog open in the capture browser: naming it, refusing work it would
//! hold up, and pressing its own buttons.
use super::*;
use crate::browser_page::{Dialog, Own, lies_on, page_hosts, read_dialog};

/// The open dialog and the window it is in. One of the page's comes before
/// one of the browser's own. The page is searched for its hosts only for a box
/// that can be the page's: this is asked again and again while an input runs,
/// and a permission request can stay open for long.
pub(super) fn open_dialog(app: &Ax, window: &Ax) -> Option<(Dialog<Ax>, Ax)> {
    let mut browsers = None;
    let mut hosts = None;
    for candidate in app.elements("AXWindows") {
        // Most calls end here: no other window is a dialog.
        let Some(mut dialog) = read_dialog(&candidate, &[]) else {
            continue;
        };
        if dialog.own == Some(Own::Unknown) {
            let hosts = hosts.get_or_insert_with(|| {
                let deadline = Some(Instant::now() + Duration::from_secs(2));
                find_page(window.retain(), deadline)
                    .map(|page| page_hosts(page, deadline))
                    .unwrap_or_default()
            });
            dialog = read_dialog(&candidate, hosts)?;
        }
        if dialog.kind.is_from_page() {
            return Some((dialog, candidate));
        }
        browsers.get_or_insert((dialog, candidate));
    }
    browsers
}

/// Whether the browser's dialog, found in `on`, lies on `window`. Asked of one
/// that is known to hold the window it lies on.
pub(super) fn covers(dialog: &Dialog<Ax>, on: &Ax, window: &Ax) -> bool {
    on.same(window)
        || lies_on(
            window.retain(),
            dialog,
            Some(Instant::now() + Duration::from_secs(1)),
        )
}

/// A failure while a dialog is open, with the dialog named: it is usually
/// why.
pub(super) fn name_dialog(error: Error, app: &Ax, window: &Ax) -> Error {
    // One that a step found names it already.
    if error.reason.code == Code::DialogOpen {
        return error;
    }
    let Some((dialog, _)) = open_dialog(app, window) else {
        return error;
    };
    let title = if dialog.title.is_empty() {
        String::new()
    } else {
        format!(": {}", dialog.title)
    };
    let kind = dialog.kind.name();
    if dialog.kind.is_from_page() {
        return error
            .with_note(&format!(
                " The page has a dialog open ({kind}{title}), which holds it until browser_action answer_dialog answers it."
            ))
            .with_code(Code::DialogOpen);
    }
    match dialog.own {
        // An error of a tab that waits for a sign-in explains it already.
        Some(own @ (Own::Sheet { .. } | Own::Alert | Own::Print)) => error
            .with_note(&format!(" {}", own.explained()))
            .with_code(Code::DialogOpen),
        _ => error.with_note(&format!(
            " The browser itself has a dialog open ({kind}{title})."
        )),
    }
}

pub fn dialog(pid: i32) -> Result<Option<Value>> {
    ready()?;
    let (app, window) = browser(pid)?;
    Ok(open_dialog(&app, &window).map(|(dialog, _)| dialog.document(false)))
}

/// Fails only for a dialog: without Accessibility or a window, the work
/// itself says so.
pub fn refuse_under_dialog(pid: i32) -> Result<()> {
    if ready().is_err() {
        return Ok(());
    }
    let Ok((app, window)) = browser(pid) else {
        return Ok(());
    };
    match open_dialog(&app, &window) {
        Some((dialog, _)) if dialog.kind.is_from_page() => Err(dialog_open(dialog.kind)),
        _ => Ok(()),
    }
}

/// Waits up to `limit` for a dialog to open.
fn await_dialog(app: &Ax, window: &Ax, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if open_dialog(app, window).is_some() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(Duration::from_millis(80));
    }
}

pub fn answer_dialog(pid: i32, accept: bool, text: Option<&str>, until: Instant) -> Result<Value> {
    ready()?;
    let (app, window) = browser(pid)?;
    let _lock = InputLock::acquire_until(until)?;
    let Some((dialog, shown)) = open_dialog(&app, &window) else {
        return Err(lost("No dialog is open. Nothing was pressed."));
    };
    if let Some(own) = dialog.own {
        return answer_own(&app, &dialog, own, &shown, accept, until);
    }
    let kind = dialog.kind.name();
    if let Some(text) = text {
        let Some(field) = &dialog.field else {
            return Err(Error::conflict(format!(
                "text answers a prompt, and the open dialog is of kind {kind}. Nothing was pressed."
            ))
            .with_code(Code::StateConflict));
        };
        field.set("AXValue", cfstr(text).0);
        if field.value_text().as_deref() != Some(text) {
            return Err(lost(
                "The prompt did not take the text, so nothing was pressed.",
            ));
        }
    }
    // An alert has one button, which is also how a person dismisses it.
    let button = if accept {
        dialog.accept
    } else {
        dialog.dismiss.or(dialog.accept)
    };
    let refused =
        || lost("The browser refused to press the dialog's button. The dialog is still open.");
    let button = button.ok_or_else(refused)?;
    if button.perform("AXPress") != AX_SUCCESS {
        return Err(refused());
    }
    let open = || {
        app.elements("AXWindows")
            .iter()
            .any(|window| window.same(&shown))
    };
    // Chromium drops a press in the first moments a dialog is up, so that a
    // double click cannot answer it, and drops one that follows another too
    // closely. The button belongs to this dialog, so pressing it again can
    // never answer the next one.
    let deadline = Instant::now() + left(until, Duration::from_secs(4));
    let mut pressed = Instant::now();
    while open() && Instant::now() < deadline {
        sleep(Duration::from_millis(80));
        if pressed.elapsed() > Duration::from_millis(800) && open() {
            button.perform("AXPress");
            pressed = Instant::now();
        }
    }
    let closed = !open();
    if closed {
        // A page can open the next one at once, which the result then names.
        await_dialog(&app, &window, Duration::from_millis(300));
    }
    let mut result = json!({
        "ok": closed,
        "action": "answer_dialog",
        "kind": kind,
        "accepted": accept,
        "confirmed": closed,
    });
    if !closed {
        result["unconfirmed"] = json!("The button was pressed, but the dialog is still open.");
    }
    Ok(result)
}

/// Cancels a dialog of the browser's own that keeps input from the page. What
/// one of them asks is the researcher's to decide, so none is ever accepted.
fn answer_own(
    app: &Ax,
    dialog: &Dialog<Ax>,
    own: Own,
    shown: &Ax,
    accept: bool,
    until: Instant,
) -> Result<Value> {
    let named = if dialog.title.is_empty() {
        String::new()
    } else {
        format!(" ({})", dialog.title)
    };
    if accept || !own.cancels() {
        return Err(lost(format!(
            "The open dialog{named} is the browser's own and not the page's, so nothing was pressed. {}",
            own.explained()
        )));
    }
    let open = || {
        // A sheet is part of the window it holds; the others are windows.
        read_dialog(shown, &[]).is_some_and(|now| now.own == Some(own))
            && (matches!(own, Own::Sheet { .. })
                || app
                    .elements("AXWindows")
                    .iter()
                    .any(|window| window.same(shown)))
    };
    let closes = |limit: Duration| {
        let deadline = Instant::now() + left(until, limit);
        while open() {
            if Instant::now() >= deadline {
                return false;
            }
            sleep(Duration::from_millis(80));
        }
        true
    };
    let pid = app.pid().unwrap_or_default();
    let pressed = dialog
        .dismiss
        .as_ref()
        .is_some_and(|button| button.perform("AXPress") == AX_SUCCESS);
    let mut closed = pressed && closes(Duration::from_millis(1500));
    if !closed {
        // Escape does the same, wherever the focus is in the browser.
        if !focused_app(pid) {
            activate(app, shown, pid, until)?;
        }
        hands::Hands::new(Quartz).key(ESCAPE, &[]);
        closed = closes(Duration::from_secs(3));
    }
    let mut result = json!({
        "ok": closed,
        "action": "answer_dialog",
        "kind": dialog.kind.name(),
        "accepted": false,
        "confirmed": closed,
    });
    if closed {
        result["note"] = json!(own.cancelled());
    } else {
        result["unconfirmed"] = json!(
            "Cancel was pressed, but the browser's box is still open. Ask the researcher to close it."
        );
    }
    Ok(result)
}
