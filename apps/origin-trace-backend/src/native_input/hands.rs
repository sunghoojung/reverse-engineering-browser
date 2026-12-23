//! The keys and the mouse button of one action, and the promise that none of
//! them stays down.
//!
//! macOS keeps one state of held keys and modifiers for the whole Mac. An
//! event that carries a modifier flag turns that modifier on for every app
//! until something turns it off, and an event created without a flag of its
//! own inherits whatever is on. So every event here carries its flags
//! explicitly, no action uses a modifier at all (a field is selected through
//! accessibility, not Command-A), and `Hands` lets go of whatever it still
//! holds when it is dropped: after the action, on an error and on a panic.
//! The backend finishes an action it has started before it exits.

/// A modifier's flag, and the virtual key codes of its left and right keys.
const MODIFIERS: [(u64, [u16; 2]); 4] = [
    (0x0002_0000, [56, 60]),
    (0x0004_0000, [59, 62]),
    (0x0008_0000, [58, 61]),
    (0x0010_0000, [55, 54]),
];

#[derive(Clone, Debug, PartialEq)]
pub(super) enum What {
    /// A key by its virtual code; `text` is what it types.
    Key {
        code: u16,
        down: bool,
        text: Vec<u16>,
    },
    /// The left mouse button; `click` counts the clicks of one gesture.
    Button {
        down: bool,
        point: (f64, f64),
        click: i64,
    },
    Move {
        point: (f64, f64),
    },
    Wheel {
        dx: i32,
        dy: i32,
    },
}

/// One event, with the modifier flags it carries.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Event {
    pub what: What,
    pub flags: u64,
}

impl Event {
    /// The modifiers this event leaves on when it is the last one sent.
    fn turns_on(&self) -> u64 {
        let key = match &self.what {
            What::Key {
                code, down: true, ..
            } => MODIFIERS
                .iter()
                .filter(|(_, codes)| codes.contains(code))
                .fold(0, |flags, (flag, _)| flags | flag),
            _ => 0,
        };
        key | MODIFIERS
            .iter()
            .fold(0, |flags, (flag, _)| flags | (self.flags & flag))
    }
}

/// What takes the events: the window server, or a recorder in tests.
pub(super) trait Screen {
    fn post(&mut self, event: &Event);
    /// The modifier flags that are on for the whole Mac now.
    fn flags(&self) -> u64;
    fn pause(&mut self, milliseconds: u64);
}

pub(super) struct Hands<S: Screen> {
    screen: S,
    /// What is down now, as the event that lets go of it.
    held: Vec<Event>,
    /// Every modifier an event of this action turned on.
    caused: u64,
}

impl<S: Screen> Hands<S> {
    pub fn new(screen: S) -> Self {
        Self {
            screen,
            held: Vec::new(),
            caused: 0,
        }
    }

    fn send(&mut self, event: Event) {
        self.caused |= event.turns_on();
        self.screen.post(&event);
    }

    /// Sends `down` and remembers `up`, so it is let go of whatever happens
    /// between the two.
    fn hold(&mut self, down: What, up: What, milliseconds: u64) {
        self.held.push(Event { what: up, flags: 0 });
        self.send(Event {
            what: down,
            flags: 0,
        });
        self.screen.pause(milliseconds);
        self.let_go();
    }

    fn let_go(&mut self) {
        while let Some(up) = self.held.pop() {
            self.send(up);
        }
    }

    /// Presses and releases one key, without any modifier.
    pub fn key(&mut self, code: u16, text: &[u16]) {
        let key = |down| What::Key {
            code,
            down,
            text: text.to_vec(),
        };
        self.hold(key(true), key(false), 18);
        self.screen.pause(18);
    }

    /// Clicks once and holds the button for `held` milliseconds. `nth` says
    /// which click of one gesture it is.
    pub fn click(&mut self, point: (f64, f64), nth: u8, held: u64) {
        let button = |down| What::Button {
            down,
            point,
            click: i64::from(nth),
        };
        self.hold(button(true), button(false), held);
        self.screen.pause(90);
    }

    /// Moves the pointer along a short eased path.
    pub fn move_to(&mut self, from: (f64, f64), to: (f64, f64)) {
        for point in super::path(from, to, 14) {
            self.send(Event {
                what: What::Move { point },
                flags: 0,
            });
            self.screen.pause(12);
        }
    }

    pub fn wheel(&mut self, dx: i32, dy: i32) {
        self.send(Event {
            what: What::Wheel { dx, dy },
            flags: 0,
        });
    }

