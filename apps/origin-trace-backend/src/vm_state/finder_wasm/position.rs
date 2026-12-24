//! Which number is the position, and where the program lies that it goes over.
//!
//! A position is an address, or the number of an instruction of a program that starts
//! anywhere in the memory. What stands where it points has to tell which handler ran.
use super::{Number, WasmReading, Window};
use crate::vm_state::{
    finder::{code::Cut, tally::Tally, window::Map},
    machine::Part,
};
use std::collections::HashSet;

/// Bytes from the start of a memory where a program is looked for.
const NEAR_START: i64 = 1 << 24;
/// Starts that are looked at for all numbers together, and the places that are read to
/// try those of them that can be one.
const LOOKED: usize = 1 << 26;
const TRIED: usize = 1 << 24;

/// The bits of a number of the program that can be its operation.
const CUTS: [(u8, u8); 10] = [
    (0, 32),
    (0, 8),
    (0, 7),
    (0, 6),
    (0, 5),
    (8, 8),
    (16, 8),
    (24, 8),
    (26, 6),
    (25, 7),
];
/// Bits that every one of them has, by the lowest.
const LOW: [u8; 4] = [0, 8, 16, 26];

/// A place that a number stood at: the first step it did, the handler that ran, and
/// whether that ran every time.
struct Place {
    at: i64,
    first: usize,
    handler: i64,
    same: bool,
}

/// What a number is taken for: how the program lies in the memory.
#[derive(Clone, Copy)]
struct Way {
    base: i64,
    scale: i64,
    width: u8,
    off: i64,
}

type Best = Option<(usize, f64, WasmReading)>;

fn keep(best: &mut Best, mover: usize, found: Option<(f64, WasmReading)>) {
    if let Some((score, reading)) = found
        && best.as_ref().is_none_or(|best| score > best.1 + 1e-9)
    {
        *best = Some((mover, score, reading));
    }
}

