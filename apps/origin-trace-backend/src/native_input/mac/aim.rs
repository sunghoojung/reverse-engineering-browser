//! Getting the pointer onto what is to be clicked: into view, on a place of it
//! that shows, and certain of that at the last moment. Whatever else is there,
//! an overlay, a dialog, a window of another app, is named and never clicked.
use super::input::{Control, Scene, Seen, frame_of};
use super::*;
use crate::browser_page::ref_name;
use crate::native_input::aim::{Readings, beside, lines, spots};

/// How long a page may go on moving something before a click gives up on it.
const MOVING: Duration = Duration::from_secs(10);
/// How long the pointer lies on a place before the browser is asked what is
/// there: a page that shifts under an arriving pointer does so by then.
const ARRIVAL: Duration = Duration::from_millis(140);
/// How long something else may be at a place of a control that does not move.
const PATIENCE: Duration = Duration::from_millis(700);
/// How long an element has to come into view, from when it last moved. While a
/// long page scrolls smoothly the browser can keep the old place for over a
/// second.
const START: Duration = Duration::from_millis(3000);
/// The browser reports a place that changes every half second.
const REST: Duration = Duration::from_millis(650);
/// Characters of a text whose lines are looked for.
const CHARACTERS: CFIndex = 300;
const TEXTS: usize = 40;

/// What is to be clicked, and how to find it again when the page makes it anew.
pub(super) struct Mark {
    pub node: Ax,
    /// The point that was asked for, which is kept as it is.
    point: Option<(f64, f64)>,
    again: Again,
    /// What stands for a box that is hidden.
    label: Option<Label>,
    redrawn: bool,
    /// A box too small to see, with no label that the browser tells of.
    pub unseen: bool,
}

enum Again {
    /// A point of the page, and what an answer calls it.
    Never(&'static str),
    Ref(u64),
    Named(Target),
}

struct Label {
    parts: Vec<Ax>,
    places: Vec<(f64, f64)>,
}

impl Mark {
    /// A point of `page`, called `what` in an answer.
    pub fn point(page: &Ax, point: (f64, f64), what: &'static str) -> Self {
        Self {
            point: Some(point),
            ..Self::new(page.retain(), Again::Never(what))
        }
    }
    pub fn named(node: Ax, target: Target) -> Self {
        Self::new(node, Again::Named(target))
    }
    fn new(node: Ax, again: Again) -> Self {
        Self {
            node,
            point: None,
            again,
            label: None,
            redrawn: false,
            unseen: false,
        }
    }
    /// Whether what was found at a place is this, or a part of it.
    fn holds(&self, found: &Ax) -> bool {
        found.within(&self.node)
            || self
                .label
                .iter()
                .flat_map(|label| &label.parts)
                .any(|part| found.within(part))
    }
    pub fn it(&self) -> String {
        match self.again {
            Again::Ref(number) => ref_name(number),
            Again::Named(_) => "that control".to_owned(),
            Again::Never(what) => what.to_owned(),
        }
    }
    /// How many milliseconds the button is held on it. A control made anew
    /// between the press and the release gets no click, so one that the page
    /// keeps making anew is clicked faster.
    pub fn held(&self) -> u64 {
        if self.redrawn { 25 } else { 70 }
    }
    /// What the caller should know of how it was reached.
    pub fn note(&self) -> Option<&'static str> {
        if self.unseen {
            Some(
                "The control itself is hidden, and the browser does not say where its label is, so it was changed with the Space key instead of a click.",
            )
        } else if self.label.is_some() {
            Some("The control itself is hidden, so its label was used.")
        } else if self.redrawn {
            Some(
                "The page had made this control anew, so the one that took its place was used: it has the same role and name, and stands where the other one did.",
            )
        } else {
            None
        }
    }
}

/// How a look at one place ended.
enum Rest {
    On,
    /// The control is elsewhere now.
    Moved,
    /// The page has dropped the control, usually for a new one.
    Gone,
    Off(Option<Ax>),
}

