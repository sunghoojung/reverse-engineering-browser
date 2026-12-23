//! Fields whose value is not free text: number, date, time and color. A date
//! or time field is made of parts (day, month, hour) in the order of the
//! browser's language, and each takes digits of its own. So the text is read
//! as a date or a time first, and split into what each part is given. What the
//! field holds is read from the parts too: the browser keeps the field's own
//! value as it was when the page last set it, whatever was typed since.
use super::Node;

/// The parts of a date field are found this far below it.
const PART_NODES: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldKind {
    /// A number field, or any element with the role `spinbutton`.
    Number,
    /// Date, month, week, and date with time.
    Date,
    Time,
}
impl FieldKind {
    /// By the short role of a control.
    pub fn of(role: &str) -> Option<Self> {
        match role {
            "spinbutton" => Some(Self::Number),
            "datefield" => Some(Self::Date),
            "timefield" => Some(Self::Time),
            _ => None,
        }
    }
}

/// What a part of a date or time field is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    Year,
    Month,
    Week,
    Day,
    Hour(Clock),
    Minute,
    Second,
    Millisecond,
    /// Before or after noon.
    Half,
}

/// How a language counts the hours, from 0 or 1 to 11, 12, 23 or 24.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clock {
    To11,
    To12,
    To23,
    To24,
}

impl Unit {
    /// The numbers it takes in a field that the page does not limit.
    fn range(self) -> (u32, u32) {
        match self {
            Self::Year => (1, 275_760),
            Self::Month => (1, 12),
            Self::Week => (1, 53),
            Self::Day => (1, 31),
            Self::Hour(Clock::To11) => (0, 11),
            Self::Hour(Clock::To12) => (1, 12),
            Self::Hour(Clock::To23) => (0, 23),
            Self::Hour(Clock::To24) => (1, 24),
            Self::Minute | Self::Second => (0, 59),
            Self::Millisecond => (0, 999),
            Self::Half => (1, 2),
        }
    }
    /// The name the browser gives such a part, in English. Its other languages
    /// are told by the numbers alone.
    fn name(self) -> &'static str {
        match self {
            Self::Year => "Year",
            Self::Month => "Month",
            Self::Week => "Week",
            Self::Day => "Day",
            Self::Hour(_) => "Hours",
            Self::Minute => "Minutes",
            Self::Second => "Seconds",
            Self::Millisecond => "Milliseconds",
            Self::Half => "AM/PM",
        }
    }
}

const NAMES: [&str; 9] = [
    "Year",
    "Month",
    "Week",
    "Day",
    "Hours",
    "Minutes",
    "Seconds",
    "Milliseconds",
    "AM/PM",
];

/// A date, a time, or both, as the field's own value says it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Moment {
    year: Option<u32>,
    month: Option<u32>,
    week: Option<u32>,
    day: Option<u32>,
    hour: Option<u32>,
    minute: Option<u32>,
    second: Option<u32>,
    millisecond: Option<u32>,
}

