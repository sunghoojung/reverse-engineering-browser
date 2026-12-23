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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    Year,
    Month,
    Week,
    Day,
    Hour,
    Minute,
    Second,
    Millisecond,
    /// Before or after noon.
    Half,
}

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
    /// The parts a field needs for all of it. Seconds count only when they say
    /// something.
    fn units(&self) -> Vec<Unit> {
        [
            (Unit::Year, self.year.is_some()),
            (Unit::Month, self.month.is_some()),
            (Unit::Week, self.week.is_some()),
            (Unit::Day, self.day.is_some()),
            (Unit::Hour, self.hour.is_some()),
            (Unit::Minute, self.minute.is_some()),
            (Unit::Second, self.second > Some(0)),
            (Unit::Millisecond, self.millisecond > Some(0)),
        ]
        .into_iter()
        .filter_map(|(unit, needed)| needed.then_some(unit))
        .collect()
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
    fn shown(parts: impl Iterator<Item = (Unit, u32, u32)>) -> Self {
        let mut moment = Self::default();
        let mut half = None;
        let mut hours = (0, 0);
        for (unit, most, value) in parts {
            let part = match unit {
                Unit::Year => &mut moment.year,
                Unit::Month => &mut moment.month,
                Unit::Week => &mut moment.week,
                Unit::Day => &mut moment.day,
                Unit::Hour => {
                    hours = (value, most);
                    &mut moment.hour
                }
                Unit::Minute => &mut moment.minute,
                Unit::Second => &mut moment.second,
                Unit::Millisecond => &mut moment.millisecond,
                Unit::Half => &mut half,
            };
            *part = Some(value);
        }
        if let Some(hour) = &mut moment.hour {
            *hour = match (half, hours) {
                (Some(half), (shown, _)) => shown % 12 + 12 * (half - 1).min(1),
                (None, (shown, 24)) => shown % 24,
                (None, (shown, _)) => shown,
            };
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
    fn part(&self, unit: Unit, most: u32, halves: bool) -> Option<Part> {
        let (value, digits) = match unit {
            Unit::Year => (self.year?, 4),
            Unit::Month => (self.month?, 2),
            Unit::Week => (self.week?, 2),
            Unit::Day => (self.day?, 2),
            Unit::Hour => {
                let hour = self.hour?;
                let shown = match (halves, most) {
                    (_, 11) => hour % 12,
                    (true, _) | (_, 12) => (hour + 11) % 12 + 1,
                    (false, 24) => (hour + 23) % 24 + 1,
                    (false, _) => hour,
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
    /// The largest number it takes.
    pub most: u32,
    /// Its number, or `None` while it is empty.
    pub value: Option<u32>,
}
impl Shown {
    pub fn read(part: &impl Node) -> Self {
        let value = part.value_number().unwrap_or_default() as u32;
        // An empty part has the number 0 too, and says it with one digit.
        let filled = value > 0 || part.value_shown().is_some_and(|text| text.len() > 1);
        Self {
            most: part.limit().unwrap_or_default() as u32,
            value: filled.then_some(value),
        }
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

/// What the parts of a field say together: nothing while one of them is empty,
/// as the page has it, and `None` when they do not say what they are.
fn told(parts: &[Shown]) -> Option<String> {
    let most = parts.iter().map(|part| part.most).collect::<Vec<_>>();
    let units = units(&most, &Moment::default()).filter(|units| !units.is_empty())?;
    let values = parts
        .iter()
        .map(|part| part.value)
        .collect::<Option<Vec<_>>>();
    Some(values.map_or_else(String::new, |values| {
        let parts = units.into_iter().zip(most).zip(values);
        Moment::shown(parts.map(|((unit, most), value)| (unit, most, value))).write()
    }))
}

/// The value of a date or time field.
pub(crate) fn moment(field: &impl Node) -> Option<String> {
    let parts = segments(field).iter().map(Shown::read).collect::<Vec<_>>();
    told(&parts).or_else(|| field.value_text())
}

/// What each part of a field is, from the largest number it takes, in the
/// order it shows them. A field with a `min` and a `max` can narrow one part,
/// which is then the one left over.
fn units(most: &[u32], moment: &Moment) -> Option<Vec<Unit>> {
    let mut found: Vec<Option<Unit>> = Vec::new();
    for (index, limit) in most.iter().enumerate() {
        found.push(match limit {
            2 => Some(Unit::Half),
            999 => Some(Unit::Millisecond),
            1000.. => Some(Unit::Year),
            52 | 53 => Some(Unit::Week),
            28..=31 => Some(Unit::Day),
            // Its minutes always follow an hour.
            12 if most.get(index + 1) == Some(&59) => Some(Unit::Hour),
            12 => Some(Unit::Month),
            11 | 23 | 24 => Some(Unit::Hour),
            59 if found.contains(&Some(Unit::Minute)) => Some(Unit::Second),
            59 => Some(Unit::Minute),
            _ => None,
        });
    }
    let missing = moment
        .units()
        .into_iter()
        .filter(|unit| !found.contains(&Some(*unit)))
        .collect::<Vec<_>>();
    match (
        &missing[..],
        found.iter().filter(|unit| unit.is_none()).count(),
    ) {
        ([], 0) => {}
        ([unit], 1) => {
            let left = found.iter_mut().find(|unit| unit.is_none())?;
            *left = Some(*unit);
        }
        _ => return None,
    }
    let units = found.into_iter().collect::<Option<Vec<_>>>()?;
    let once = (1..units.len()).all(|index| !units[..index].contains(&units[index]));
    once.then_some(units)
}

/// The form of text a field with these parts takes.
fn form(most: &[u32]) -> &'static str {
    let any = |range: std::ops::RangeInclusive<u32>| most.iter().any(|limit| range.contains(limit));
    match (
        any(1000..=u32::MAX),
        any(52..=53),
        any(28..=31),
        any(59..=59),
    ) {
        (true, true, ..) => "a week, as 2026-W07",
        (true, _, true, true) => "a date and a time, as 2026-12-05T09:30",
        (true, _, true, false) => "a date, as 2026-12-05",
        (true, ..) => "a month, as 2026-12",
        _ => "a time of 24 hours, as 09:30",
    }
}

/// What to type into each part of a date or time field so that it holds
/// `text`, or why nothing can be.
pub(super) fn parts(most: &[u32], text: &str) -> std::result::Result<Vec<Part>, String> {
    let split = || {
        let moment = Moment::read(text)?;
        let units = units(most, &moment)?;
        let halves = units.contains(&Unit::Half);
        units
            .iter()
            .zip(most)
            .map(|(unit, most)| moment.part(*unit, *most, halves))
            .collect::<Option<Vec<_>>>()
    };
    split().ok_or_else(|| {
        format!(
            "This field takes {}, in that form whatever order it shows its parts in. Nothing was typed.",
            form(most)
        )
    })
}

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
mod tests {
    use super::*;

    fn typed(most: &[u32], text: &str) -> Vec<String> {
        parts(most, text)
            .unwrap()
            .into_iter()
            .map(|part| part.digits)
            .collect()
    }

    #[test]
    fn a_date_is_typed_part_by_part_in_the_order_the_field_shows() {
        const YEAR: u32 = 275_760;
        assert_eq!(typed(&[12, 31, YEAR], "2026-12-05"), ["12", "05", "2026"]);
        assert_eq!(typed(&[31, 12, YEAR], "2026-12-05"), ["05", "12", "2026"]);
        assert_eq!(typed(&[YEAR, 12, 31], "2026-12-05"), ["2026", "12", "05"]);
        assert_eq!(typed(&[12, YEAR], "2026-11"), ["11", "2026"]);
        assert_eq!(typed(&[53, YEAR], "2026-W07"), ["07", "2026"]);
        // Twelve hours with a half of the day, and twenty-four without.
        assert_eq!(typed(&[12, 59, 2], "09:30"), ["09", "30", "1"]);
        assert_eq!(typed(&[12, 59, 2], "00:05"), ["12", "05", "1"]);
        assert_eq!(typed(&[12, 59, 2], "12:05"), ["12", "05", "2"]);
        assert_eq!(typed(&[2, 12, 59], "23:59"), ["2", "11", "59"]);
        assert_eq!(typed(&[23, 59], "23:59"), ["23", "59"]);
        assert_eq!(typed(&[24, 59], "00:10"), ["24", "10"]);
        assert_eq!(typed(&[23, 59, 59], "09:30"), ["09", "30", "00"]);
        assert_eq!(
            typed(&[23, 59, 59, 999], "09:30:15.25"),
            ["09", "30", "15", "250"]
        );
        // Both, and with the time first, as some languages show it.
        let both = "2026-12-05T09:30";
        assert_eq!(
            typed(&[12, 31, YEAR, 12, 59, 2], both),
            ["12", "05", "2026", "09", "30", "1"]
        );
        assert_eq!(
            typed(&[23, 59, 31, 12, YEAR], both),
            ["09", "30", "05", "12", "2026"]
        );
        // A limit of the page narrows a part, which is then the one left over.
        assert_eq!(typed(&[17, 59], "09:30"), ["09", "30"]);
        assert_eq!(typed(&[12, 20, 2026], "2026-12-05"), ["12", "05", "2026"]);
        assert_eq!(parts(&[12, 59, 2], "15:00").unwrap()[0].value, 3);
    }

    #[test]
    fn a_field_says_what_its_parts_show() {
        const YEAR: u32 = 275_760;
        // What is typed into the parts is what they say together.
        for (most, text) in [
            (&[12, 31, YEAR][..], "2026-12-05"),
            (&[31, 12, YEAR], "0987-01-31"),
            (&[12, YEAR], "2026-11"),
            (&[YEAR, 53], "2026-W07"),
            (&[12, 59, 2], "09:30"),
            (&[12, 59, 2], "00:00"),
            (&[12, 59, 2], "12:05"),
            (&[2, 11, 59], "12:05"),
            (&[2, 11, 59], "23:59"),
            (&[23, 59], "00:00"),
            (&[24, 59], "00:10"),
            (&[23, 59, 59], "09:30:15"),
            (&[23, 59, 59, 999], "09:30:00.250"),
            (&[12, 31, YEAR, 12, 59, 2], "2026-12-05T15:30"),
        ] {
            let shown = parts(most, text)
                .unwrap()
                .iter()
                .zip(most)
                .map(|(part, most)| Shown {
                    most: *most,
                    value: Some(part.value),
                })
                .collect::<Vec<_>>();
            assert_eq!(told(&shown).as_deref(), Some(text));
            let mut partly = shown.clone();
            partly[1].value = None;
            assert_eq!(told(&partly).as_deref(), Some(""));
        }
        // Parts that do not say what they are, and a field without any.
        let unknown = Shown {
            most: 17,
            value: Some(3),
        };
        assert_eq!(told(&[unknown]), None);
        assert_eq!(told(&[]), None);
    }

    #[test]
    fn text_that_is_no_value_of_the_field_is_refused_with_its_form() {
        const YEAR: u32 = 275_760;
        for (most, text, form) in [
            (&[12, 31, YEAR][..], "12/05/2026", "2026-12-05"),
            (&[12, 31, YEAR], "2026-13-05", "2026-12-05"),
            (&[12, 31, YEAR], "2026-12", "2026-12-05"),
            (&[12, 31, YEAR], "2026-12-05T09:30", "2026-12-05"),
            (&[12, 59, 2], "9:30", "09:30"),
            (&[12, 59, 2], "9:30 AM", "09:30"),
            (&[23, 59], "24:00", "09:30"),
            (&[23, 59], "09:30:15", "09:30"),
            (&[12, YEAR], "2026-W07", "2026-12"),
            (&[53, YEAR], "2026-12", "2026-W07"),
            (&[12, 31, YEAR, 23, 59], "2026-12-05", "2026-12-05T09:30"),
            // Parts that cannot be told apart are not guessed at.
            (&[17, 20], "09:30", "09:30"),
        ] {
            let said = parts(most, text).unwrap_err();
            assert!(
                said.contains(form) && said.contains("Nothing was typed"),
                "{said}"
            );
        }
    }

    #[test]
    fn a_color_reads_as_the_page_has_it() {
        assert_eq!(hex("rgb 0.00000 0.00000 0.00000 1"), "#000000");
        assert_eq!(hex("rgb 1.00000 0.50196 0.00000 1"), "#ff8000");
        assert_eq!(hex("something else"), "something else");
    }
}
