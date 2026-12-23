//! The latest page snapshot and its refs, held per capture browser, and
//! the page layout a screenshot crops and labels.
use super::desk::Mac;
use super::dialog::{name_dialog, open_dialog};
use super::*;
use crate::native_input::steps::{Showing, stale};

/// The latest page snapshot of this backend's capture browser: its nodes,
/// their accessibility elements and their refs.
struct Stored {
    pid: i32,
    id: u64,
    /// The web area the snapshot read, so refs are drawn only on it and
    /// never on a page another tab shows since.
    page: Ax,
    snapshot: crate::browser_page::Snapshot,
    handles: Vec<Ax>,
    refs: Vec<u64>,
}
struct Refs {
    next_ref: u64,
    next_id: u64,
    stored: Option<Stored>,
}
static REFS: std::sync::Mutex<Refs> = std::sync::Mutex::new(Refs {
    next_ref: 1,
    next_id: 1,
    stored: None,
});

fn refs() -> std::sync::MutexGuard<'static, Refs> {
    REFS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The ref an input names, if any.
pub(super) fn named_ref(input: &Input) -> Option<u64> {
    match input {
        Input::Click {
            target: Target::Ref(number),
            ..
        }
        | Input::Hover {
            target: Target::Ref(number),
        }
        | Input::Type {
            target: Some(number),
            ..
        }
        | Input::Scroll {
            target: Some(number),
            ..
        } => Some(*number),
        _ => None,
    }
}

/// Refuses a ref the latest snapshot of this browser does not hold,
/// before any accessibility call.
pub(super) fn known(pid: i32, number: u64) -> Result<()> {
    let refs = refs();
    refs.stored
        .as_ref()
        .is_some_and(|stored| stored.pid == pid && stored.refs.contains(&number))
        .then_some(())
        .ok_or_else(|| stale(number))
}

/// The element a ref names in the latest snapshot of this browser.
pub(super) fn element(pid: i32, number: u64) -> Result<Ax> {
    let refs = refs();
    let stored = refs
        .stored
        .as_ref()
        .filter(|stored| stored.pid == pid)
        .ok_or_else(|| stale(number))?;
    stored
        .refs
        .iter()
        .position(|item| *item == number)
        .map(|index| stored.handles[index].retain())
        .ok_or_else(|| stale(number))
}

/// The ref of an element, or of the one around it that has one, in the latest
/// snapshot of this browser.
pub(super) fn ref_of(pid: i32, node: &Ax) -> Option<u64> {
    let refs = refs();
    let stored = refs.stored.as_ref().filter(|stored| stored.pid == pid)?;
    let mut node = node.retain();
    for _ in 0..8 {
        if let Some(index) = stored.handles.iter().position(|handle| handle.same(&node)) {
            return Some(stored.refs[index]);
        }
        node = node.element("AXParent")?;
    }
    None
}

/// The element that took the place of the one a ref names, which the page has
/// made anew since the snapshot. The ref names the new one from then on.
/// `place` is where the old one was last seen, if it was since the snapshot.
pub(super) fn again(
    pid: i32,
    number: u64,
    page: &Ax,
    place: Option<Rect>,
    until: Instant,
) -> Result<Ax> {
    refs()
        .stored
        .as_ref()
        .filter(|stored| stored.pid == pid && stored.page.same(page))
        .ok_or_else(|| stale(number))?;
    // Read without holding the refs every other browser tool waits on.
    let limit = until.min(Instant::now() + Duration::from_secs(6));
    let (now, handles) = crate::browser_page::snapshot(page.retain(), Some(limit))
        .ok_or_else(|| lost("The page has no position on screen."))?;
    if Instant::now() >= until {
        return Err(out_of_time(""));
    }
    let mut refs = refs();
    let stored = refs
        .stored
        .as_mut()
        .filter(|stored| stored.pid == pid && stored.page.same(page))
        .ok_or_else(|| stale(number))?;
    let at = stored
        .refs
        .iter()
        .position(|item| *item == number)
        .ok_or_else(|| stale(number))?;
    let place = place.unwrap_or(stored.snapshot.nodes[at].frame);
    let named = |index: usize| {
        let mut others = stored.handles.iter().enumerate();
        others.any(|(other, handle)| other != at && handle.same(&handles[index]))
    };
    let found = crate::browser_page::again(&stored.snapshot, at, &place, &now, named)
        .ok_or_else(|| {
            Error::conflict(format!(
                "The page has removed {} or made it anew since the snapshot, and nothing there now is certain to be the same control. Call get_browser_snapshot and use a ref from it.",
                crate::browser_page::ref_name(number)
            ))
            .with_code(Code::StateConflict)
        })?;
    stored.handles[at] = handles[found].retain();
    stored.snapshot.nodes[at].frame = now.nodes[found].frame;
    Ok(handles[found].retain())
}

/// The address the tab in front shows, which the page's own accessibility
/// element does not know after a step back within one document.
fn shown_url(app: &Ax, window: &Ax, page: &Ax) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(1);
    crate::browser_page::read_window(window.retain(), Some(deadline))
        .sight(tabs::busy(app, deadline))
        .url
        .or_else(|| page.url())
        .map(|url| crate::browser_page::bounded_url(&url))
}

pub fn snapshot(pid: i32, request: &crate::browser_page::PageRequest) -> Result<Value> {
    ready()?;
    let (app, window) = browser(pid)?;
    let mut document =
        read(pid, &app, &window, request).map_err(|error| name_dialog(error, &app, &window))?;
    // Looked for on every page of a snapshot: one can open in between.
    if let Some((dialog, _)) = open_dialog(&app, &window) {
        document["dialog"] = dialog.document(request.page_text);
    }
    Ok(document)
}

