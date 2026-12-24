//! Getting the pointer onto what is to be clicked: into view, on a place of it
//! that shows, and certain of that at the last moment. Whatever else is there,
//! an overlay, a dialog, a window of another app, is named and never clicked.
use super::label::{self, is_box};
use super::*;
use crate::browser_page::ref_name;
use crate::native_input::aim::{Readings, beside, is_drawing, lines, spots};

/// How long a page may go on moving something before a click gives up on it.
const MOVING: Duration = Duration::from_secs(10);
/// How long the pointer lies on a place before the browser is asked what is
/// there: a page that shifts under an arriving pointer does so by then.
const ARRIVAL: Duration = Duration::from_millis(140);
/// How long the browser has to look at a place, once it was asked about it.
const ASKED_TWICE: Duration = Duration::from_millis(30);
/// How long something else may be at a place of a control that does not move.
const PATIENCE: Duration = Duration::from_millis(700);
/// How long an element has to come into view, from when it last moved. While a
/// long page scrolls smoothly the browser can keep the old place for over a
/// second.
const START: Duration = Duration::from_millis(3000);
/// The browser reports a place that changes every half second.
const REST: Duration = Duration::from_millis(650);
/// Characters of a text whose lines are looked for.
const CHARACTERS: usize = 300;
const TEXTS: usize = 40;

/// What is to be clicked, and how to find it again when the page makes it anew.
pub(super) struct Mark<N> {
    pub node: N,
    /// The point that was asked for, which is kept as it is.
    pub point: Option<(f64, f64)>,
    pub again: Again,
    /// What a ref stood for in the snapshot.
    pub kept: Option<Kept<N>>,
    /// Where it was the last time it was looked at.
    seen: Option<Rect>,
    /// What stands for a box that is hidden.
    label: Option<Label<N>>,
    redrawn: bool,
    /// A box that is hidden, with no label that the browser tells of.
    pub unseen: bool,
}

pub(super) enum Again {
    /// A point of the page, and what an answer calls it.
    Never(&'static str),
    Ref(u64),
    Named(Target),
}

struct Label<N> {
    parts: Vec<N>,
    places: Vec<(f64, f64)>,
    /// Nothing says that this is the label: it is only the area around the box.
    around: bool,
}

impl<N: Live> Mark<N> {
    /// A point of `page`, called `what` in an answer.
    pub fn point(page: &N, point: (f64, f64), what: &'static str) -> Self {
        Self {
            point: Some(point),
            ..Self::new(page.clone_handle(), Again::Never(what))
        }
    }
    pub fn named(node: N, target: Target) -> Self {
        Self::new(node, Again::Named(target))
    }
    fn new(node: N, again: Again) -> Self {
        Self {
            node,
            point: None,
            again,
            kept: None,
            seen: None,
            label: None,
            redrawn: false,
            unseen: false,
        }
    }
    /// Whether what was found at a place is this, or a part of it. A control can
    /// hold another one, as a card that is a link has a button in it, and so can
    /// what stands for a hidden box: a click there is for that other one.
    fn holds(&self, found: &N) -> bool {
        if self.is_whole() && found.within(&self.node) {
            return true;
        }
        std::iter::once(&self.node)
            .chain(self.label.iter().flat_map(|label| &label.parts))
            .any(|part| label::stands_for(found, part))
    }
    /// Whether anything inside counts as this: a point of the page, a text or a
    /// frame.
    fn is_whole(&self) -> bool {
        self.point.is_some()
            || self
                .kept
                .as_ref()
                .is_some_and(|kept| !kept.was.kind.actionable())
    }
    /// The control inside this one that takes a click on `found`.
    fn inner(&self, found: &N) -> Option<N> {
        match label::reach(found, &self.node) {
            label::Reach::Inner(inner) if !self.is_whole() => Some(inner),
            _ => None,
        }
    }
    pub fn number(&self) -> Option<u64> {
        match self.again {
            Again::Ref(number) => Some(number),
            _ => None,
        }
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
                "The control itself is hidden, and the browser does not say for certain where its label is, so it was changed with the Space key instead of a click.",
            )
        } else if let Some(label) = &self.label {
            Some(if label.around {
                "The control itself is hidden, it does not take the keyboard focus, and the browser does not say for certain where its label is, so the area around it was pressed."
            } else {
                "The control itself is hidden, so its label was used."
            })
        } else if !self.redrawn {
            None
        } else if matches!(self.again, Again::Ref(_)) {
            Some(
                "The page had made this control anew, so the one that took its place was used: it reads the same, and stands in the same place among the same things.",
            )
        } else {
            Some(
                "The page had made this control anew, so the one that matches the role and name now was used.",
            )
        }
    }
}