impl Window<'_> {
    /// The numbers that can be the position, which stands at so many places.
    fn positions(&self, places: usize) -> impl Iterator<Item = usize> {
        let movers = self.movers.iter().enumerate();
        let can = move |one: &(usize, &super::Mover)| {
            let chosen = |cell| one.1.number == Number::Cell(cell);
            one.1.kinds >= places && self.chosen.is_none_or(chosen)
        };
        movers.filter(can).map(|one| one.0)
    }

    fn read(&self, at: i64, width: u8, t: usize) -> Option<i64> {
        let at = u64::try_from(at).ok()?;
        let step = self.from + t as u32;
        let number = self.machine.bytes(self.memory, at, width.into(), step)?;
        Some(number as i64)
    }

    fn stands(&self, mover: usize) -> Vec<Place> {
        let mut known: Map<i64, usize> = Map::default();
        let mut places: Vec<Place> = Vec::new();
        for (t, (at, handler)) in self.movers[mover].at.iter().zip(&self.picked).enumerate() {
            let nth = *known.entry(*at).or_insert(places.len());
            if nth == places.len() {
                places.push(Place {
                    at: *at,
                    first: t,
                    handler: *handler,
                    same: true,
                });
            }
            places[nth].same &= places[nth].handler == *handler;
        }
        places
    }

    /// Whether what stands where a number lands tells the handler, checked between
    /// different places.
    fn try_program(&self, mover: usize, places: &[Place], way: Way) -> Option<(f64, WasmReading)> {
        let Number::Cell(position) = self.movers[mover].number else {
            return None;
        };
        let good: Vec<(i64, i64)> = places
            .iter()
            .filter(|place| place.same)
            .filter_map(|place| {
                let at = way.base + place.at * way.scale + way.off * i64::from(way.width);
                Some((self.read(at, way.width, place.first)?, place.handler))
            })
            .collect();
        if good.len() < 8 || good.len() * 10 < places.len() * 9 {
            return None;
        }
        let usual = good.iter().map(|one| one.1).collect::<Tally<_>>().most()?.1;
        let guess = f64::from(usual) / good.len() as f64;
        let mut best: Option<(f64, WasmReading)> = None;
        for (shift, width) in CUTS {
            let view = if width == 32 {
                Cut::WHOLE
            } else {
                Cut { shift, width }
            };
            if !view.is_whole() && shift + width > way.width * 8 {
                continue;
            }
            let mut groups: Map<i64, Tally<i64>> = Map::default();
            for (number, handler) in &good {
                groups.entry(view.of(*number)).or_default().add(*handler);
            }
            let (mut hits, mut seen) = (0, 0);
            for group in groups.values() {
                let all: u32 = group.seen.iter().map(|one| one.1).sum();
                if all > 1 {
                    seen += all as usize;
                    let most = group.most().map_or(0, |one| one.1);
                    hits += if most > 1 { most as usize } else { 0 };
                }
            }
            let rate = hits as f64 / seen.max(1) as f64;
            if seen < 6 || rate < 0.9 || rate < guess + 0.2 {
                continue;
            }
            let apart = groups.len() as f64 / self.handlers as f64;
            let score = rate * (seen as f64 / good.len() as f64 + 0.1).min(1.0) * apart.min(1.0);
            if best.as_ref().is_none_or(|best| score > best.0 + 1e-9) {
                let reading = WasmReading {
                    memory: self.memory,
                    position,
                    base: way.base,
                    scale: way.scale,
                    width: way.width,
                    off: way.off,
                    view,
                    places: places.len(),
                    kinds: groups.len(),
                    hits,
                    seen,
                    sealed: false,
                    scratch: Vec::new(),
                    regions: Vec::new(),
                };
                best = Some((score, reading));
            }
        }
        best
    }

    pub fn position(&mut self) -> Best {
        let mut best = self.address();
        if best.is_none() {
            let left_out;
            (best, left_out) = self.number();
            self.left_out |= left_out;
        }
        best
    }

    /// A position that is an address.
    fn address(&self) -> Best {
        let mut best: Best = None;
        for nth in self.positions(8).take_while(|_| !self.is_ended()) {
            let one = &self.movers[nth];
            let (low, high) = bounds(&one.at);
            if low <= 64 || high >= self.size {
                continue;
            }
            // Instructions lie as far apart as they are long, or a multiple of it.
            let apart = one.at.iter().fold(0, |apart, at| common(apart, at - low));
            let places = self.stands(nth);
            for width in [4u8, 2, 1] {
                if apart % i64::from(width) == 0 {
                    for off in -2..=1 {
                        let way = Way {
                            base: 0,
                            scale: 1,
                            width,
                            off,
                        };
                        keep(&mut best, nth, self.try_program(nth, &places, way));
                    }
                }
            }
        }
        best
    }

    /// A position that is the number of an instruction from a start nobody knows. Also
    /// says whether some starts were left out.
    fn number(&self) -> (Best, bool) {
        let mut best: Best = None;
        // The one that goes forward most often is it before any other.
        let mut all: Vec<(usize, usize)> = Vec::new();
        let mut known: HashSet<&[i64]> = HashSet::new();
        for nth in self.positions(8) {
            let one = &self.movers[nth];
            let on = |two: &&[i64]| (1..=16).contains(&(two[1] - two[0]));
            let on = one.at.windows(2).filter(on).count();
            let (_, high) = bounds(&one.at);
            if high <= 1 << 16 && on * 10 >= self.steps * 3 && known.insert(&one.at) {
                all.push((on, nth));
            }
        }
        if all.is_empty() {
            return (best, false);
        }
        all.sort_by_key(|(on, nth)| (std::cmp::Reverse(*on), *nth));
        let starts = Starts::new(self);
        let end = starts.0.len() as i64;
        let (mut looked, mut tried) = (0, 0);
        for (_, nth) in all {
            let (_, high) = bounds(&self.movers[nth].at);
            let (few, places) = (self.few(nth), self.stands(nth));
            for width in [4u8, 2, 1] {
                let bytes = i64::from(width);
                for base in (0..end - high * bytes).step_by(width.into()) {
                    looked += 1;
                    if looked % 0x1000 == 0 && self.is_ended() {
                        return (None, true);
                    }
                    if looked > LOOKED || tried > TRIED {
                        return (best, true);
                    }
                    if starts.can_be(&few, base, width) {
                        tried += places.len();
                        let way = Way {
                            base,
                            scale: bytes,
                            width,
                            off: 0,
                        };
                        keep(&mut best, nth, self.try_program(nth, &places, way));
                    }
                }
            }
        }
        (best, self.size > end)
    }

    /// The first places that ran a handler nobody ran before, and pairs that ran the
    /// same one.
    fn few(&self, mover: usize) -> Few {
        let mut first: Map<i64, i64> = Map::default();
        let mut few = Few::default();
        for (place, handler) in self.movers[mover].at.iter().zip(&self.picked) {
            match first.get(handler) {
                None if few.apart.len() < 8 => {
                    first.insert(*handler, *place);
                    few.apart.push(*place);
                }
                Some(other) if other != place && few.alike.len() < 8 => {
                    let two = (*other, *place);
                    if !few.alike.contains(&two) {
                        few.alike.push(two);
                    }
                }
                _ => {}
            }
        }
        few
    }

    /// A number that always runs the same handler at the same place, although the
    /// bytes there do not say which.
    pub fn sealed(&self) -> Option<(usize, usize, WasmReading)> {
        let mut best: Option<(usize, usize, usize, usize)> = None;
        for nth in self.positions(24) {
            let mut runs: Map<i64, i64> = Map::default();
            let (mut bad, mut again, mut small, mut back) = (0, 0, 0, 0);
            let at = &self.movers[nth].at;
            for (t, place) in at.iter().enumerate() {
                match runs.get(place) {
                    Some(handler) => {
                        again += 1;
                        bad += usize::from(*handler != self.picked[t]);
                    }
                    None => {
                        runs.insert(*place, self.picked[t]);
                    }
                }
                if t > 0 {
                    let went = place - at[t - 1];
                    small += usize::from((1..=32).contains(&went));
                    back += usize::from(went < 0);
                }
            }
            let fits = again * 10 >= self.steps * 3
                && bad * 50 <= again
                && small * 10 >= self.steps * 6
                && back > 0;
            if fits && best.is_none_or(|best| small > best.1) {
                best = Some((nth, small, again, runs.len()));
            }
        }
        let (nth, _, again, places) = best?;
        let Number::Cell(position) = self.movers[nth].number else {
            return None;
        };
        let reading = WasmReading {
            memory: self.memory,
            position,
            base: 0,
            scale: 1,
            width: 1,
            off: 0,
            view: Cut::WHOLE,
            places,
            kinds: self.handlers,
            hits: again,
            seen: again,
            sealed: true,
            scratch: self
                .movers
                .iter()
                .enumerate()
                .filter_map(|(other, one)| match one.number {
                    Number::Cell(cell) if other != nth => Some(cell),
                    _ => None,
                })
                .collect(),
            regions: Vec::new(),
        };
        Some((nth, again, reading))
    }
}

