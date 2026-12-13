//! The latest page snapshot and its refs, held per capture browser, and
//! the page layout a screenshot crops and labels.
use super::*;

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

/// A ref the latest snapshot does not hold, or whose element has left
/// the page. The page is still there, so the answer is a new snapshot,
/// not a new session.
pub(super) fn stale(number: u64) -> Error {
    Error::conflict(format!(
        "{} is not in the latest page snapshot. Call get_browser_snapshot and use a ref from it. Nothing was sent.",
        crate::browser_page::ref_name(number)
    ))
    .with_code(Code::StateConflict)
}

/// The ref an input names, if any.
pub(super) fn named_ref(input: &Input) -> Option<u64> {
    match input {
        Input::Click {
            target: Target::Ref(number),
            ..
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

pub fn snapshot(pid: i32, request: &crate::browser_page::PageRequest) -> Result<Value> {
    ready()?;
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
    let (_, window) = browser(pid)?;
    let page = page(&window, None)?;
    let read = page.retain();
    let (snapshot, handles) =
        crate::browser_page::snapshot(page, Some(Instant::now() + Duration::from_secs(6)))
            .ok_or_else(|| lost("The page has no position on screen."))?;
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
    let document = crate::browser_page::render_page(&snapshot, &numbers, id, request);
    refs.stored = Some(Stored {
        pid,
        id,
        page: read,
        snapshot,
        handles,
        refs: numbers,
    });
    Ok(document)
}

pub fn screen_layout(pid: i32, with_refs: bool) -> Result<ScreenLayout> {
    ready()?;
    let (_, window) = browser(pid)?;
    let page = page(&window, None)?;
    let viewport = page
        .frame()
        .ok_or_else(|| lost("The page has no position on screen."))?;
    let mut layout = ScreenLayout {
        viewport,
        url: page.url().map(|url| crate::browser_page::bounded_url(&url)),
        refs: Vec::new(),
        snapshot_id: None,
    };
    if with_refs {
        // The handles are copied out so the frames below, one accessibility
        // call each, are read without holding the refs every other browser
        // tool waits on.
        let (id, candidates) = {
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
            let candidates: Vec<(u64, Ax)> = stored
                .snapshot
                .nodes
                .iter()
                .zip(&stored.handles)
                .zip(&stored.refs)
                .filter(|((node, _), _)| node.kind.actionable())
                .map(|((_, handle), number)| (*number, handle.retain()))
                .collect();
            (stored.id, candidates)
        };
        layout.snapshot_id = Some(id);
        // Current frames, so a page scrolled since the snapshot is still
        // labeled where its elements are now.
        for (number, handle) in &candidates {
            if layout.refs.len() == crate::browser_page::DRAWN_REFS {
                break;
            }
            let Some(frame) = handle.frame() else {
                continue;
            };
            let (x, y) = (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
            if frame.width > 0.0 && frame.height > 0.0 && viewport.contains(x, y) {
                layout.refs.push((
                    *number,
                    Rect {
                        x: frame.x - viewport.x,
                        y: frame.y - viewport.y,
                        width: frame.width,
                        height: frame.height,
                    },
                ));
            }
        }
    }
    Ok(layout)
}