/// How an element that was scrolled into view ended up.
enum View {
    Shown,
    /// It lies still, and not where it can be seen.
    Hidden,
    Moving,
    Gone,
}

/// What is at a point now. The browser answers with what it found the last time
/// and only then looks, so it is asked twice.
fn found_at(point: (f64, f64)) -> Option<Ax> {
    let _ = hit(point);
    sleep(Duration::from_millis(30));
    hit(point)
}

/// The lines of a link or a text that wraps, or none for anything on one line.
fn text_lines(node: &Ax) -> Vec<Rect> {
    if !matches!(
        node.role().as_deref(),
        Some("AXLink" | "AXStaticText" | "AXHeading")
    ) {
        return Vec::new();
    }
    let frame = frame_of(node);
    let mut characters = Vec::new();
    for text in texts_in(node) {
        let length = text
            .value_text()
            .map_or(0, |text| text.encode_utf16().count());
        for location in 0..(length as CFIndex).min(CHARACTERS) {
            let Some(place) = text.bounds(CFRange {
                location,
                length: 1,
            }) else {
                break;
            };
            // Most texts are on one line, which the first character says.
            if characters.is_empty() && place.height > 0.0 && frame.height < place.height * 1.6 {
                return Vec::new();
            }
            characters.push(place);
        }
    }
    lines(&characters)
}

/// The static texts at and under a node, in order.
pub(super) fn texts_in(node: &Ax) -> Vec<Ax> {
    let mut stack = vec![node.retain()];
    let mut texts = Vec::new();
    let mut seen = 0;
    while let Some(node) = stack.pop() {
        seen += 1;
        if seen > TEXTS * 4 || texts.len() == TEXTS {
            break;
        }
        match node.role().as_deref() {
            Some("AXStaticText") => texts.push(node),
            Some("AXWebArea") => {}
            _ => {
                let mut children = node.children();
                children.reverse();
                stack.extend(children);
            }
        }
    }
    texts
}

/// How many boxes to tick a node holds, itself included, up to two.
fn boxes_in(node: &Ax) -> usize {
    let mut stack = vec![node.retain()];
    let (mut boxes, mut seen) = (0, 0);
    while let Some(node) = stack.pop() {
        seen += 1;
        if seen > TEXTS * 4 || boxes > 1 {
            return boxes.max(2);
        }
        match node.role().as_deref() {
            Some("AXCheckBox" | "AXRadioButton") => boxes += 1,
            _ => stack.extend(node.children()),
        }
    }
    boxes
}

/// Whether a control is a box to tick, which pages often hide behind a drawing
/// of their own.
fn is_box(node: &Ax) -> bool {
    matches!(node.role().as_deref(), Some("AXCheckBox" | "AXRadioButton"))
}

/// The texts near a hidden box that are part of its name, which makes them its
/// label: in the smallest group that holds no other box, or right beside it in
/// one that does.
fn label_texts(node: &Ax) -> Vec<Ax> {
    let name = clean_name(&node.name());
    let own = |texts: Vec<Ax>| {
        texts
            .into_iter()
            .filter(|text| {
                let text = clean_name(&text.value_text().unwrap_or_default());
                !text.is_empty() && name.contains(&text)
            })
            .collect::<Vec<_>>()
    };
    let mut inner = node.retain();
    for _ in 0..4 {
        let Some(group) = inner
            .element("AXParent")
            .filter(|group| group.role().as_deref() != Some("AXWebArea"))
        else {
            break;
        };
        if boxes_in(&group) > 1 {
            let children = group.children();
            let Some(at) = children.iter().position(|child| child.same(&inner)) else {
                break;
            };
            let near = |child: &&Ax| boxes_in(child) == 0;
            let after = children[at + 1..].iter().take_while(near);
            let before = children[..at].iter().rev().take_while(near);
            for child in after.chain(before) {
                let texts = own(texts_in(child));
                if !texts.is_empty() {
                    return texts;
                }
            }
            break;
        }
        let texts = own(texts_in(&group));
        if !texts.is_empty() {
            return texts;
        }
        inner = group;
    }
    Vec::new()
}