/// `text` as digits alone, of a length and a range.
fn count(text: &str, digits: std::ops::RangeInclusive<usize>, most: u32) -> Option<u32> {
    (digits.contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
        .filter(|value| *value <= most)
}

impl Moment {
    /// Whether a field with these parts holds all of it and nothing more.
    /// Seconds count only when they say something.
    fn fills(&self, units: &[Unit]) -> bool {
        let has = |unit: Unit| units.contains(&unit);
        let hour = units.iter().any(|unit| matches!(unit, Unit::Hour(_)));
        has(Unit::Year) == self.year.is_some()
            && has(Unit::Month) == self.month.is_some()
            && has(Unit::Week) == self.week.is_some()
            && has(Unit::Day) == self.day.is_some()
            && hour == self.hour.is_some()
            && (has(Unit::Second) || self.second.unwrap_or(0) == 0)
            && (has(Unit::Millisecond) || self.millisecond.unwrap_or(0) == 0)
    }

    /// Whether the calendar has it, and a field of the browser takes it. Each
    /// part of a field shows its number for the 31st of February too, but the
    /// page then has an empty value.
    fn exists(&self) -> bool {
        // The last ones a field takes.
        const LAST: (u32, u32, u32) = (275_760, 9, 13);
        const LAST_WEEK: (u32, u32) = (275_760, 37);
        let Some(year) = self.year else {
            return true;
        };
        if year == 0 {
            return false;
        }
        let leap = year % 4 == 0 && year % 100 != 0 || year % 400 == 0;
        if let Some(week) = self.week {
            // A year that begins or ends on a Thursday has 53.
            let last_day = |year: u32| (year + year / 4 - year / 100 + year / 400) % 7;
            let long = last_day(year) == 4 || last_day(year - 1) == 3;
            let weeks = if long { 53 } else { 52 };
            return week <= weeks && (year, week) <= LAST_WEEK;
        }
        let month = self.month.unwrap_or(1);
        let days = match month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        let day = self.day.unwrap_or(1);
        let clock = [self.hour, self.minute, self.second, self.millisecond];
        let midnight = clock.iter().all(|part| part.unwrap_or(0) == 0);
        let date = (year, month, day);
        day <= days && (date < LAST || date == LAST && midnight)
    }

    /// Reads the forms HTML gives a field's value: `2026-12-05`, `2026-12`,
    /// `2026-W07`, `09:30`, `09:30:15` and `2026-12-05T09:30`.
    fn read(text: &str) -> Option<Self> {
        let text = text.trim();
        let (date, time) = match text.split_once(['T', ' ']) {
            Some((date, time)) => (Some(date), Some(time)),
            None if text.contains(':') => (None, Some(text)),
            None => (Some(text), None),
        };
        let mut moment = Self::default();
        if let Some(date) = date {
            let mut parts = date.split('-');
            moment.year = Some(count(parts.next()?, 4..=6, 275_760).filter(|year| *year > 0)?);
            let second = parts.next()?;
            if let Some(week) = second.strip_prefix('W') {
                moment.week = Some(count(week, 2..=2, 53).filter(|week| *week > 0)?);
            } else {
                moment.month = Some(count(second, 2..=2, 12).filter(|month| *month > 0)?);
                if let Some(day) = parts.next() {
                    moment.day = Some(count(day, 2..=2, 31).filter(|day| *day > 0)?);
                }
            }
            if parts.next().is_some() {
                return None;
            }
        }
        if let Some(time) = time {
            if date.is_some() && moment.day.is_none() {
                return None;
            }
            let mut parts = time.split(':');
            moment.hour = Some(count(parts.next()?, 2..=2, 23)?);
            moment.minute = Some(count(parts.next()?, 2..=2, 59)?);
            if let Some(rest) = parts.next() {
                let (second, fraction) = rest.split_once('.').unwrap_or((rest, "0"));
                moment.second = Some(count(second, 2..=2, 59)?);
                let given = fraction.len();
                moment.millisecond =
                    Some(count(fraction, 1..=3, 999)? * 10u32.pow(3 - given as u32));
            }
            if parts.next().is_some() {
                return None;
            }
        }
        Some(moment)
    }

    /// The same, from the number each part shows.
    fn shown(parts: impl Iterator<Item = (Unit, u32)>) -> Self {
        let mut moment = Self::default();
        let mut half = None;
        for (unit, value) in parts {
            match unit {
                Unit::Year => moment.year = Some(value),
                Unit::Month => moment.month = Some(value),
                Unit::Week => moment.week = Some(value),
                Unit::Day => moment.day = Some(value),
                Unit::Hour(clock) => {
                    moment.hour = Some(match clock {
                        Clock::To11 | Clock::To12 => value % 12,
                        Clock::To23 => value,
                        Clock::To24 => value % 24,
                    });
                }
                Unit::Minute => moment.minute = Some(value),
                Unit::Second => moment.second = Some(value),
                Unit::Millisecond => moment.millisecond = Some(value),
                Unit::Half => half = Some(value),
            }
        }
        if half == Some(2) {
            moment.hour = moment.hour.map(|hour| hour + 12);
        }
        moment
    }

    /// In the forms `read` takes.
    fn write(&self) -> String {
        let mut text = String::new();
        if let Some(year) = self.year {
            text = format!("{year:04}");
            if let Some(week) = self.week {
                text.push_str(&format!("-W{week:02}"));
            }
            for part in [self.month, self.day].into_iter().flatten() {
                text.push_str(&format!("-{part:02}"));
            }
        }
        if let Some((hour, minute)) = self.hour.zip(self.minute) {
            if !text.is_empty() {
                text.push('T');
            }
            text.push_str(&format!("{hour:02}:{minute:02}"));
            if let Some(second) = self.second {
                text.push_str(&format!(":{second:02}"));
            }
            if let Some(fraction) = self.millisecond {
                text.push_str(&format!(".{fraction:03}"));
            }
        }
        text
    }

    /// What a part of this kind is given: its number, and how it is typed.
    fn part(&self, unit: Unit) -> Option<Part> {
        let (value, digits) = match unit {
            Unit::Year => (self.year?, 4),
            Unit::Month => (self.month?, 2),
            Unit::Week => (self.week?, 2),
            Unit::Day => (self.day?, 2),
            Unit::Hour(clock) => {
                let hour = self.hour?;
                let shown = match clock {
                    Clock::To11 => hour % 12,
                    Clock::To12 => (hour + 11) % 12 + 1,
                    Clock::To23 => hour,
                    Clock::To24 => (hour + 23) % 24 + 1,
                };
                (shown, 2)
            }
            Unit::Minute => (self.minute?, 2),
            Unit::Second => (self.second.unwrap_or(0), 2),
            Unit::Millisecond => (self.millisecond.unwrap_or(0), 3),
            Unit::Half => (self.hour? / 12 + 1, 1),
        };
        Some(Part {
            value,
            digits: format!("{value:0digits$}"),
        })
    }
}

/// What one part of a field is given.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Part {
    pub digits: String,
    pub value: u32,
}

