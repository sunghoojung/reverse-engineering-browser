//! Trusted clicks, typing, keys and scrolling, each checked against the page
//! at the last moment.
use super::snapshot::{element, known, named_ref, stale};
use super::*;

/// Clicks the element a ref names: scrolled into view by accessibility if
/// it is outside the viewport, then hit-tested like a named control.
fn click_ref(pid: i32, page: &Ax, number: u64, count: u8) -> Result<((f64, f64), Rect)> {
    let element = element(pid, number)?;
    if !element.within(page) {
        return Err(stale(number));
    }
    let viewport = page
        .frame()
        .ok_or_else(|| lost("The page has no position on screen. No input was sent."))?;
    let center = |frame: &Rect| (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
    let mut frame = element.frame().ok_or_else(|| stale(number))?;
    if !viewport.contains(center(&frame).0, center(&frame).1) {
        let _ = element.perform("AXScrollToVisible");
        sleep(Duration::from_millis(350));
        frame = element.frame().ok_or_else(|| stale(number))?;
    }
    let point = center(&frame);
    if frame.width <= 0.0 || frame.height <= 0.0 || !viewport.contains(point.0, point.1) {
        return Err(lost(format!(
            "{} is not inside the page viewport and could not be scrolled into view. No input was sent.",
            crate::browser_page::ref_name(number)
        )));
    }
    move_to(point);
    if !focused_app(pid) || !hits(point, pid, &element) {
        return Err(lost(
            "Something else is under that element now, so no click was sent.",
        ));
    }
    for click in 1..=i64::from(count) {
        mouse(LEFT_DOWN, point, click);
        sleep(Duration::from_millis(70));
        mouse(LEFT_UP, point, click);
        sleep(Duration::from_millis(90));
    }
    Ok((point, viewport))
}

fn focused_role(pid: i32) -> Option<String> {
    system()
        .element("AXFocusedUIElement")
        .filter(|focused| focused.pid() == Some(pid))
        .and_then(|focused| focused.role())
}

/// Every step, the wait for another session's input included, stops at
/// `until`.
pub fn act(pid: i32, input: Input, until: Instant) -> Result<Value> {
    // Without a snapshot that holds it, a ref names nothing, whatever
    // the Accessibility grant, so that answer comes first.
    if let Some(number) = named_ref(&input) {
        known(pid, number)?;
    }
    ready()?;
    let (app, window) = browser(pid)?;
    if input == Input::List {
        let (listing, _) = controls(&page(&window, Some(until))?, until)?;
        let mut document = listing.document();
        document["ok"] = json!(true);
        document["action"] = json!("list_inputs");
        return Ok(document);
    }
    // Scrolling an element into view is an accessibility action: it
    // moves no pointer and needs no focus.
    if let Input::Scroll {
        target: Some(number),
        ..
    } = input
    {
        let page = page(&window, Some(until))?;
        let element = element(pid, number)?;
        if !element.within(&page) {
            return Err(stale(number));
        }
        let status = element.perform("AXScrollToVisible");
        if status == AX_ACTION_UNSUPPORTED {
            return Err(lost(
                "The browser does not scroll that element into view. Scroll by dx and dy instead.",
            ));
        }
        sleep(Duration::from_millis(250));
        let viewport = page.frame();
        let visible = element
            .frame()
            .zip(viewport)
            .is_some_and(|(frame, viewport)| {
                viewport.contains(frame.x + frame.width / 2.0, frame.y + frame.height / 2.0)
            });
        return Ok(json!({
            "ok": true,
            "action": "scroll",
            "ref": crate::browser_page::ref_name(number),
            "visible": visible,
        }));
    }
    let _lock = InputLock::acquire_until(until)?;
    activate(&app, &window, pid, until)?;
    let page = page(&window, Some(until))?;
    match input {
        Input::List => unreachable!("handled above"),
        Input::Click {
            target: Target::Ref(number),
            count,
        } => {
            let (point, viewport) = click_ref(pid, &page, number, count)?;
            Ok(json!({
                "ok": true,
                "action": "click",
                "x": point.0 - viewport.x,
                "y": point.1 - viewport.y,
                "ref": crate::browser_page::ref_name(number),
            }))
        }
        Input::Click { target, count } => {
            let (listing, nodes) = controls(&page, until)?;
            let (point, index) = resolve(&listing, &target)?;
            move_to(point);
            let scope = index.map_or(&page, |index| &nodes[index]);
            // Checked at the last moment: an overlay, a dialog, another
            // window or a moved page fails here instead of being clicked.
            if !focused_app(pid) || !hits(point, pid, scope) {
                return Err(lost(
                    "Something else is under that point now, so no click was sent.",
                ));
            }
            for click in 1..=i64::from(count) {
                mouse(LEFT_DOWN, point, click);
                sleep(Duration::from_millis(70));
                mouse(LEFT_UP, point, click);
                sleep(Duration::from_millis(90));
            }
            Ok(json!({
                "ok": true,
                "action": "click",
                "x": point.0 - listing.viewport.x,
                "y": point.1 - listing.viewport.y,
                "target": index.map(|index| {
                    let element = &listing.elements[index];
                    json!({"role": element.role, "name": element.name})
                }),
            }))
        }
        Input::Type {
            text,
            target,
            clear,
            submit,
        } => {
            if Instant::now() >= until {
                return Err(out_of_time("No input was sent."));
            }
            if let Some(number) = target {
                click_ref(pid, &page, number, 1)?;
                sleep(Duration::from_millis(150));
            }
            if clear {
                // The field is cleared only with time left to type into it.
                if Instant::now() >= until {
                    return Err(out_of_time(
                        "The field was clicked, but nothing was cleared or typed.",
                    ));
                }
                let editable = focused_role(pid).is_some_and(|role| {
                    ["AXTextField", "AXTextArea", "AXComboBox"].contains(&role.as_str())
                });
                if !focus_in_page(pid, &page) || !editable {
                    return Err(lost(
                        "clear needs the keyboard focus in a text field of the page, so nothing was typed. Click the field or pass its ref.",
                    ));
                }
                // Select the field's text and delete it, as a person does.
                key_with(KEY_A, None, FLAG_COMMAND);
                key(BACKSPACE, None);
            }
            let total = text.chars().count();
            // What was already done to the field when typing stops early.
            let lead = match (target.is_some(), clear) {
                (true, true) => "The field was clicked and cleared, then typing",
                (true, false) => "The field was clicked, then typing",
                (false, true) => "The field was cleared, then typing",
                (false, false) => "Typing",
            };
            let mut units = [0u16; 2];
            for (sent, character) in text.chars().enumerate() {
                // A browser slow to answer the focus check could hold
                // the answer past the client's timeout.
                if Instant::now() >= until {
                    return Err(Error::new(
                        408,
                        format!(
                            "{lead} stopped after {sent} of {total} characters because the browser answered too slowly to finish within the action's 25 seconds. Type the rest in another action."
                        ),
                    )
                    .with_code(Code::Timeout));
                }
                if !focus_in_page(pid, &page) {
                    return Err(lost(format!(
                        "The keyboard focus left the page, so typing stopped after {sent} of {total} characters. Click a field in the page first."
                    )));
                }
                key(0, Some(character.encode_utf16(&mut units)));
                sleep(Duration::from_millis(20));
            }
            if submit {
                if !focus_in_page(pid, &page) {
                    return Err(lost(
                        "The keyboard focus left the page after typing, so Enter was not pressed.",
                    ));
                }
                key(ENTER, None);
            }
            let mut result = json!({"ok": true, "action": "type", "characters": total});
            if let Some(number) = target {
                result["ref"] = json!(crate::browser_page::ref_name(number));
            }
            if clear {
                result["cleared"] = json!(true);
            }
            if submit {
                result["submitted"] = json!(true);
            }
            Ok(result)
        }
        Input::Press(name, code) => {
            // Escape only closes things, so it is allowed anywhere in the
            // browser; every other key needs the focus in the page.
            let allowed = if code == ESCAPE {
                focused_app(pid)
            } else {
                focus_in_page(pid, &page)
            };
            if !allowed {
                return Err(lost(
                    "The keyboard focus is not in the page, so no key was sent. Click a control in the page first.",
                ));
            }
            key(code, None);
            Ok(json!({"ok": true, "action": "press", "key": name}))
        }
        Input::Scroll { dx, dy, .. } => {
            let viewport = page
                .frame()
                .ok_or_else(|| lost("The page has no position on screen. No input was sent."))?;
            let center = (
                viewport.x + viewport.width / 2.0,
                viewport.y + viewport.height / 2.0,
            );
            // Wheel events go to the view under the pointer.
            move_to(center);
            if !focused_app(pid) || !hits(center, pid, &page) {
                return Err(lost(
                    "Something else covers the page center, so no scroll was sent.",
                ));
            }
            post(unsafe { (api().cg_scroll)(null(), SCROLL_PIXELS, 2, -dy, -dx) });
            Ok(json!({"ok": true, "action": "scroll", "dx": dx, "dy": dy}))
        }
    }
}
