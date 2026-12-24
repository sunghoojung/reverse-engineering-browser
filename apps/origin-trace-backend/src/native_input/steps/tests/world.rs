//! A browser, a keyboard, a pointer and a clock that stand in for the real
//! ones. Every question the steps ask is counted and written down in the same
//! list as every event they send, and a test can change the world just before
//! any one question is answered. What an event reaches is decided by how things
//! are when it is sent, whatever was answered before.
use super::*;
use crate::browser_page::{by_weight, read_dialog, snapshot};
use crate::native_input::hands::{Event, What};
use crate::native_input::steps::refs::Refs;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub const BROWSER: i32 = 1;
pub const OTHER_APP: i32 = 2;
/// The page, which every world begins with.
pub const PAGE: usize = 0;

#[derive(Clone, Default)]
pub struct Thing {
    pub role: &'static str,
    pub subrole: Option<&'static str>,
    pub name: String,
    pub text: Option<String>,
    pub number: Option<f64>,
    pub least: Option<f64>,
    pub limit: Option<f64>,
    pub url: Option<&'static str>,
    pub frame: Option<Rect>,
    pub disabled: bool,
    /// The box a click on this ticks, as a click on its label does.
    pub ticks: Option<usize>,
    /// Left out of the tree, as the words of most labels are. What lies there
    /// is then the box it ticks.
    pub untold: bool,
    /// A box that takes no keyboard focus.
    pub unfocusable: bool,
    /// What macOS or the browser says cancels this box, and the window that a
    /// press of this button closes.
    pub cancel: Option<usize>,
    pub closes: Option<usize>,
    pub identifier: Option<&'static str>,
    /// What gets the focus in place of this when it is clicked, and what does
    /// as soon as a character was typed into this.
    pub focuses: Option<usize>,
    pub passes: Option<usize>,
    /// Whether the list of a select is open.
    pub expanded: Option<bool>,
    /// Digits typed into a part of a date so far.
    pub typed: String,
    pub selected: usize,
    pub gone: bool,
    pub pid: i32,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

pub fn element(role: &'static str, name: &str, frame: (f64, f64, f64, f64)) -> Thing {
    Thing {
        role,
        name: name.to_owned(),
        frame: Some(Rect {
            x: frame.0,
            y: frame.1,
            width: frame.2,
            height: frame.3,
        }),
        ..Thing::default()
    }
}

/// One entry of what happened, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Did {
    Asked(&'static str),
    /// The button went down on this element, or on nothing the page gets.
    Pressed(Option<usize>),
    /// A key went to this element.
    Typed(Option<usize>, u16, String),
    Wheeled(Option<usize>),
    /// This element was pressed through accessibility.
    Chosen(usize),
}

type Change = Box<dyn Fn(&mut World)>;

#[derive(Default)]
pub struct World {
    pub elements: Vec<Thing>,
    pub focus: Option<usize>,
    pub front: i32,
    /// The windows of the open dialogs, in the order macOS lists them.
    pub dialogs: Vec<usize>,
    pub busy: bool,
    pub refs: HashMap<u64, usize>,
    /// What each read of the page for `hover` answers.
    pub showing: Vec<(Vec<(u64, PageNode)>, bool)>,
    /// Run when the button is let go.
    pub clicked: Option<Change>,
    /// Run as soon as a dialog has closed, as the next question opens.
    pub closed: Option<Change>,
    pub log: Vec<Did>,
    asked: usize,
    change: Option<(usize, Change)>,
    quiet: bool,
    pub pointer: (f64, f64),
    ahead: Duration,
}

impl World {
    pub fn add(&mut self, parent: usize, element: Thing) -> usize {
        let id = self.elements.len();
        let pid = self.elements[parent].pid;
        self.elements.push(Thing {
            parent: Some(parent),
            pid,
            ..element
        });
        self.elements[parent].children.push(id);
        id
    }
    /// Makes an element and all that is in it anew, as a page does that writes
    /// a part of itself again.
    pub fn remake(&mut self, id: usize) -> usize {
        let new = self.elements.len();
        let mut copy = self.elements[id].clone();
        copy.children.clear();
        self.elements.push(copy);
        for child in self.elements[id].children.clone() {
            let child = self.remake(child);
            self.elements[child].parent = Some(new);
            self.elements[new].children.push(child);
        }
        self.elements[id].gone = true;
        if let Some(parent) = self.elements[id].parent {
            let beside = &mut self.elements[parent].children;
            for child in beside.iter_mut().filter(|child| **child == id) {
                *child = new;
            }
        }
        new
    }
    /// A window over everything there is so far.
    pub fn add_window(&mut self, pid: i32, element: Thing) -> usize {
        self.elements.push(Thing { pid, ..element });
        self.elements.len() - 1
    }
    /// A page's alert, or a permission request, with its button in the focus.
    pub fn open_dialog(&mut self, subrole: &'static str) -> usize {
        let area = (300.0, 0.0, 200.0, 80.0);
        let title = "127.0.0.1:8471 says";
        let window = self.add_window(
            BROWSER,
            Thing {
                subrole: Some("AXUnknown"),
                ..element("AXWindow", title, area)
            },
        );
        let root = Thing {
            subrole: Some(subrole),
            ..element("AXGroup", title, area)
        };
        let root = self.add(window, root);
        self.add(root, element("AXHeading", title, area));
        self.add(root, element("AXScrollArea", "", area));
        let button = self.add(root, element("AXButton", "OK", area));
        self.dialogs.push(window);
        self.focus = Some(button);
        window
    }
    /// The question where to save a file, on a window of the browser, with its
    /// Cancel button in the focus.
    pub fn open_sheet(&mut self, on: usize) -> usize {
        let area = (300.0, 0.0, 200.0, 80.0);
        if !self.dialogs.contains(&on) {
            self.dialogs.push(on);
        }
        let saves = Thing {
            identifier: Some("save-panel"),
            ..element("AXSheet", "save", area)
        };
        let sheet = self.add(on, saves);
        let cancel = Thing {
            closes: Some(sheet),
            ..element("AXButton", "Cancel", area)
        };
        let cancel = self.add(sheet, cancel);
        self.elements[sheet].cancel = Some(cancel);
        self.focus = Some(cancel);
        sheet
    }
    /// The print preview, which has no button that is known.
    pub fn open_print(&mut self) -> usize {
        let area = (300.0, 0.0, 200.0, 80.0);
        let window = Thing {
            subrole: Some("AXUnknown"),
            ..element("AXWindow", "Print", area)
        };
        let window = self.add_window(BROWSER, window);
        let root = self.add(window, element("AXGroup", "Print", area));
        let page = Thing {
            url: Some("chrome://print/"),
            ..element("AXWebArea", "Print", area)
        };
        self.focus = Some(self.add(root, page));
        self.dialogs.push(window);
        window
    }
    /// Closes a box of the browser, and opens the one that waited for that.
    pub fn close(&mut self, id: usize) {
        self.elements[id].gone = true;
        self.dialogs.retain(|window| *window != id);
        if let Some(closed) = self.closed.take() {
            closed(self);
        }
    }
    /// The value a page finds in a date field: nothing for a day that is not in
    /// the calendar, whatever the parts show.
    pub fn date(&self, id: usize) -> Option<String> {
        let parts = &self.elements[id].children;
        let value = |at: usize| self.elements[parts[at]].number.map(|number| number as u32);
        let (month, day, year) = (value(0)?, value(1)?, value(2)?);
        let leap = year % 4 == 0 && year % 100 != 0 || year % 400 == 0;
        let february = if leap { 29 } else { 28 };
        let days = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let known = month > 0 && (1..=days[month as usize - 1]).contains(&day) && year > 0;
        known.then(|| format!("{year:04}-{month:02}-{day:02}"))
    }
    pub fn frame(&mut self, id: usize) -> &mut Rect {
        self.elements[id].frame.as_mut().unwrap()
    }
    /// The topmost element at a point: the last one drawn there.
    fn at(&self, point: (f64, f64)) -> Option<usize> {
        let roots = (0..self.elements.len()).filter(|id| self.elements[*id].parent.is_none());
        let mut top = None;
        for root in roots {
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                let element = &self.elements[id];
                if element.gone {
                    continue;
                }
                if element
                    .frame
                    .is_some_and(|frame| frame.contains(point.0, point.1))
                {
                    top = Some(id);
                }
                stack.extend(element.children.iter().rev());
            }
        }
        top
    }
    fn up(&self, id: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(id), |id| self.elements[*id].parent)
    }
    /// Whether a dialog keeps an event from the page: one of its own, the print
    /// preview or a sheet.
    fn is_held(&self) -> bool {
        let inside = self
            .dialogs
            .iter()
            .flat_map(|window| &self.elements[*window].children);
        inside.map(|id| &self.elements[*id]).any(|root| {
            let holds = root.subrole == Some("AXApplicationDialog") || root.name == "Print";
            !root.gone && (holds || root.role == "AXSheet")
        })
    }
    fn tick(&mut self, id: usize) {
        let element = &mut self.elements[id];
        element.number = Some(match element.role {
            "AXRadioButton" => 1.0,
            _ => 1.0 - element.number.unwrap_or_default(),
        });
    }
    fn click(&mut self, id: usize) {
        for id in self.up(id).collect::<Vec<_>>() {
            let element = &self.elements[id];
            if let Some(ticked) = element.ticks {
                return self.tick(ticked);
            }
            match element.role {
                _ if element.focuses.is_some() => {
                    self.focus = element.focuses;
                    return;
                }
                "AXCheckBox" | "AXRadioButton" => return self.tick(id),
                "AXTextField" => {
                    self.focus = Some(id);
                    return;
                }
                "AXDateField" => {
                    self.focus = element.children.first().copied();
                    return;
                }
                "AXLink" => {
                    self.busy = true;
                    return;
                }
                "AXButton" => return,
                _ => {}
            }
        }
    }
    fn type_into(&mut self, id: usize, code: u16, text: &str) {
        if code == ESCAPE {
            let up = self.up(id).collect::<Vec<_>>();
            let of =
                |id: &&usize| self.dialogs.contains(id) || self.elements[**id].role == "AXSheet";
            if let Some(open) = up.iter().find(of) {
                self.close(*open);
            }
            return;
        }
        let next = self.elements[id].parent.and_then(|parent| {
            let parts = &self.elements[parent].children;
            let at = parts.iter().position(|part| *part == id)?;
            parts.get(at + 1).copied()
        });
        let element = &mut self.elements[id];
        match element.role {
            "AXCheckBox" if code == SPACE => self.tick(id),
            "AXTextField" => {
                let held = element.text.get_or_insert_default();
                if element.selected > 0 {
                    held.clear();
                }
                element.selected = 0;
                held.push_str(text);
                self.focus = element.passes.or(self.focus);
            }
            // As Blink fills a part and goes on to the next one.
            "AXIncrementor" if !text.is_empty() => {
                element.typed.push_str(text);
                let value = element.typed.parse::<f64>().unwrap();
                let most = element.limit.unwrap();
                element.number = Some(value);
                if element.typed.len() >= format!("{most:02}").len() || value * 10.0 > most {
                    element.typed.clear();
                    self.focus = next.or(self.focus);
                }
            }
            _ => {}
        }
    }
}