impl Scene {
    /// Looks for a control the page has dropped among those it made since.
    fn find_again(&self, mark: &mut Mark, until: Instant) -> Result<()> {
        mark.node = match &mark.again {
            Again::Ref(number) => super::snapshot::again(self.pid, *number, &self.page, until)?,
            Again::Named(target) => {
                let (listing, mut nodes) = controls(&self.page, until)?;
                let index = resolve(&listing, target)?.1.unwrap_or_default();
                nodes.swap_remove(index)
            }
            Again::Never(_) => return Err(lost("The page was replaced by another one.")),
        };
        mark.redrawn = true;
        mark.label = None;
        Ok(())
    }

    /// Scrolls an element into view and follows it for as long as it moves,
    /// until it has lain still for a moment.
    fn show(&self, node: &Ax, limit: Instant) -> Result<View> {
        let viewport = self.viewport()?;
        let Some(mut last) = node.frame() else {
            return Ok(View::Gone);
        };
        let _ = node.perform("AXScrollToVisible");
        let mut moved = Instant::now();
        loop {
            sleep(left(limit, Duration::from_millis(100)));
            let Some(now) = node.frame() else {
                return Ok(View::Gone);
            };
            if now != last {
                last = now;
                moved = Instant::now();
            }
            let still = moved.elapsed();
            if viewport.shows(&last) && still >= REST {
                return Ok(View::Shown);
            }
            if still >= START {
                return Ok(View::Hidden);
            }
            if Instant::now() >= limit {
                return Ok(View::Moving);
            }
        }
    }

    /// Brings what is to be clicked into view. A box that is hidden never comes
    /// into view, and its label is looked for later.
    fn bring(&self, mark: &mut Mark, limit: Instant, until: Instant) -> Result<()> {
        loop {
            let viewport = self.viewport()?;
            let shown = match mark.node.frame() {
                None => {
                    self.find_again(mark, until)?;
                    continue;
                }
                Some(frame) => {
                    let (x, y) = center(&frame);
                    viewport.shows(&frame) || is_box(&mark.node) && viewport.contains(x, y)
                }
            };
            if shown {
                return Ok(());
            }
            match self.show(&mark.node, limit)? {
                View::Shown => return Ok(()),
                View::Hidden if is_box(&mark.node) => return Ok(()),
                View::Hidden => {
                    return Err(lost(format!(
                        "{} is not inside the page viewport and could not be scrolled into view.",
                        mark.it()
                    )));
                }
                View::Gone if Instant::now() < limit => {}
                View::Gone | View::Moving => return Err(self.restless(mark, until)),
            }
        }
    }

    /// Brings what the pointer is to go to into view, before it moves.
    pub(super) fn reach(&self, mark: &mut Mark, until: Instant) -> Result<()> {
        if mark.point.is_some() {
            return Ok(());
        }
        self.bring(mark, until.min(Instant::now() + MOVING), until)
    }

    /// Why something that does not stay in one place was not clicked.
    fn restless(&self, mark: &Mark, until: Instant) -> Error {
        if Instant::now() >= until {
            return out_of_time("");
        }
        lost(if mark.redrawn {
            format!(
                "The page keeps making {} anew, faster than it can be clicked. Wait until the page is done, then take a new snapshot.",
                mark.it()
            )
        } else {
            format!(
                "The page kept moving {} for {} seconds. Wait until it lies still, then try again.",
                mark.it(),
                MOVING.as_secs()
            )
        })
    }

