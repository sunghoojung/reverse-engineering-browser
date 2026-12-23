//! Where to press a control, and when the pointer is known to be on it.
//!
//! A link that wraps has a box around all its lines, whose centre can lie
//! beside the text, so it is pressed on one of its lines. And a page can shift
//! as the pointer arrives, while the browser's own idea of where things are
//! lags behind the page, so one answer about a point is never enough.
use super::Rect;

/// The lines that `characters`, the places of a text's characters in reading
/// order, stand on.
pub(super) fn lines(characters: &[Rect]) -> Vec<Rect> {
    let mut lines: Vec<Rect> = Vec::new();
    // A line break and a space that is not drawn have no size.
    for next in characters
        .iter()
        .filter(|next| next.width > 0.0 && next.height > 0.0)
    {
        match lines.last_mut() {
            Some(line) if same_line(line, next) => *line = around(line, next),
            _ => lines.push(*next),
        }
    }
    lines
}

/// Whether two boxes share more than half the height of the lower one.
fn same_line(a: &Rect, b: &Rect) -> bool {
    let shared = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
    shared > a.height.min(b.height) / 2.0
}

fn around(a: &Rect, b: &Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// The points to press for something that is at `frame` with its text on
/// `lines`, the best one first, of what shows in `clip`: the widest line of a
/// text that wraps, and otherwise the middle, then a place to either side of
/// it, above and below, for a control whose middle is covered.
pub(super) fn spots(frame: &Rect, lines: &[Rect], clip: &Rect) -> Vec<(f64, f64)> {
    let point = |part: &Rect, (across, down): (f64, f64)| {
        (part.x + part.width * across, part.y + part.height * down)
    };
    if lines.len() > 1 {
        let mut shown = lines
            .iter()
            .map(|line| clip.intersect(line))
            .filter(|line| line.width > 1.0 && line.height > 1.0)
            .collect::<Vec<_>>();
        shown.sort_by(|a, b| b.width.total_cmp(&a.width));
        return shown.iter().map(|line| point(line, (0.5, 0.5))).collect();
    }
    let shown = clip.intersect(frame);
    if shown.width <= 1.0 || shown.height <= 1.0 {
        return Vec::new();
    }
    [(0.5, 0.5), (0.2, 0.5), (0.8, 0.5), (0.5, 0.2), (0.5, 0.8)]
        .map(|place| point(&shown, place))
        .to_vec()
}

/// Whether something is no bigger than what a page draws in the place of a box
/// to tick, its words included.
pub(super) fn is_drawing(frame: &Rect) -> bool {
    frame.width <= 240.0 && frame.height <= 80.0
}

/// Points around a box too small to press, where its label may be. A browser
/// that leaves a label out of its tree answers with the box itself there.
pub(super) fn beside(frame: &Rect, clip: &Rect) -> Vec<(f64, f64)> {
    let middle = frame.y + frame.height / 2.0;
    let end = frame.x + frame.width;
    [
        (end + 10.0, middle),
        (end + 24.0, middle),
        (end + 24.0, middle + 10.0),
        (end + 48.0, middle),
        (end + 12.0, middle - 8.0),
        (frame.x - 12.0, middle),
        (frame.x - 32.0, middle),
    ]
    .into_iter()
    .filter(|point| clip.contains(point.0, point.1))
    .collect()
}

/// The answers about one point since the pointer came to rest there.
#[derive(Debug, Default)]
pub(super) struct Readings {
    agreeing: u32,
}
impl Readings {
    /// Notes whether the thing to press was at the point, and says whether
    /// that is certain now: the last two answers agree that it is.
    pub fn take(&mut self, there: bool) -> bool {
        self.agreeing = if there { self.agreeing + 1 } else { 0 };
        self.agreeing >= 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }
    const PAGE: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 800.0,
        height: 600.0,
    };

    #[test]
    fn a_wrapped_link_is_pressed_on_a_line_and_not_between_them() {
        // The link of the report: 167 points at the end of one line and 30 at
        // the start of the next. The middle of the box around both is empty.
        let mut characters = (0..20)
            .map(|at| rect(40.0 + f64::from(at) * 8.0, 154.0, 8.0, 19.0))
            .collect::<Vec<_>>();
        characters.push(rect(0.0, 0.0, 0.0, 0.0));
        characters.extend((0..4).map(|at| rect(8.0 + f64::from(at) * 7.0, 172.0, 7.0, 19.0)));
        let lines = lines(&characters);
        assert_eq!(
            lines,
            [rect(40.0, 154.0, 160.0, 19.0), rect(8.0, 172.0, 28.0, 19.0)]
        );
        let frame = rect(8.0, 154.0, 192.0, 37.0);
        let spots = spots(&frame, &lines, &PAGE);
        assert_eq!(spots, [(120.0, 163.5), (22.0, 181.5)]);
        for (x, y) in spots {
            assert!(lines.iter().any(|line| line.contains(x, y)));
        }
        // A line scrolled out of view is not pressed.
        let half = rect(0.0, 172.0, 800.0, 400.0);
        assert_eq!(super::spots(&frame, &lines, &half)[0], (22.0, 181.5));
    }

    #[test]
    fn anything_else_is_pressed_in_the_middle_of_what_shows() {
        let one = [rect(10.0, 10.0, 90.0, 18.0)];
        assert_eq!(
            spots(&rect(10.0, 10.0, 100.0, 20.0), &one, &PAGE)[0],
            (60.0, 20.0)
        );
        // Half of it is below the edge.
        let low = rect(0.0, 580.0, 100.0, 40.0);
        assert_eq!(spots(&low, &[], &PAGE)[0], (50.0, 590.0));
        assert!(spots(&rect(10.0, 700.0, 100.0, 20.0), &[], &PAGE).is_empty());
        assert!(spots(&rect(10.0, 10.0, 1.0, 1.0), &[], &PAGE).is_empty());
        // Beside a hidden box, inside the page.
        let near = beside(&rect(5.0, 100.0, 1.0, 1.0), &PAGE);
        assert_eq!(near[0], (16.0, 100.5));
        assert!(near.iter().all(|point| PAGE.contains(point.0, point.1)));
    }

    #[test]
    fn a_place_is_certain_after_two_answers_that_agree() {
        let certain = |answers: &[bool]| {
            let mut readings = Readings::default();
            answers
                .iter()
                .map(|there| readings.take(*there))
                .collect::<Vec<_>>()
        };
        // One right answer was enough before, and it could be an old one.
        assert_eq!(certain(&[true, true]), [false, true]);
        // The page shifted as the pointer arrived.
        assert_eq!(certain(&[true, false, false]), [false; 3]);
        assert_eq!(
            certain(&[false, true, false, true, true]),
            [false, false, false, false, true]
        );
    }
}