/// A handle of the world: the browser, the screen, and the elements. Beside it
/// is the latest snapshot of the page, with the real refs.
#[derive(Clone)]
pub struct Shared(pub Rc<RefCell<World>>, pub Rc<RefCell<Option<Refs<Item>>>>);

impl Shared {
    /// A page with nothing on it, in a browser in front.
    pub fn new() -> Self {
        let mut world = World {
            front: BROWSER,
            ..World::default()
        };
        let page = element("AXWebArea", "Demo", (0.0, 100.0, 800.0, 600.0));
        world.add_window(BROWSER, page);
        world.focus = Some(PAGE);
        Self(Rc::new(RefCell::new(world)), Rc::default())
    }
    /// Does something that no test counts the questions of.
    fn quietly<T>(&self, work: impl FnOnce() -> T) -> T {
        let was = std::mem::replace(&mut self.0.borrow_mut().quiet, true);
        let done = work();
        self.0.borrow_mut().quiet = was;
        done
    }
    /// Takes the snapshot the refs of an input are from.
    pub fn take_snapshot(&self) {
        let read = self.quietly(|| snapshot(self.item(PAGE), None));
        let (snapshot, handles) = read.unwrap();
        let world = self.0.borrow();
        let number = |handle: &Item| {
            let mut refs = world.refs.iter();
            let known = refs.find(|(_, id)| **id == handle.1);
            known.map_or(1000 + handle.1 as u64, |(number, _)| *number)
        };
        *self.1.borrow_mut() = Some(Refs {
            page: self.item(PAGE),
            snapshot,
            numbers: handles.iter().map(number).collect(),
            handles,
        });
    }
    pub fn item(&self, id: usize) -> Item {
        Item(self.clone(), id)
    }
    /// Runs `change` just before question number `at` is answered.
    pub fn change_at(&self, at: usize, change: impl Fn(&mut World) + 'static) {
        self.0.borrow_mut().change = Some((at, Box::new(change)));
    }
    /// Notes a question, and makes the change that was planned for it.
    fn ask(&self, question: &'static str) {
        let due = {
            let mut world = self.0.borrow_mut();
            if world.quiet {
                return;
            }
            world.asked += 1;
            world.log.push(Did::Asked(question));
            let asked = world.asked;
            world.change.take_if(|(at, _)| *at == asked)
        };
        if let Some((_, change)) = due {
            change(&mut self.0.borrow_mut());
        }
    }
    fn read<T>(
        &self,
        question: &'static str,
        id: usize,
        read: impl FnOnce(&Thing) -> Option<T>,
    ) -> Option<T> {
        self.ask(question);
        let world = self.0.borrow();
        Some(&world.elements[id])
            .filter(|element| !element.gone)
            .and_then(read)
    }
}