    /// The places to press, the best one first.
    fn places(&self, mark: &Mark, viewport: &Rect) -> Vec<(f64, f64)> {
        match (&mark.point, &mark.label) {
            (Some(point), _) => vec![*point],
            (_, Some(label)) => label.places.clone(),
            _ => spots(&frame_of(&mark.node), &text_lines(&mark.node), viewport),
        }
    }

    /// Finds what to press for a box that cannot be pressed itself: the text of
    /// its label, a point where the browser answers with the box, or the small
    /// drawing around it.
    fn use_label(&self, mark: &mut Mark, viewport: &Rect, limit: Instant) -> Result<bool> {
        if !is_box(&mark.node) {
            return Ok(false);
        }
        let mut label = Label {
            parts: Vec::new(),
            places: Vec::new(),
        };
        let texts = label_texts(&mark.node);
        if let Some(first) = texts.first()
            && !texts.iter().any(|text| viewport.shows(&frame_of(text)))
        {
            self.show(first, limit)?;
        }
        for text in texts {
            label
                .places
                .extend(spots(&frame_of(&text), &text_lines(&text), viewport).first());
            // The browser can answer with the label around the text.
            label.parts.extend(
                text.element("AXParent")
                    .filter(|group| boxes_in(group) < 2 && frame_of(group).height < 200.0),
            );
            label.parts.push(text);
        }
        if label.places.is_empty() {
            label.places.extend(
                beside(&frame_of(&mark.node), viewport)
                    .into_iter()
                    .find(|point| found_at(*point).is_some_and(|found| found.same(&mark.node))),
            );
        }
        if label.places.is_empty()
            && let Some(group) = mark.node.element("AXParent")
            && let frame = frame_of(&group)
            && frame.width <= 240.0
            && frame.height <= 80.0
            && boxes_in(&group) < 2
        {
            label.places.extend(spots(&frame, &[], viewport).first());
            label.parts.push(group);
        }
        let found = !label.places.is_empty();
        mark.label = Some(label);
        Ok(found)
    }

    /// Looks at a place until two answers agree that `mark` is there.
    fn rest_on(&self, mark: &Mark, point: (f64, f64), limit: Instant) -> Rest {
        let placed = mark.node.frame();
        let deadline = limit.min(Instant::now() + PATIENCE);
        let mut readings = Readings::default();
        loop {
            let found = found_at(point);
            let there = focused_app(self.pid)
                && found
                    .as_ref()
                    .is_some_and(|found| found.pid() == Some(self.pid) && mark.holds(found));
            if readings.take(there) {
                return Rest::On;
            }
            if !there {
                match mark.node.frame() {
                    None => return Rest::Gone,
                    now if now != placed => return Rest::Moved,
                    _ if Instant::now() >= deadline => return Rest::Off(found),
                    _ => {}
                }
            }
            sleep(Duration::from_millis(60));
        }
    }

    /// Brings the pointer onto `mark` and answers with where it is, once it is
    /// certain that a click there reaches it.
    pub(super) fn aim(&mut self, mark: &mut Mark, until: Instant) -> Result<(f64, f64)> {
        let limit = until.min(Instant::now() + MOVING);
        if mark.point.is_none() {
            self.bring(mark, limit, until)?;
        }
        let mut given_up = 0;
        let mut instead = None;
        loop {
            if Instant::now() >= limit {
                return Err(self.restless(mark, until));
            }
            let viewport = self.viewport()?;
            let Some(point) = self.places(mark, &viewport).get(given_up).copied() else {
                // The page moved it out of view again.
                if mark.point.is_none()
                    && mark.label.is_none()
                    && !is_box(&mark.node)
                    && mark
                        .node
                        .frame()
                        .is_none_or(|frame| !viewport.shows(&frame))
                {
                    self.bring(mark, limit, until)?;
                    given_up = 0;
                    continue;
                }
                if mark.label.is_none() && self.use_label(mark, &viewport, limit)? {
                    given_up = 0;
                    continue;
                }
                let frame = frame_of(&mark.node);
                mark.unseen = is_box(&mark.node)
                    && mark
                        .label
                        .as_ref()
                        .is_none_or(|label| label.places.is_empty())
                    && (frame.width <= 2.0 || frame.height <= 2.0);
                return Err(self.covered(mark, instead.as_ref()));
            };
            let from = pointer();
            if (from.0 - point.0).abs() >= 1.0 || (from.1 - point.1).abs() >= 1.0 {
                self.hands.move_to(from, point);
                sleep(left(limit, ARRIVAL));
            }
            match self.rest_on(mark, point, limit) {
                Rest::On => return Ok(point),
                Rest::Moved => given_up = 0,
                Rest::Gone => {
                    self.find_again(mark, until)?;
                    given_up = 0;
                }
                Rest::Off(found) => {
                    instead = found;
                    given_up += 1;
                }
            }
        }
    }

