//! Whether something on the page moved because of a key or the wheel.
//!
//! A page can move things of its own accord, and the browser reports places up
//! to half a second late. So an element counts only when it lay still before
//! the input, moved after it in a direction the input can move it, and lies
//! still again. One that moves a step every second lies still in between, so
//! something that moved alone is watched for longer than a page that moved as a
//! whole.
use super::Rect;
use std::time::Duration;

/// How long a page lies still before it has come to rest. The browser reports
/// a place that changes every half second.
const REST: Duration = Duration::from_millis(650);
/// The same for something that moved while most of the page did not.
const REST_ALONE: Duration = Duration::from_millis(1300);

/// Where an input can move things.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Toward {
    /// Up or down: the arrow and page keys, which a page can also use to move
    /// something of its own.
    Vertical,
    Horizontal,
    /// The wheel moves what the page holds against its own direction.
    Wheel {
        dx: i32,
        dy: i32,
    },
    /// Any other key.
    Any,
}

impl Toward {
    fn takes(self, (x, y): (f64, f64)) -> bool {
        match self {
            Self::Vertical => y != 0.0,
            Self::Horizontal => x != 0.0,
            Self::Wheel { dx, dy } => x * f64::from(dx) < 0.0 || y * f64::from(dy) < 0.0,
            Self::Any => true,
        }
    }
}

/// One element's places: when it was first looked at, when the input was sent,
/// and last. A place is `None` once the page has dropped the element.
#[derive(Clone, Debug)]
pub(super) struct Track {
    first: Option<Rect>,
    sent: Option<Rect>,
    now: Option<Rect>,
    /// When `now` last changed, from the input on.
    changed: Duration,
}

impl Track {
    pub fn new(first: Option<Rect>, sent: Option<Rect>) -> Self {
        Self {
            first,
            sent,
            now: sent,
            changed: Duration::ZERO,
        }
    }
    pub fn see(&mut self, now: Option<Rect>, at: Duration) {
        if now != self.now {
            self.now = now;
            self.changed = at;
        }
    }
    /// How far it moved since the input, unless it was moving before it.
    fn moved(&self, clip: &Rect) -> Option<(f64, f64)> {
        let (sent, now) = (self.sent?, self.now?);
        (self.first == self.sent)
            .then(|| shift(&sent, &now, clip))
            .flatten()
    }
    /// Dropped by the page after the input, and there before it.
    fn left(&self) -> bool {
        self.first.is_some() && self.first == self.sent && self.now.is_none()
    }
}

/// How far something moved along one axis, from its start and end. The browser
/// cuts a place to what shows of it, so an edge at a limit of `clip` says
/// nothing, or at least how far the other way it went.
fn along(a: (f64, f64), b: (f64, f64), clip: (f64, f64)) -> Option<f64> {
    let cut = |edge: f64| (edge - clip.0).abs() < 1.5 || (edge - clip.1).abs() < 1.5;
    let (start, end) = (b.0 - a.0, b.1 - a.1);
    if (start - end).abs() < 1.5 {
        return Some(start);
    }
    match (cut(a.0) || cut(b.0), cut(a.1) || cut(b.1)) {
        // It grew or shrank.
        (false, false) => None,
        (false, true) => Some(start),
        (true, false) => Some(end),
        (true, true) if start * end < 0.0 => None,
        (true, true) if start == 0.0 || end != 0.0 && end.abs() < start.abs() => Some(end),
        (true, true) => Some(start),
    }
}