pub struct Item(Shared, pub usize);

impl Node for Item {
    fn role(&self) -> Option<String> {
        self.0
            .read("role", self.1, |element| Some(element.role.to_owned()))
    }
    fn subrole(&self) -> Option<String> {
        self.0.read("subrole", self.1, |element| {
            element.subrole.map(str::to_owned)
        })
    }
    fn name(&self) -> String {
        self.0
            .read("name", self.1, |element| Some(element.name.clone()))
            .unwrap_or_default()
    }
    fn frame(&self) -> Option<Rect> {
        self.0.read("frame", self.1, |element| element.frame)
    }
    fn checked(&self) -> Option<bool> {
        self.0.read("checked", self.1, |element| {
            element.number.map(|number| number == 1.0)
        })
    }
    fn url(&self) -> Option<String> {
        self.0
            .read("url", self.1, |element| element.url.map(str::to_owned))
    }
    fn children(&self) -> Vec<Self> {
        self.0
            .read("children", self.1, |element| Some(element.children.clone()))
            .unwrap_or_default()
            .into_iter()
            .filter(|id| {
                let element = &self.0.0.borrow().elements[*id];
                !(element.gone || element.untold)
            })
            .map(|id| self.0.item(id))
            .collect()
    }
    fn clone_handle(&self) -> Self {
        self.0.item(self.1)
    }
    fn value_text(&self) -> Option<String> {
        self.0.read("value", self.1, |element| element.text.clone())
    }
    fn value_number(&self) -> Option<f64> {
        self.0.read("number", self.1, |element| element.number)
    }
    fn least(&self) -> Option<f64> {
        self.0.read("least", self.1, |element| element.least)
    }
    fn limit(&self) -> Option<f64> {
        self.0.read("limit", self.1, |element| element.limit)
    }
    fn expanded(&self) -> Option<bool> {
        self.0.read("expanded", self.1, |element| element.expanded)
    }
    fn enabled(&self) -> Option<bool> {
        self.0
            .read("enabled", self.1, |element| Some(!element.disabled))
    }
    fn identifier(&self) -> Option<String> {
        self.0.read("identifier", self.1, |element| {
            element.identifier.map(str::to_owned)
        })
    }
    fn cancel_button(&self) -> Option<Self> {
        self.0
            .read("cancel button", self.1, |element| element.cancel)
            .map(|id| self.0.item(id))
    }
    fn focused(&self) -> Option<bool> {
        self.0.ask("has focus");
        Some(self.0.0.borrow().focus == Some(self.1))
    }
}