    /// Why a click was not sent, from what is at its place instead.
    fn covered(&self, mark: &Mark, instead: Option<&Ax>) -> Error {
        if !focused_app(self.pid) {
            return lost(
                "Another app came to the front. Ask the researcher to leave the capture browser in front, then try again.",
            );
        }
        let Some(found) = instead else {
            return lost(if is_box(&mark.node) {
                format!(
                    "{} is a hidden box, and no label of it that shows was found. Click the control before it, press Tab to reach it and Space to change it.",
                    mark.it()
                )
            } else {
                format!(
                    "The browser did not say what is at {}. Try again.",
                    mark.it()
                )
            });
        };
        if found.pid() != Some(self.pid) {
            return lost(format!(
                "A window of another app covers {}. A screenshot does not show that window. Ask the researcher to move it away, or work on a part of the page it does not cover.",
                mark.it()
            ));
        }
        if !found.within(&self.page) {
            return lost(format!(
                "A box or a bar of the browser's own covers {}.",
                mark.it()
            ));
        }
        let mut by = String::new();
        if let Some(number) = super::snapshot::ref_of(self.pid, found) {
            by = format!(" ({})", ref_name(number));
        } else if let Some(control) = Control::around(found) {
            by = format!(" (a control with the role {})", control.role);
        }
        lost(format!(
            "Another part of the page{by} covers {}. Close what covers it or scroll it away, then try again. A new snapshot or a screenshot shows what is there.",
            mark.it()
        ))
    }

    /// Scrolls the element a ref names into view, and answers whether it shows
    /// and lies still, or why not.
    pub(super) fn reveal(&self, number: u64, until: Instant) -> Result<Seen> {
        let mut mark = self.marked(number, until)?;
        if mark.node.perform("AXScrollToVisible") == AX_ACTION_UNSUPPORTED {
            return Err(lost(
                "The browser does not scroll that element into view. Scroll by dx and dy instead.",
            ));
        }
        let limit = until.min(Instant::now() + MOVING);
        loop {
            match self.show(&mark.node, limit)? {
                View::Shown => return Ok(Ok(())),
                View::Hidden => {
                    return Ok(Err(
                        "The element's center is still outside the viewport.".into()
                    ));
                }
                View::Gone if Instant::now() < limit => self.find_again(&mut mark, until)?,
                View::Gone | View::Moving => {
                    return Ok(Err(format!(
                        "The page was still moving after {} seconds.",
                        MOVING.as_secs()
                    )));
                }
            }
        }
    }

    /// The element a ref names, or the one that took its place when the page
    /// has made it anew.
    pub(super) fn marked(&self, number: u64, until: Instant) -> Result<Mark> {
        let node = super::snapshot::element(self.pid, number)?;
        let alive = node.lives();
        if alive && !node.within(&self.page) {
            return Err(super::snapshot::stale(number));
        }
        let mut mark = Mark::new(node, Again::Ref(number));
        if !alive {
            self.find_again(&mut mark, until)?;
        }
        Ok(mark)
    }
}
