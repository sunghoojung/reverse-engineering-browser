//! A browser, a keyboard, a pointer and a clock that stand in for the real
//! ones. Every question the steps ask is counted and written down in the same
//! list as every event they send, and a test can change the world just before
//! any one question is answered. What an event reaches is decided by how things
//! are when it is sent, whatever was answered before.
use super::*;
use crate::browser_page::read_dialog;
use crate::native_input::hands::{Event, What};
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
    /// What gets the focus in place of this when it is clicked.
    pub focuses: Option<usize>,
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
}

type Change = Box<dyn Fn(&mut World)>;

#[derive(Default)]
pub struct World {
    pub elements: Vec<Thing>,
    pub focus: Option<usize>,
    pub front: i32,
    /// The window of the open dialog.
    pub dialog: Option<usize>,
    pub busy: bool,
    pub refs: HashMap<u64, usize>,
    /// What each read of the page for `hover` answers.
    pub showing: Vec<(Vec<(u64, PageNode)>, bool)>,
    /// Run when the button is let go.
    pub clicked: Option<Change>,
    pub log: Vec<Did>,
    asked: usize,
    change: Option<(usize, Change)>,
    quiet: bool,
    pointer: (f64, f64),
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
        self.dialog = Some(window);
        self.focus = Some(button);
        window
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
    /// Whether a dialog of the page keeps an event from it.
    fn is_held(&self) -> bool {
        self.dialog.is_some_and(|window| {
            let root = self.elements[window].children[0];
            self.elements[root].subrole == Some("AXApplicationDialog")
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

/// A handle of the world: the browser, the screen, and the elements.
#[derive(Clone)]
pub struct Shared(pub Rc<RefCell<World>>);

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
        Self(Rc::new(RefCell::new(world)))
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
            .filter(|id| !self.0.0.borrow().elements[*id].gone)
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
    fn enabled(&self) -> Option<bool> {
        self.0
            .read("enabled", self.1, |element| Some(!element.disabled))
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
    fn whole_text(&self) -> Option<String> {
        self.value_text().filter(|text| !text.is_empty())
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
        true
    }
    fn take_focus(&self) {
        self.0.ask("take focus");
        let mut world = self.0.0.borrow_mut();
        if !world.elements[self.1].gone {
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
        let found = self.0.borrow().at(point);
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
    fn dialog(&self) -> Option<(Dialog<Item>, Item)> {
        self.ask("dialog");
        let window = self.item(self.0.borrow().dialog?);
        self.0.borrow_mut().quiet = true;
        let dialog = read_dialog(&window, &["127.0.0.1:8471".to_owned()]);
        self.0.borrow_mut().quiet = false;
        Some((dialog?, window))
    }
    fn covers(&self, _: &Dialog<Item>, _: &Item) -> bool {
        true
    }
    fn element(&self, number: u64) -> Result<Item> {
        let id = self.0.borrow().refs.get(&number).copied();
        id.map(|id| self.item(id)).ok_or_else(|| stale(number))
    }
    fn again(&self, number: u64, _: &Item, _: Option<Rect>, _: Instant) -> Result<Item> {
        self.ask("again");
        Err(stale(number))
    }
    fn ref_of(&self, _: &Item) -> Option<u64> {
        None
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