impl Live for Item {
    fn same(&self, other: &Self) -> bool {
        self.1 == other.1
    }
    fn parent(&self) -> Option<Self> {
        self.0
            .read("parent", self.1, |element| element.parent)
            .map(|id| self.0.item(id))
    }
    fn selection(&self) -> Option<(usize, usize)> {
        self.0
            .read("selection", self.1, |element| Some((0, element.selected)))
    }
    fn select(&self, length: usize) {
        self.0.ask("select");
        self.0.0.borrow_mut().elements[self.1].selected = length;
    }
    fn character(&self, _: usize) -> Option<Rect> {
        self.0.read("character", self.1, |element| element.frame)
    }
    fn reveal(&self) -> bool {
        self.0.ask("reveal");
        true
    }
    fn press(&self) -> bool {
        self.0.ask("press");
        let mut world = self.0.0.borrow_mut();
        world.log.push(Did::Chosen(self.1));
        let pressed = world.elements[self.1].clone();
        if let Some(window) = pressed.closes {
            world.close(window);
        }
        if let Some(expanded) = pressed.expanded {
            world.elements[self.1].expanded = Some(!expanded);
        }
        // An option that is chosen is what its select says.
        if pressed.role == "AXMenuItem" {
            let up = world.up(self.1).collect::<Vec<_>>();
            let mut selects = up.into_iter();
            if let Some(select) = selects.find(|id| world.elements[*id].expanded.is_some()) {
                world.elements[select].text = pressed.text;
            }
        }
        true
    }
    fn take_focus(&self) {
        self.0.ask("take focus");
        let mut world = self.0.0.borrow_mut();
        let element = &world.elements[self.1];
        if !(element.gone || element.unfocusable) {
            world.focus = Some(self.1);
            world.elements[self.1].typed.clear();
        }
    }
}