fn read(
    pid: i32,
    app: &Ax,
    window: &Ax,
    request: &crate::browser_page::PageRequest,
) -> Result<Value> {
    if let Some(id) = request.snapshot_id {
        let refs = refs();
        let stored = refs
            .stored
            .as_ref()
            .filter(|stored| stored.pid == pid && stored.id == id)
            .ok_or_else(|| {
                Error::conflict(format!(
                    "Snapshot {id} is not the latest one. Call get_browser_snapshot without snapshot_id for a new snapshot."
                ))
                .with_code(Code::StateConflict)
            })?;
        return Ok(crate::browser_page::render_page(
            &stored.snapshot,
            &stored.refs,
            id,
            request,
        ));
    }
    let page = page(app, window, None)?;
    await_state(pid, &page, None);
    let refs = take(
        pid,
        app,
        window,
        page,
        Instant::now() + Duration::from_secs(6),
    )?;
    let stored = refs.stored.as_ref().expect("just stored");
    Ok(crate::browser_page::render_page(
        &stored.snapshot,
        &stored.refs,
        stored.id,
        request,
    ))
}

/// The nodes of the page that show now, with their refs. This is a snapshot
/// like any other, so its refs work and it is the latest one from then on.
pub(super) fn showing(browser: &Mac, page: &Ax, until: Instant) -> Result<Showing> {
    let limit = until.min(Instant::now() + Duration::from_secs(6));
    let refs = take(
        browser.pid,
        &browser.app,
        &browser.window,
        page.retain(),
        limit,
    )?;
    let stored = refs.stored.as_ref().expect("just stored");
    let nodes = stored.refs.iter().copied().zip(&stored.snapshot.nodes);
    Ok(Showing {
        nodes: nodes
            .filter(|(_, node)| node.visible())
            .map(|(number, node)| (number, node.clone()))
            .collect(),
        cut: stored.snapshot.is_cut(),
    })
}

/// Reads the page and keeps it as the latest snapshot.
fn take(
    pid: i32,
    app: &Ax,
    window: &Ax,
    page: Ax,
    limit: Instant,
) -> Result<std::sync::MutexGuard<'static, Refs>> {
    let shown = page.retain();
    let (mut snapshot, handles) = crate::browser_page::snapshot(page, Some(limit))
        .ok_or_else(|| lost("The page has no position on screen."))?;
    snapshot.url = shown_url(app, window, &shown);
    let mut refs = refs();
    let previous = refs
        .stored
        .take()
        .filter(|stored| stored.pid == pid)
        .map(|stored| {
            stored
                .handles
                .into_iter()
                .zip(stored.refs)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut next = refs.next_ref;
    let numbers =
        crate::browser_page::assign_refs(&previous, &handles, &mut next, Ax::hash, Ax::same);
    refs.next_ref = next;
    let id = refs.next_id;
    refs.next_id += 1;
    refs.stored = Some(Stored {
        pid,
        id,
        page: shown,
        snapshot,
        handles,
        refs: numbers,
    });
    Ok(refs)
}

pub fn screen_layout(pid: i32, with_refs: bool) -> Result<ScreenLayout> {
    ready()?;
    let (app, window) = browser(pid)?;
    let page = page(&app, &window, None).map_err(|error| name_dialog(error, &app, &window))?;
    let viewport = page
        .frame()
        .ok_or_else(|| lost("The page has no position on screen."))?;
    let mut layout = ScreenLayout {
        viewport,
        url: shown_url(&app, &window, &page),
        refs: Vec::new(),
        texts: Vec::new(),
        snapshot_id: None,
        dialog: open_dialog(&app, &window).map(|(dialog, _)| dialog.document(false)),
    };
    if with_refs {
        // The handles are copied out so the frames below, one accessibility
        // call each, are read without holding the refs every other browser
        // tool waits on.
        let (id, candidates, texts) = {
            let refs = refs();
            let stored = refs
                .stored
                .as_ref()
                .filter(|stored| stored.pid == pid && stored.page.same(&page))
                .ok_or_else(|| {
                    Error::conflict(
                        "refs draws the latest page snapshot's refs, and there is none of the page shown now; call get_browser_snapshot first.",
                    )
                    .with_code(Code::StateConflict)
                })?;
            let handles = || stored.snapshot.nodes.iter().zip(&stored.handles);
            let candidates: Vec<(u64, Ax, crate::browser_page::PageNode)> = handles()
                .zip(&stored.refs)
                .filter(|((node, _), _)| node.drawn())
                .map(|((node, handle), number)| (*number, handle.retain(), node.clone()))
                .collect();
            let texts: Vec<Ax> = handles()
                .filter(|(node, _)| node.kind.is_text())
                .map(|(_, handle)| handle.retain())
                .collect();
            (stored.id, candidates, texts)
        };
        layout.snapshot_id = Some(id);
        // Current frames, so a page scrolled since the snapshot is still
        // labeled where its elements are now.
        let shown = |handle: &Ax| {
            let frame = handle.frame()?;
            viewport.shows(&frame).then_some(Rect {
                x: frame.x - viewport.x,
                y: frame.y - viewport.y,
                width: frame.width,
                height: frame.height,
            })
        };
        for (number, handle, node) in &candidates {
            if layout.refs.len() == crate::browser_page::DRAWN_REFS {
                break;
            }
            if let Some(frame) = shown(handle) {
                layout.refs.push((*number, frame));
                layout.texts.extend(node.words(&frame));
            }
        }
        // Only for where the labels go, so a long page's text is not waited
        // for.
        let deadline = Instant::now() + Duration::from_secs(1);
        layout.texts.extend(
            texts
                .iter()
                .take_while(|_| Instant::now() < deadline)
                .filter_map(shown),
        );
    }
    Ok(layout)
}