/// How far something moved from `a` to `b`, or `None` when it did not.
fn shift(a: &Rect, b: &Rect, clip: &Rect) -> Option<(f64, f64)> {
    let x = along(
        (a.x, a.x + a.width),
        (b.x, b.x + b.width),
        (clip.x, clip.x + clip.width),
    )?;
    let y = along(
        (a.y, a.y + a.height),
        (b.y, b.y + b.height),
        (clip.y, clip.y + clip.height),
    )?;
    let still = |distance: f64| if distance.abs() < 1.0 { 0.0 } else { distance };
    let moved = (still(x), still(y));
    (moved != (0.0, 0.0)).then_some(moved)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Movement {
    /// Nothing the input can have moved.
    None,
    /// Something moves, and has not come to rest.
    Under,
    /// Something moved and lies still again.
    Done,
}

/// What `tracks` say `at` this time after the input.
pub(super) fn movement(tracks: &[Track], toward: Toward, clip: &Rect, at: Duration) -> Movement {
    let counts = |track: &&Track| match track.moved(clip) {
        Some(moved) => toward.takes(moved),
        // Escape and Enter close things.
        None => toward == Toward::Any && track.left(),
    };
    let moved = tracks.iter().filter(counts).collect::<Vec<_>>();
    let placed = tracks.iter().filter(|track| track.sent.is_some()).count();
    let rest = if moved.len() > 1 && moved.len() * 2 >= placed {
        REST
    } else {
        REST_ALONE
    };
    if moved.is_empty() {
        Movement::None
    } else if moved
        .iter()
        .any(|track| at.saturating_sub(track.changed) >= rest)
    {
        Movement::Done
    } else {
        Movement::Under
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Rect = Rect {
        x: 0.0,
        y: 100.0,
        width: 800.0,
        height: 600.0,
    };
    const WHEEL: Toward = Toward::Wheel { dx: 0, dy: 200 };

    fn at(y: f64) -> Option<Rect> {
        Some(Rect {
            x: 10.0,
            y,
            width: 100.0,
            height: 20.0,
        })
    }
    fn millis(value: u64) -> Duration {
        Duration::from_millis(value)
    }
    /// What is said of an element first at `first` and then at each of `then`,
    /// on a page where nothing else moves.
    fn said(first: f64, sent: f64, then: &[(u64, f64)], toward: Toward, end: u64) -> Movement {
        let mut track = Track::new(at(first), at(sent));
        for (time, y) in then {
            track.see(at(*y), millis(*time));
        }
        movement(&[track], toward, &PAGE, millis(end))
    }

    #[test]
    fn a_page_that_scrolled_and_came_to_rest_was_moved() {
        let then = [(100, 380.0), (200, 250.0), (300, 200.0)];
        assert_eq!(said(400.0, 400.0, &then, WHEEL, 400), Movement::Under);
        assert_eq!(said(400.0, 400.0, &then, WHEEL, 1000), Movement::Under);
        assert_eq!(said(400.0, 400.0, &then, WHEEL, 1700), Movement::Done);
        assert_eq!(
            said(400.0, 400.0, &then, Toward::Vertical, 1700),
            Movement::Done
        );
        // Nothing moved, or it moved the other way.
        assert_eq!(said(400.0, 400.0, &[], WHEEL, 1700), Movement::None);
        assert_eq!(
            said(400.0, 400.0, &[(100, 460.0)], WHEEL, 1700),
            Movement::None
        );
        assert_eq!(
            said(400.0, 400.0, &then, Toward::Horizontal, 1700),
            Movement::None
        );
        // Most of the page moved, so there is no need to wait for longer.
        let mut tracks = [400.0, 300.0, 200.0].map(|y| Track::new(at(y), at(y)));
        tracks[0].see(at(300.0), millis(300));
        tracks[1].see(at(200.0), millis(300));
        assert_eq!(
            movement(&tracks, WHEEL, &PAGE, millis(1000)),
            Movement::Done
        );
    }

    #[test]
    fn what_moves_by_itself_confirms_nothing() {
        // It moved before the input already.
        assert_eq!(
            said(400.0, 390.0, &[(100, 380.0), (600, 370.0)], WHEEL, 3000),
            Movement::None
        );
        // It was reported late, and never comes to rest, or takes a step every
        // second.
        for (pace, end) in [(150, 2900), (1000, 3100)] {
            let steps = (1..20)
                .map(|step| (step * pace, 400.0 - 2.0 * step as f64))
                .filter(|(time, _)| *time <= end);
            assert_eq!(
                said(400.0, 400.0, &steps.collect::<Vec<_>>(), WHEEL, end),
                Movement::Under
            );
        }
    }

    #[test]
    fn a_part_cut_by_the_edge_of_the_page_says_how_far_it_moved() {
        let part = |y: f64, height: f64| Rect {
            x: 10.0,
            y,
            width: 100.0,
            height,
        };
        // A long block, cut at the bottom before and after.
        assert_eq!(
            shift(&part(400.0, 300.0), &part(300.0, 400.0), &PAGE),
            Some((0.0, -100.0))
        );
        // Cut at the top once it has moved up, gone past it, and back.
        assert_eq!(
            shift(&part(150.0, 200.0), &part(100.0, 150.0), &PAGE),
            Some((0.0, -100.0))
        );
        assert_eq!(
            shift(&part(400.0, 20.0), &part(100.0, 0.0), &PAGE),
            Some((0.0, -300.0))
        );
        assert_eq!(
            shift(&part(100.0, 0.0), &part(400.0, 20.0), &PAGE),
            Some((0.0, 300.0))
        );
        // A block longer than the page.
        assert_eq!(
            shift(&part(400.0, 300.0), &part(100.0, 600.0), &PAGE),
            Some((0.0, -300.0))
        );
        // It grew: that is no movement.
        assert_eq!(shift(&part(200.0, 50.0), &part(200.0, 90.0), &PAGE), None);
        assert_eq!(shift(&part(200.0, 50.0), &part(200.0, 50.0), &PAGE), None);
    }

    #[test]
    fn something_that_goes_away_answers_only_a_key_that_can_close_it() {
        let mut track = Track::new(at(200.0), at(200.0));
        track.see(None, millis(100));
        let said = |toward| movement(&[track.clone()], toward, &PAGE, millis(1500));
        assert_eq!(said(Toward::Any), Movement::Done);
        assert_eq!(said(Toward::Vertical), Movement::None);
        assert_eq!(said(WHEEL), Movement::None);
    }
}