impl Desk for Shared {
    type Node = Item;
    type Screen = Shared;

    fn now(&self) -> Instant {
        Instant::now() + self.0.borrow().ahead
    }
    fn sleep(&self, time: Duration) {
        self.0.borrow_mut().ahead += time;
    }
    fn pointer(&self) -> (f64, f64) {
        self.0.borrow().pointer
    }
    fn owns(&self, node: &Item) -> bool {
        self.0.borrow().elements[node.1].pid == BROWSER
    }
    fn hit(&self, point: (f64, f64)) -> Option<Item> {
        self.ask("hit");
        let world = self.0.borrow();
        let found = world.at(point).map(|id| {
            let element = &world.elements[id];
            element.ticks.filter(|_| element.untold).unwrap_or(id)
        });
        found.map(|id| self.item(id))
    }
    fn in_front(&self) -> bool {
        self.ask("front");
        self.0.borrow().front == BROWSER
    }
    fn focused(&self) -> Option<Item> {
        self.ask("focus");
        let focus = self.0.borrow().focus;
        focus.map(|id| self.item(id))
    }
    fn busy(&self) -> Option<bool> {
        self.ask("busy");
        Some(self.0.borrow().busy)
    }
    fn dialogs(&self) -> Vec<(Dialog<Item>, Item)> {
        self.ask("dialog");
        let windows = self.0.borrow().dialogs.clone();
        let hosts = ["127.0.0.1:8471".to_owned()];
        let read = |id: usize| Some((read_dialog(&self.item(id), &hosts)?, self.item(id)));
        let mut open = self.quietly(|| windows.into_iter().filter_map(read).collect::<Vec<_>>());
        by_weight(&mut open);
        open
    }
    fn dialog_in(&self, window: &Item) -> Option<Dialog<Item>> {
        self.ask("dialog");
        self.quietly(|| read_dialog(window, &[]))
    }
    fn raise(&self, _: &Item, _: Instant) -> Result<()> {
        self.0.borrow_mut().front = BROWSER;
        Ok(())
    }
    fn covers(&self, _: &Dialog<Item>, _: &Item) -> bool {
        true
    }
    fn kept(&self, number: u64) -> Result<Kept<Item>> {
        self.1.borrow().as_ref().unwrap().kept(number)
    }
    fn again(
        &self,
        number: u64,
        page: &Item,
        place: Option<Rect>,
        _: Instant,
    ) -> Result<Kept<Item>> {
        self.ask("again");
        let read = self.quietly(|| snapshot(page.clone_handle(), None));
        let (now, handles) = read.ok_or_else(|| stale(number))?;
        let mut refs = self.1.borrow_mut();
        let refs = refs.as_mut().unwrap();
        refs.renew(number, place, &now, &handles)?;
        refs.kept(number)
    }
    fn ref_of(&self, node: &Item) -> Option<u64> {
        self.quietly(|| self.1.borrow().as_ref()?.number_of(node))
    }
    fn showing(&self, _: &Item, _: Instant) -> Result<Showing> {
        self.ask("showing");
        let mut world = self.0.borrow_mut();
        let (nodes, cut) = if world.showing.len() > 1 {
            world.showing.remove(0)
        } else {
            world.showing[0].clone()
        };
        Ok(Showing { nodes, cut })
    }
}

impl Screen for Shared {
    fn post(&mut self, event: &Event) {
        let mut world = self.0.borrow_mut();
        let there = |world: &World, point| world.at(point).filter(|_| !world.is_held());
        match &event.what {
            What::Move { point } => world.pointer = *point,
            What::Wheel { .. } => {
                let on = there(&world, world.pointer);
                world.log.push(Did::Wheeled(on));
            }
            What::Button { down, point, .. } => {
                let on = there(&world, *point);
                if *down {
                    world.log.push(Did::Pressed(on));
                } else if let Some(on) = on {
                    world.click(on);
                    if let Some(clicked) = world.clicked.take() {
                        clicked(&mut world);
                    }
                }
            }
            What::Key { code, down, text } => {
                if *down {
                    let text = String::from_utf16(text).unwrap();
                    let to = world.focus;
                    world.log.push(Did::Typed(to, *code, text.clone()));
                    if let Some(to) = to {
                        world.type_into(to, *code, &text);
                    }
                }
            }
        }
    }
    fn flags(&self) -> u64 {
        0
    }
    fn pause(&mut self, milliseconds: u64) {
        self.0.borrow_mut().ahead += Duration::from_millis(milliseconds);
    }
}
