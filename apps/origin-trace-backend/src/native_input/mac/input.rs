//! Running one input against the capture browser: the lock, the window in
//! front and the page it is for, before the steps begin and after they end.
use super::desk::Mac;
use super::dialog::{covers, name_dialog, open_dialog};
use super::snapshot::{known, named_ref};
use super::*;
use crate::browser_page::Own;
use crate::native_input::steps::{Scene, controls, report};

/// Every step, the wait for another session's input included, stops at
/// `until`.
pub fn act(pid: i32, input: Input, until: Instant) -> Result<Value> {
    // Without a snapshot that holds it, a ref names nothing, whatever
    // the Accessibility grant, so that answer comes first.
    if let Some(number) = named_ref(&input) {
        known(pid, number).map_err(unsent)?;
    }
    ready()?;
    if input == Input::List {
        return list(pid, until);
    }
    let (app, window) = browser(pid).map_err(unsent)?;
    let open = open_dialog(&app, &window);
    if let Some((dialog, on)) = &open
        && let Some(held) = held_by(dialog, Some(&input), || covers(dialog, on, &window))
    {
        return Err(held);
    }
    let over_all = |dialog: &crate::browser_page::Dialog<Ax>| dialog.own == Some(Own::Alert);
    let alert = open.as_ref().is_some_and(|(dialog, _)| over_all(dialog));
    let desk = Mac {
        pid,
        app: app.retain(),
        window: window.retain(),
    };
    let mut result = send(desk, open.is_some(), input, until)
        .map_err(|error| name_dialog(error, &app, &window))?;
    if let Some((dialog, _)) = open_dialog(&app, &window) {
        result["dialog"] = dialog.document(false);
        if alert && over_all(&dialog) {
            result["ok"] = json!(false);
            report(
                &mut result,
                Err("Escape was sent, but the alert over the browser is still open, so nothing reaches the page. Ask the researcher to answer it.".into()),
            );
        }
    }
    Ok(result)
}

fn list(pid: i32, until: Instant) -> Result<Value> {
    let (app, window) = browser(pid)?;
    let page =
        page(&app, &window, Some(until)).map_err(|error| name_dialog(error, &app, &window))?;
    await_state(pid, &page, Some(until));
    let (listing, _) = controls(&page, Instant::now(), until, Instant::now)?;
    let mut document = listing.document();
    document["ok"] = json!(true);
    document["action"] = json!("list_inputs");
    if let Some((dialog, _)) = open_dialog(&app, &window) {
        document["dialog"] = dialog.document(false);
    }
    Ok(document)
}

fn send(desk: Mac, dialog: bool, input: Input, until: Instant) -> Result<Value> {
    let (pid, app, window) = (desk.pid, desk.app.retain(), desk.window.retain());
    // Dropped after the scene, so no key is down when another session's input
    // begins.
    let _lock;
    let escapes = matches!(input, Input::Press(_, ESCAPE));
    let page = if named_ref(&input).is_some() && matches!(input, Input::Scroll { .. }) {
        // Scrolling an element into view is an accessibility action: it
        // moves no pointer and needs no focus.
        page(&app, &window, Some(until))?
    } else {
        _lock = InputLock::acquire_until(until)?;
        // Escape closes what the browser shows now, so nothing is raised over
        // it.
        if !(escapes && focused_app(pid)) {
            activate(&app, &window, pid, until).map_err(unsent)?;
        }
        let page = match page(&app, &window, Some(until)) {
            Err(_) if escapes => window.retain(),
            page => page.map_err(unsent)?,
        };
        await_state(pid, &page, Some(until));
        page
    };
    let mut scene = Scene {
        desk,
        page,
        input,
        dialog,
        hands: hands::Hands::new(Quartz),
    };
    scene.run(until)
}