/// How the last look at a place ended.
pub(super) enum Last {
    On,
    Off,
    /// The page has dropped the control, or it is not the one named any more.
    Gone,
}

/// How a look at one place ended.
enum Rest<N> {
    /// This was found there, which is what was looked for or a part of it.
    On(N),
    /// The control is elsewhere now.
    Moved,
    /// The page has dropped the control, usually for a new one.
    Gone,
    Off(Option<N>),
}

/// How an element that was scrolled into view ended up.
enum View {
    Shown,
    /// It lies still, and not where it can be seen.
    Hidden,
    Moving,
    /// The page has dropped it. It was last seen here.
    Gone(Option<Rect>),
}

/// The lines of a link or a text that wraps, or none for anything on one line.
fn text_lines<N: Live>(node: &N) -> Vec<Rect> {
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
        for at in 0..length.min(CHARACTERS) {
            let Some(place) = text.character(at) else {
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
pub(super) fn texts_in<N: Live>(node: &N) -> Vec<N> {
    walk_texts(node, |_| true)
}

/// The same, without what is under a node that `enters` refuses.
pub(super) fn walk_texts<N: Live>(node: &N, enters: impl Fn(&N) -> bool) -> Vec<N> {
    let mut stack = vec![node.clone_handle()];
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
            _ if !enters(&node) => {}
            _ => {
                let mut children = node.children();
                children.reverse();
                stack.extend(children);
            }
        }
    }
    texts
}

impl<D: Desk> Scene<D> {
    /// What is at a point now. The browser answers with what it found the last
    /// time and only then looks, so it is asked twice.
    fn found_at(&self, point: (f64, f64)) -> Option<D::Node> {
        let _ = self.desk.hit(point);
        self.desk.sleep(ASKED_TWICE);
        self.desk.hit(point)
    }

    /// Looks for a control the page has dropped among those it made since.
    pub(super) fn find_again(&self, mark: &mut Mark<D::Node>, until: Instant) -> Result<()> {
        let node = match &mark.again {
            Again::Ref(number) => {
                let kept = self.desk.again(*number, &self.page, mark.seen, until)?;
                let node = kept.node.clone_handle();
                mark.kept = Some(kept);
                node
            }
            Again::Named(target) => {
                let (listing, mut nodes) = self.controls(until)?;
                let index = resolve(&listing, target)?.1.unwrap_or_default();
                nodes.swap_remove(index)
            }
            Again::Never(_) => return Err(lost("The page was replaced by another one.")),
        };
        // What stood beside it can have been made anew alone.
        mark.redrawn |= !node.same(&mark.node);
        mark.node = node;
        mark.label = None;
        Ok(())
    }

    /// Scrolls an element into view and follows it for as long as it moves,
    /// until it has lain still for a moment.
    fn show(&self, node: &D::Node, limit: Instant) -> Result<View> {
        let viewport = self.viewport()?;
        let Some(mut last) = node.frame() else {
            return Ok(View::Gone(None));
        };
        let _ = node.reveal();
        let mut moved = self.desk.now();
        loop {
            self.desk
                .sleep(self.left(limit, Duration::from_millis(100)));
            let Some(frame) = node.frame() else {
                return Ok(View::Gone(Some(last)));
            };
            if frame != last {
                last = frame;
                moved = self.desk.now();
            }
            let now = self.desk.now();
            let still = now.saturating_duration_since(moved);
            if viewport.shows(&last) && still >= REST {
                return Ok(View::Shown);
            }
            if still >= START {
                return Ok(View::Hidden);
            }
            if now >= limit {
                return Ok(View::Moving);
            }
        }
    }

    /// Brings what is to be clicked into view. A box that is hidden never comes
    /// into view, and its label is looked for later.
    fn bring(&self, mark: &mut Mark<D::Node>, limit: Instant, until: Instant) -> Result<()> {
        loop {
            let viewport = self.viewport()?;
            let shown = match mark.node.frame() {
                None => {
                    self.find_again(mark, until)?;
                    continue;
                }
                Some(frame) => {
                    mark.seen = Some(frame);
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
                View::Gone(last) if self.desk.now() < limit => mark.seen = last.or(mark.seen),
                View::Gone(_) | View::Moving => return Err(self.restless(mark, until)),
            }
        }
    }

    /// Brings what the pointer is to go to into view, before it moves.
    pub(super) fn reach(&self, mark: &mut Mark<D::Node>, until: Instant) -> Result<()> {
        if mark.point.is_some() {
            return Ok(());
        }
        self.bring(mark, until.min(self.desk.now() + MOVING), until)
    }

    /// Why something that does not stay in one place was not clicked.
    fn restless(&self, mark: &Mark<D::Node>, until: Instant) -> Error {
        if self.desk.now() >= until {
            return out_of_time("");
        }
        lost(if mark.redrawn {
            format!(
                "The page keeps making {} anew, faster than it can be clicked. Wait until the page is done, then take a new snapshot.",
                mark.it()
            )
        } else {
            format!(
                "The page kept moving {} or what lies over it for {} seconds. Wait until it lies still, then try again.",
                mark.it(),
                MOVING.as_secs()
            )
        })
    }

    /// The places to press, the best one first.
    fn places(&self, mark: &Mark<D::Node>, viewport: &Rect) -> Vec<(f64, f64)> {
        match (&mark.point, &mark.label) {
            (Some(point), _) => vec![*point],
            (_, Some(label)) => label.places.clone(),
            _ => spots(&frame_of(&mark.node), &text_lines(&mark.node), viewport),
        }
    }

    /// Finds what to press for a box that cannot be pressed itself: the text of
    /// its label, or a point where the browser answers with the box.
    fn use_label(&self, mark: &mut Mark<D::Node>, viewport: &Rect, limit: Instant) -> Result<bool> {
        if !is_box(&mark.node) {
            return Ok(false);
        }
        let mut label = Label {
            parts: Vec::new(),
            places: Vec::new(),
            around: false,
        };
        let texts = label::words(&mark.node);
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
                text.parent()
                    .filter(|group| label::holds_one_box(group) && label::is_row(group)),
            );
            label.parts.push(text);
        }
        if label.places.is_empty() {
            label
                .places
                .extend(
                    beside(&frame_of(&mark.node), viewport)
                        .into_iter()
                        .find(|point| {
                            self.found_at(*point)
                                .is_some_and(|found| found.same(&mark.node))
                        }),
                );
        }
        let found = !label.places.is_empty();
        mark.label = Some(label);
        Ok(found)
    }

    /// Takes the small area around a hidden box for what the page draws in its
    /// place, when nothing else is left to change it.
    pub(super) fn use_surroundings(&self, mark: &mut Mark<D::Node>) -> Result<bool> {
        let Some(group) = mark.node.parent().filter(|group| {
            is_drawing(&frame_of(group)) && !is_control(group) && label::holds_one_box(group)
        }) else {
            return Ok(false);
        };
        mark.unseen = false;
        mark.label = Some(Label {
            places: spots(&frame_of(&group), &[], &self.viewport()?),
            parts: vec![group],
            around: true,
        });
        Ok(true)
    }

    /// Refuses a hidden box under something that lies over the page there, as a
    /// control that shows is refused. The label or the drawing of a box, or what
    /// is around it, lies there as well.
    pub(super) fn refuse_buried(&self, mark: &Mark<D::Node>) -> Result<()> {
        let place = center(&frame_of(&mark.node));
        if !self.viewport()?.contains(place.0, place.1) {
            return Ok(());
        }
        let Some(found) = self.found_at(place) else {
            return Ok(());
        };
        // The largest thing it is in that the box is not in: a text of an
        // overlay is as small as a drawing.
        let up = |from: &D::Node| std::iter::successors(Some(from.clone_handle()), Live::parent);
        let around = up(&mark.node).take(96).collect::<Vec<_>>();
        let lies_there = up(&found)
            .take(96)
            .take_while(|node| !around.iter().any(|own| own.same(node)))
            .last();
        let belongs = self.desk.owns(&found)
            && (lies_there.is_none_or(|node| is_drawing(&frame_of(&node)))
                || found.within(&label::own_group(&mark.node)));
        if belongs {
            Ok(())
        } else {
            Err(self.covered(mark, Some(&found)))
        }
    }

    /// Looks at a place until two answers agree that `mark` is there, or that a
    /// control inside it is, for at most `patience`.
    fn rest_on(
        &self,
        mark: &Mark<D::Node>,
        point: (f64, f64),
        patience: Duration,
        limit: Instant,
    ) -> Rest<D::Node> {
        let placed = mark.node.frame();
        let deadline = limit.min(self.desk.now() + patience);
        let mut readings = Readings::default();
        let mut inside = Readings::default();
        loop {
            let found = self.found_at(point);
            let there = self.desk.in_front()
                && found
                    .as_ref()
                    .is_some_and(|found| self.desk.owns(found) && mark.holds(found));
            if readings.take(there)
                && let Some(found) = found
            {
                return Rest::On(found);
            }
            if !there {
                let inner = found
                    .as_ref()
                    .is_some_and(|found| self.desk.owns(found) && mark.inner(found).is_some());
                let taken = inside.take(inner);
                match mark.node.frame() {
                    None => return Rest::Gone,
                    now if now != placed => return Rest::Moved,
                    _ if taken || self.desk.now() >= deadline => return Rest::Off(found),
                    _ => {}
                }
            }
            self.desk.sleep(Duration::from_millis(60));
        }
    }

    /// Brings the pointer onto `mark` and answers with where it is and what
    /// lies under it there, once a click there is known to reach `mark`.
    pub(super) fn aim(
        &mut self,
        mark: &mut Mark<D::Node>,
        until: Instant,
    ) -> Result<((f64, f64), D::Node)> {
        let limit = until.min(self.desk.now() + MOVING);
        if mark.point.is_none() {
            self.bring(mark, limit, until)?;
        }
        let mut given_up = 0;
        let mut instead = None;
        loop {
            if self.desk.now() >= limit {
                return Err(self.restless(mark, until));
            }
            let viewport = self.viewport()?;
            mark.seen = mark.node.frame().or(mark.seen);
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
                let no_label = |label: &Label<_>| label.places.is_empty();
                // The page can also leave it larger, under its own drawing.
                let is_drawn_over = || {
                    let own = label::own_group(&mark.node);
                    instead
                        .as_ref()
                        .is_some_and(|found: &D::Node| found.within(&own))
                };
                mark.unseen = is_box(&mark.node)
                    && mark.label.as_ref().is_none_or(no_label)
                    && (frame.width <= 2.0 || frame.height <= 2.0 || is_drawn_over());
                return Err(self.covered(mark, instead.as_ref()));
            };
            let from = self.desk.pointer();
            if (from.0 - point.0).abs() >= 1.0 || (from.1 - point.1).abs() >= 1.0 {
                self.hands.move_to(from, point);
                self.desk.sleep(self.left(limit, ARRIVAL));
            }
            // What still lies there after the first place will not go soon.
            let patience = if given_up == 0 {
                PATIENCE
            } else {
                PATIENCE / 2
            };
            match self.rest_on(mark, point, patience, limit) {
                Rest::On(found) => return Ok((point, found)),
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

    /// Whether what `known` names, or another part of `mark`, still lies at a
    /// point. When this answers with `On`, the last question to the browser was
    /// what lies there, so the event has to come next. `named` asks right before
    /// that whether the control still is the one that was named, which the first
    /// click of two can change. The first hit test makes the browser read the page
    /// again: without one, what it answers can be 150 ms old.
    pub(super) fn still_on(
        &self,
        mark: &Mark<D::Node>,
        point: (f64, f64),
        known: &mut D::Node,
        named: bool,
    ) -> Result<Last> {
        for _ in 0..4 {
            let _ = self.desk.hit(point);
            self.desk.sleep(ASKED_TWICE);
            if named && !(self.is_told_apart(mark)? && self.is_itself(mark, false)?) {
                return Ok(Last::Gone);
            }
            let Some(found) = self.desk.hit(point) else {
                return Ok(Last::Off);
            };
            if found.same(known) {
                return Ok(Last::On);
            }
            if !(self.desk.owns(&found) && mark.holds(&found)) {
                return Ok(Last::Off);
            }
            *known = found;
        }
        Ok(Last::Off)
    }

    /// Brings the pointer onto `mark` for an event that is sent next: `read` is
    /// what the answer has to compare with, and is read before the last look
    /// for a dialog and at what lies under the pointer. `follows` says that it is
    /// read from what lies there, and has to be read again when that is another
    /// element by then.
    pub(super) fn ready_on<T>(
        &mut self,
        mark: &mut Mark<D::Node>,
        until: Instant,
        follows: bool,
        read: impl Fn(&Self, &Mark<D::Node>, &D::Node) -> Result<T>,
    ) -> Result<((f64, f64), D::Node, T)> {
        let limit = until.min(self.desk.now() + MOVING);
        loop {
            let (point, mut found) = self.aim(mark, until)?;
            for _ in 0..4 {
                let from = found.clone_handle();
                let before = read(self, mark, &found)?;
                self.refuse_under_dialog()?;
                match self.still_on(mark, point, &mut found, true)? {
                    Last::On if !follows || found.same(&from) => {
                        return Ok((point, found, before));
                    }
                    Last::On => {}
                    Last::Off => break,
                    Last::Gone => {
                        self.find_again(mark, until)?;
                        break;
                    }
                }
            }
            if self.desk.now() >= limit {
                return Err(self.restless(mark, until));
            }
        }
    }

    fn in_another_page(&self, found: &D::Node) -> bool {
        std::iter::successors(Some(found.clone_handle()), Live::parent)
            .take(96)
            .any(|node| node.role().as_deref() == Some("AXWebArea") && !node.same(&self.page))
    }

    /// Why a click was not sent, from what is at its place instead.
    fn covered(&self, mark: &Mark<D::Node>, instead: Option<&D::Node>) -> Error {
        if !self.desk.in_front() {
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
        if !self.desk.owns(found) {
            return lost(format!(
                "A window of another app covers {}. A screenshot does not show that window. Ask the researcher to move it away, or work on a part of the page it does not cover.",
                mark.it()
            ));
        }
        if !found.within(&self.page) {
            return lost(if self.in_another_page(found) {
                format!(
                    "Another window of the browser covers {}, such as a popup that this page opened. switch_tab with an index of get_browser_tabs goes to it, and close_tab closes it.",
                    mark.it()
                )
            } else {
                format!("A box or a bar of the browser's own covers {}.", mark.it())
            });
        }
        if let Some(inner) = mark.inner(found) {
            return self.taken_inside(mark, &inner);
        }
        let mut by = String::new();
        if let Some(number) = self.desk.ref_of(found) {
            by = format!(" ({})", ref_name(number));
        } else if let Some(control) = Control::around(found) {
            by = format!(" (a control with the role {})", control.role);
        }
        lost(format!(
            "Another part of the page{by} covers {}. Close what covers it or scroll it away, then try again. A new snapshot or a screenshot shows what is there.",
            mark.it()
        ))
    }

    /// Why a click on a control that holds another one was not sent.
    fn taken_inside(&self, mark: &Mark<D::Node>, inner: &D::Node) -> Error {
        let role = role_of(inner).unwrap_or("control");
        // The ref can be one of what is around it.
        let number = self
            .desk
            .ref_of(inner)
            .filter(|number| {
                let kept = self.desk.kept(*number);
                kept.is_ok_and(|kept| kept.node.same(inner))
            })
            .map_or(String::new(), |number| format!("{}, ", ref_name(number)));
        lost(format!(
            "{0} has another control inside it ({number}role {role}) at every place that was tried, and that one would take the click. Use it if it is what you want, or click a free place of {0} by x and y from a screenshot.",
            mark.it()
        ))
    }

    /// Scrolls the element a ref names into view, and answers whether it shows
    /// and lies still, or why not.
    pub(super) fn reveal(&self, number: u64, until: Instant) -> Result<Seen> {
        let mut mark = self.marked(number, until)?;
        if !mark.node.reveal() {
            return Err(lost(
                "The browser does not scroll that element into view. Scroll by dx and dy instead.",
            ));
        }
        let limit = until.min(self.desk.now() + MOVING);
        loop {
            match self.show(&mark.node, limit)? {
                View::Shown => return Ok(Ok(())),
                View::Hidden => {
                    return Ok(Err(
                        "The element's center is still outside the viewport.".into()
                    ));
                }
                View::Gone(last) if self.desk.now() < limit => {
                    mark.seen = last.or(mark.seen);
                    self.find_again(&mut mark, until)?;
                }
                View::Gone(_) | View::Moving => {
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
    pub(super) fn marked(&self, number: u64, until: Instant) -> Result<Mark<D::Node>> {
        let kept = self.desk.kept(number)?;
        let node = kept.node.clone_handle();
        // Asked in this order, one that leaves in between counts as gone and not
        // as one of another page.
        let belongs = node.within(&self.page);
        let alive = node.lives();
        if alive && !belongs {
            return Err(stale(number));
        }
        let mut mark = Mark {
            kept: Some(kept),
            ..Mark::new(node, Again::Ref(number))
        };
        // Bringing something into view changes nothing, whatever it is now.
        if !alive {
            self.find_again(&mut mark, until)?;
        } else if !matches!(self.input, Input::Scroll { .. }) {
            self.check(&mut mark, until)?;
        }
        Ok(mark)
    }
}