/// One part of a field as the browser shows it now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shown {
    /// The smallest number it takes, when the browser said, and the largest.
    least: Option<u32>,
    most: u32,
    /// Its number, or `None` while it is empty.
    pub value: Option<u32>,
    /// What the browser calls it, when it does so in English.
    name: Option<&'static str>,
}
impl Shown {
    pub fn read(part: &impl Node) -> Self {
        let value = part.value_number().unwrap_or_default() as u32;
        // An empty part has the number 0 too, and says it with one digit.
        let filled = value > 0 || part.value_shown().is_some_and(|text| text.len() > 1);
        // The browser puts its own word in front of the field's name.
        let name = part.name();
        let word = name.split_whitespace().next().unwrap_or_default();
        Self {
            least: part.least().map(|least| least as u32),
            most: part.limit().unwrap_or_default() as u32,
            value: filled.then_some(value),
            name: NAMES.into_iter().find(|name| *name == word),
        }
    }
    /// Whether it takes one number only, or may, when that was not said.
    fn is_single(&self) -> bool {
        self.least.is_none_or(|least| least == self.most)
    }
}

/// The parts of a date or time field, in the order it shows them.
pub(super) fn segments<N: Node>(field: &N) -> Vec<N> {
    let mut stack = field.children();
    stack.reverse();
    let mut found = Vec::new();
    for _ in 0..PART_NODES {
        let Some(node) = stack.pop() else { break };
        if node.role().as_deref() == Some("AXIncrementor") {
            found.push(node);
            continue;
        }
        let mut children = node.children();
        children.reverse();
        stack.extend(children);
    }
    found
}

/// The orders a field shows a date in.
const DATES: [&[Unit]; 10] = [
    &[Unit::Year, Unit::Month, Unit::Day],
    &[Unit::Year, Unit::Day, Unit::Month],
    &[Unit::Month, Unit::Day, Unit::Year],
    &[Unit::Month, Unit::Year, Unit::Day],
    &[Unit::Day, Unit::Month, Unit::Year],
    &[Unit::Day, Unit::Year, Unit::Month],
    &[Unit::Year, Unit::Month],
    &[Unit::Month, Unit::Year],
    &[Unit::Year, Unit::Week],
    &[Unit::Week, Unit::Year],
];

/// The orders a field shows a time in.
fn times() -> Vec<Vec<Unit>> {
    let mut times = Vec::new();
    let rest = [Unit::Minute, Unit::Second, Unit::Millisecond];
    for clock in [Clock::To11, Clock::To12, Clock::To23, Clock::To24] {
        for length in 1..=rest.len() {
            let mut time = vec![Unit::Hour(clock)];
            time.extend(&rest[..length]);
            if matches!(clock, Clock::To23 | Clock::To24) {
                times.push(time);
            } else {
                times.push([&[Unit::Half], &time[..]].concat());
                times.push([&time[..], &[Unit::Half]].concat());
            }
        }
    }
    times
}

/// Whether a field can show `parts` for `units`. The browser narrows a part to
/// what the page's `min` and `max` leave of it, and does so for one part only
/// when they leave one number for the part above it.
fn fits(units: &[Unit], parts: &[Shown]) -> bool {
    let single = |wanted: &dyn Fn(Unit) -> bool| {
        units
            .iter()
            .zip(parts)
            .any(|(unit, part)| wanted(*unit) && part.is_single())
    };
    let is = |wanted: Unit| move |unit: Unit| unit == wanted;
    units.iter().zip(parts).all(|(unit, part)| {
        let (low, high) = unit.range();
        let inside = part
            .least
            .is_none_or(|least| least >= low && least <= part.most)
            && (low..=high).contains(&part.most);
        let whole = part.most == high && part.least.is_none_or(|least| least == low);
        let narrowed = || match unit {
            // A year below 1000 is typed with zeros in front, and what is as
            // small as a month is not taken for one.
            Unit::Year => part.most >= 1000,
            Unit::Month | Unit::Week => single(&is(Unit::Year)),
            Unit::Day => single(&is(Unit::Year)) && single(&is(Unit::Month)),
            Unit::Hour(_) => !units.contains(&Unit::Day) || single(&is(Unit::Day)),
            Unit::Minute => single(&|unit| matches!(unit, Unit::Hour(_))),
            Unit::Second => single(&is(Unit::Minute)),
            Unit::Millisecond => single(&is(Unit::Second)),
            Unit::Half => false,
        };
        part.name.is_none_or(|name| name == unit.name()) && inside && (whole || narrowed())
    })
}