/// Places of a number that ran different handlers, and pairs that ran the same.
#[derive(Default)]
struct Few {
    apart: Vec<i64>,
    alike: Vec<(i64, i64)>,
}

/// The memory as the window starts, to look for the start of a program in.
struct Starts(Vec<u8>);

impl Starts {
    fn new(window: &Window) -> Self {
        let mut bytes = Vec::new();
        for word in 0..window.size.min(NEAR_START) as u64 / 4 {
            let cell = (window.memory, Part::Item(word));
            let value = window.machine.at(cell, window.from);
            bytes.extend((value.bits() as u32).to_le_bytes());
        }
        Self(bytes)
    }

    fn read(&self, at: i64, width: u8) -> Option<u32> {
        let mut number = [0; 4];
        let bytes = self.0.get(at as usize..at as usize + usize::from(width))?;
        number[..usize::from(width)].copy_from_slice(bytes);
        Some(u32::from_le_bytes(number))
    }

    /// A quick no: places that ran different handlers hold different numbers, and
    /// those that ran the same one have most often some bits in common.
    fn can_be(&self, few: &Few, base: i64, width: u8) -> bool {
        let number = |place: i64| self.read(base + place * i64::from(width), width);
        let bits = LOW.iter().filter(|low| **low < width * 8);
        let mut unlike = [0; LOW.len()];
        for (a, b) in &few.alike {
            let (Some(a), Some(b)) = (number(*a), number(*b)) else {
                return false;
            };
            for (low, unlike) in bits.clone().zip(&mut unlike) {
                *unlike += usize::from((a ^ b) >> low & 0x1f != 0);
            }
            if unlike[..bits.clone().count()]
                .iter()
                .all(|unlike| unlike * 4 > few.alike.len())
            {
                return false;
            }
        }
        let mut seen = [0u32; 8];
        for (nth, place) in few.apart.iter().enumerate() {
            let Some(number) = number(*place) else {
                return false;
            };
            if seen[..nth].contains(&number) {
                return false;
            }
            seen[nth] = number;
        }
        true
    }
}

fn bounds(at: &[i64]) -> (i64, i64) {
    at.iter().fold((i64::MAX, i64::MIN), |(low, high), at| {
        (low.min(*at), high.max(*at))
    })
}

fn common(a: i64, b: i64) -> i64 {
    if b == 0 { a } else { common(b, a % b) }
}