    /// Lets go of everything, then asks the Mac whether a modifier this
    /// action turned on is still on and releases it. A modifier the person
    /// at the Mac holds is not this action's, and is left alone.
    fn finish(&mut self) {
        self.let_go();
        for _ in 0..3 {
            if self.caused == 0 {
                return;
            }
            self.screen.pause(20);
            let on = self.screen.flags();
            let stuck = self.caused & on;
            if stuck == 0 {
                return;
            }
            for (flag, codes) in MODIFIERS {
                if stuck & flag != 0 {
                    for code in codes {
                        self.screen.post(&Event {
                            what: What::Key {
                                code,
                                down: false,
                                text: Vec::new(),
                            },
                            flags: on & !self.caused,
                        });
                    }
                }
            }
        }
    }
}

impl<S: Screen> Drop for Hands<S> {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    /// Keeps the Mac's state as macOS does: an event's flags become the
    /// state, and an event that asks for none inherits nothing.
    #[derive(Default)]
    struct Mac {
        events: Vec<Event>,
        flags: u64,
        pauses: usize,
        panic_at: Option<usize>,
    }
    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<Mac>>);
    impl Screen for Fake {
        fn post(&mut self, event: &Event) {
            let mut mac = self.0.borrow_mut();
            mac.flags = event.flags;
            mac.events.push(event.clone());
        }
        fn flags(&self) -> u64 {
            self.0.borrow().flags
        }
        fn pause(&mut self, _: u64) {
            let mut mac = self.0.borrow_mut();
            mac.pauses += 1;
            let fail = mac.panic_at == Some(mac.pauses);
            drop(mac);
            assert!(!fail, "stopped in the middle of an action");
        }
    }

    /// Everything that went down came up again, in the order sent, and the
    /// Mac has no modifier on.
    fn nothing_is_down(mac: &Mac) {
        let mut keys = Vec::new();
        let mut button = false;
        for event in &mac.events {
            match &event.what {
                What::Key { code, down, .. } if *down => keys.push(*code),
                What::Key { code, .. } => keys.retain(|held| held != code),
                What::Button { down, .. } => button = *down,
                _ => {}
            }
        }
        assert_eq!((keys, button, mac.flags), (Vec::new(), false, 0));
    }

    fn every_action(hands: &mut Hands<Fake>) {
        for (_, code) in super::super::KEYS {
            hands.key(code, &[]);
        }
        hands.key(0, &[116]);
        hands.move_to((0.0, 0.0), (50.0, 50.0));
        for nth in 1..=2 {
            hands.click((50.0, 50.0), nth, 70);
        }
        hands.wheel(0, 200);
    }

    #[test]
    fn no_event_of_any_action_carries_or_presses_a_modifier() {
        let mac = Fake::default();
        every_action(&mut Hands::new(mac.clone()));
        let mac = mac.0.borrow();
        assert!(mac.events.len() > 40);
        for event in &mac.events {
            assert_eq!((event.flags, event.turns_on()), (0, 0), "{event:?}");
        }
        nothing_is_down(&mac);
    }

    #[test]
    fn an_action_stopped_anywhere_leaves_nothing_down() {
        let pauses = {
            let mac = Fake::default();
            every_action(&mut Hands::new(mac.clone()));
            mac.0.borrow().pauses
        };
        for panic_at in 1..=pauses {
            let mac = Fake::default();
            mac.0.borrow_mut().panic_at = Some(panic_at);
            let run = mac.clone();
            let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                every_action(&mut Hands::new(run));
            }));
            assert!(stopped.is_err());
            nothing_is_down(&mac.0.borrow());
        }
    }

    #[test]
    fn a_modifier_an_action_turned_on_is_released_and_the_persons_own_is_not() {
        // What typing over a field used to send: Command-A as two events
        // with the Command flag and no release.
        let command = MODIFIERS[3].0;
        let mac = Fake::default();
        let mut hands = Hands::new(mac.clone());
        for down in [true, false] {
            hands.send(Event {
                what: What::Key {
                    code: 0,
                    down,
                    text: Vec::new(),
                },
                flags: command,
            });
        }
        assert_eq!(mac.0.borrow().flags, command);
        drop(hands);
        nothing_is_down(&mac.0.borrow());

        // Shift held by the person while an action runs is not ours.
        let shift = MODIFIERS[0].0;
        let mac = Fake::default();
        let mut hands = Hands::new(mac.clone());
        hands.key(36, &[]);
        mac.0.borrow_mut().flags = shift;
        let sent = mac.0.borrow().events.len();
        drop(hands);
        assert_eq!(mac.0.borrow().events.len(), sent);
        assert_eq!(mac.0.borrow().flags, shift);
    }
}