/// Everything the parts of a field can be, in the order it shows them.
fn readings(parts: &[Shown]) -> Vec<Vec<Unit>> {
    let times = times();
    let days = DATES.iter().filter(|date| date.contains(&Unit::Day));
    let both = days.flat_map(|date| {
        times
            .iter()
            .flat_map(move |time| [[*date, time].concat(), [time, *date].concat()])
    });
    DATES
        .iter()
        .map(|date| date.to_vec())
        .chain(both)
        .chain(times.iter().cloned())
        .filter(|units| units.len() == parts.len() && fits(units, parts))
        .collect()
}

/// What `say` answers for every reading of a field, or `None` when it answers
/// with different things or there is no reading.
fn agreed<T: PartialEq>(readings: &[Vec<Unit>], say: impl Fn(&[Unit]) -> T) -> Option<T> {
    let mut said = readings.iter().map(|units| say(units));
    let first = said.next()?;
    said.all(|next| next == first).then_some(first)
}

/// What the parts of a field say together, as the page has it: nothing while one
/// of them is empty or when there is no such date, and `None` when they do not
/// say what they are.
fn told(parts: &[Shown]) -> Option<String> {
    let values = parts
        .iter()
        .map(|part| part.value)
        .collect::<Option<Vec<_>>>();
    agreed(&readings(parts), |units| {
        values.as_ref().map_or_else(String::new, |values| {
            let moment = Moment::shown(units.iter().copied().zip(values.iter().copied()));
            Some(moment)
                .filter(Moment::exists)
                .map_or_else(String::new, |moment| moment.write())
        })
    })
}

/// The value of a date or time field, or `None` when its parts do not say what
/// they are. What the browser says the field holds is then not it either.
pub(crate) fn moment(field: &impl Node) -> Option<String> {
    let parts = segments(field).iter().map(Shown::read).collect::<Vec<_>>();
    if parts.is_empty() {
        return field.value_text();
    }
    told(&parts)
}

/// The form of text a field with these parts takes.
fn form(units: &[Unit]) -> &'static str {
    let has = |unit: Unit| units.contains(&unit);
    match (has(Unit::Week), has(Unit::Day), has(Unit::Minute)) {
        (true, ..) => "a week, as 2026-W07",
        (_, true, true) => "a date and a time, as 2026-12-05T09:30",
        (_, true, false) => "a date, as 2026-12-05",
        (_, _, false) => "a month, as 2026-12",
        _ => "a time of 24 hours, as 09:30",
    }
}

/// What to type into each part of a date or time field so that it holds
/// `text`, or why nothing can be.
pub(super) fn parts(parts: &[Shown], text: &str) -> std::result::Result<Vec<Part>, String> {
    let readings = readings(parts);
    let moment = Moment::read(text);
    let typed = agreed(&readings, |units| {
        let moment = moment.as_ref().filter(|moment| moment.fills(units))?;
        units
            .iter()
            .map(|unit| moment.part(*unit))
            .collect::<Option<Vec<_>>>()
    });
    let form = typed.is_some().then(|| agreed(&readings, form)).flatten();
    match (typed.flatten(), form) {
        (Some(_), _) if !moment.is_some_and(|moment| moment.exists()) => Err(NO_DATE.to_owned()),
        (Some(typed), _) => Ok(typed),
        (None, Some(form)) => Err(format!(
            "This field takes {form}, in that form whatever order it shows its parts in. Nothing was typed."
        )),
        (None, None) => Err(UNTOLD.to_owned()),
    }
}

const UNTOLD: &str = "The page limits this field so far that its parts could not be told apart, such as the month from the day, so nothing was typed. Click a part of the field and set it with press ArrowUp or ArrowDown, then go to the next one with press Tab.";
const NO_DATE: &str = "The calendar has no such date, or it is past the last one a field takes, and the page would get an empty value for it. Nothing was typed.";

/// A color field's value as the page has it. The browser says it as `rgb` and
/// four numbers from 0 to 1.
pub(crate) fn hex(value: &str) -> String {
    let parts = value
        .strip_prefix("rgb ")
        .map(|rest| rest.split(' ').map(str::parse::<f64>).collect::<Vec<_>>());
    match parts.as_deref() {
        Some([Ok(red), Ok(green), Ok(blue), ..]) => {
            let [red, green, blue] =
                [red, green, blue].map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8);
            format!("#{red:02x}{green:02x}{blue:02x}")
        }
        _ => value.to_owned(),
    }
}

#[cfg(test)]
mod tests;
