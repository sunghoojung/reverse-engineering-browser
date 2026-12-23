//! The parts of a field are made here as Blink makes them, from a `min` and a
//! `max` and the order of a language, and never from what `readings` says. So a
//! part taken for another one shows.
use super::*;

/// What Blink's `DateTimeEditBuilder` builds for a field that shows the parts
/// of `format`, by the letters of a date pattern: `M` a month as a number, `L`
/// as a word, `d`, `y`, `w`, the hours `K` 0 to 11, `h` 1 to 12, `H` 0 to 23
/// and `k` 1 to 24, `m`, `s`, `S` and `a`.
fn field(format: &str, min: &str, max: &str) -> Vec<Shown> {
    let limits = Moment::read(min).zip(Moment::read(max));
    assert_eq!(limits.is_some(), !min.is_empty(), "{min} {max}");
    // A part that both limits have, as the pair of its numbers there.
    let both = |part: fn(&Moment) -> Option<u32>| {
        limits
            .as_ref()
            .and_then(|(min, max)| part(min).zip(part(max)))
            .filter(|(least, most)| least <= most)
    };
    let one = |(least, most): (u32, u32)| least == most;
    let same_year = both(|moment| moment.year).is_some_and(one);
    let same_month = same_year && both(|moment| moment.month).is_some_and(one);
    let clock = !format.contains('y');
    let day = both(|moment| moment.day)
        .filter(|_| same_month)
        .unwrap_or((1, 31));
    let hour = both(|moment| moment.hour)
        .filter(|_| clock || one(day))
        .unwrap_or((0, 23));
    let minute = both(|moment| moment.minute)
        .filter(|_| one(hour))
        .unwrap_or((0, 59));
    let second = both(|moment| Some(moment.second.unwrap_or(0)))
        .filter(|_| one(minute))
        .unwrap_or((0, 59));
    let millisecond = both(|moment| Some(moment.millisecond.unwrap_or(0)))
        .filter(|_| one(second))
        .unwrap_or((0, 999));
    let year = limits.as_ref().map_or((1, 275_760), |(min, max)| {
        (min.year.unwrap_or(1), max.year.unwrap_or(275_760))
    });
    // A range of twelve hours says nothing once it goes past noon.
    let half_of = |first: u32| {
        match hour {
            (least, most) if most < 12 => Some((least, most)),
            (least, most) if least >= 12 => Some((least - 12, most - 12)),
            _ => None,
        }
        .map(|(least, most)| {
            let at = |hour: u32| if hour == 0 && first == 1 { 12 } else { hour };
            (at(least), at(most))
        })
        .filter(|(least, most)| least <= most)
        .unwrap_or((first, first + 11))
    };
    let last = |hour: u32| if hour == 0 { 24 } else { hour };
    let day_of_24 = Some((last(hour.0), last(hour.1)))
        .filter(|(least, most)| least <= most)
        .unwrap_or((1, 24));
    format
        .chars()
        .map(|letter| {
            let (least, most) = match letter {
                'y' => year,
                'M' => both(|moment| moment.month)
                    .filter(|_| same_year)
                    .unwrap_or((1, 12)),
                'L' => (1, 12),
                'w' => both(|moment| moment.week)
                    .filter(|_| same_year)
                    .unwrap_or((1, 53)),
                'd' => day,
                'K' => half_of(0),
                'h' => half_of(1),
                'H' => hour,
                'k' => day_of_24,
                'm' => minute,
                's' => second,
                'S' => millisecond,
                'a' => (1, 2),
                _ => unreachable!("{letter}"),
            };
            Shown {
                least: Some(least),
                most,
                value: None,
                name: None,
            }
        })
        .collect()
}

/// What a person types into the parts of `format` for `text`.
fn by_hand(format: &str, text: &str) -> Vec<String> {
    let moment = Moment::read(text).unwrap();
    let hour = moment.hour.unwrap_or_default();
    format
        .chars()
        .map(|letter| match letter {
            'y' => format!("{:04}", moment.year.unwrap()),
            'M' | 'L' => format!("{:02}", moment.month.unwrap()),
            'w' => format!("{:02}", moment.week.unwrap()),
            'd' => format!("{:02}", moment.day.unwrap()),
            'K' => format!("{:02}", hour % 12),
            'h' => format!("{:02}", (hour + 11) % 12 + 1),
            'H' => format!("{hour:02}"),
            'k' => format!("{:02}", if hour == 0 { 24 } else { hour }),
            'm' => format!("{:02}", moment.minute.unwrap()),
            's' => format!("{:02}", moment.second.unwrap_or(0)),
            'S' => format!("{:03}", moment.millisecond.unwrap_or(0)),
            'a' => if hour < 12 { "1" } else { "2" }.to_owned(),
            _ => unreachable!("{letter}"),
        })
        .collect()
}

fn digits(
    parts: std::result::Result<Vec<Part>, String>,
) -> std::result::Result<Vec<String>, String> {
    parts.map(|parts| parts.into_iter().map(|part| part.digits).collect())
}

/// The field once it holds `text`.
fn holding(format: &str, mut field: Vec<Shown>, text: &str) -> Vec<Shown> {
    for (part, digits) in field.iter_mut().zip(by_hand(format, text)) {
        part.value = digits.parse().ok();
    }
    field
}

/// What is typed into the parts of a field with no name for them, and that the
/// field then reads as the same.
fn typed(format: &str, min: &str, max: &str, text: &str) -> Vec<String> {
    let field = field(format, min, max);
    let typed = digits(parts(&field, text)).unwrap_or_else(|said| panic!("{format} {min}: {said}"));
    assert_eq!(typed, by_hand(format, text), "{format} {min} {max}");
    let holding = holding(format, field, text);
    assert_eq!(
        told(&holding).as_deref(),
        Some(text),
        "{format} {min} {max}"
    );
    let mut partly = holding;
    partly[1].value = None;
    assert_eq!(told(&partly).as_deref(), Some(""));
    typed
}

#[test]
fn a_date_is_typed_part_by_part_in_the_order_the_field_shows() {
    let free = |format: &str, text: &str| typed(format, "", "", text);
    assert_eq!(free("Mdy", "2026-12-05"), ["12", "05", "2026"]);
    assert_eq!(free("dMy", "0987-01-31"), ["31", "01", "0987"]);
    assert_eq!(free("yMd", "2026-12-05"), ["2026", "12", "05"]);
    assert_eq!(free("Ly", "2026-11"), ["11", "2026"]);
    assert_eq!(free("wy", "2026-W07"), ["07", "2026"]);
    // Twelve hours with a half of the day, and twenty-four without.
    assert_eq!(free("hma", "09:30"), ["09", "30", "1"]);
    assert_eq!(free("hma", "00:05"), ["12", "05", "1"]);
    assert_eq!(free("hma", "12:05"), ["12", "05", "2"]);
    assert_eq!(free("aKm", "12:05"), ["2", "00", "05"]);
    assert_eq!(free("ahm", "23:59"), ["2", "11", "59"]);
    assert_eq!(free("Hm", "23:59"), ["23", "59"]);
    assert_eq!(free("km", "00:10"), ["24", "10"]);
    assert_eq!(free("Hms", "09:30:15"), ["09", "30", "15"]);
    assert_eq!(free("HmsS", "09:30:15.250"), ["09", "30", "15", "250"]);
    assert_eq!(
        digits(parts(&field("Hms", "", ""), "09:30")).unwrap(),
        ["09", "30", "00"]
    );
    // Both, and with the time first, as some languages show it.
    let both = "2026-12-05T09:30";
    assert_eq!(free("Mdyhma", both), ["12", "05", "2026", "09", "30", "1"]);
    assert_eq!(free("HmdMy", both), ["09", "30", "05", "12", "2026"]);
}

/// With a `min` and a `max` close together a last month of 11 passed for an
/// hour, and a last day of 24 did: the date was refused with the form it was
/// in, and the field read as another one.
#[test]
fn a_field_the_page_limits_is_read_by_what_its_parts_can_be_together() {
    for (format, min, max, text) in [
        ("Mdy", "2026-01-01", "2026-11-30", "2026-11-05"),
        ("dMy", "2026-01-01", "2026-11-30", "2026-11-05"),
        ("Mdy", "2026-01-01", "2026-02-28", "2026-02-05"),
        ("Mdy", "2026-12-01", "2026-12-24", "2026-12-05"),
        ("Mdy", "2026-12-01", "2026-12-12", "2026-12-05"),
        ("yMd", "2026-02-02", "2026-02-02", "2026-02-02"),
        ("dMy", "2020-03-04", "2030-05-06", "2026-12-05"),
        ("My", "2025-02", "2027-11", "2026-11"),
        ("Ly", "2025-02", "2027-11", "2026-11"),
        ("hma", "13:00", "14:00", "14:00"),
        ("ahm", "13:00", "14:00", "14:00"),
        ("Hm", "08:00", "12:00", "09:00"),
        ("Hm", "09:15", "09:45", "09:30"),
        ("hma", "22:00", "02:00", "23:30"),
        ("hma", "08:00", "17:00", "09:30"),
        (
            "dMyHm",
            "2026-12-31T08:00",
            "2026-12-31T17:00",
            "2026-12-31T09:30",
        ),
        (
            "Mdyhma",
            "2026-12-01T08:00",
            "2026-12-24T17:00",
            "2026-12-05T15:30",
        ),
    ] {
        typed(format, min, max, text);
    }
}

/// Where the parts can be two things, the one that is typed is never the wrong
/// one, and the field never reads as another date.
#[test]
fn what_a_part_is_is_never_guessed() {
    let dates = [
        "2026-01-01",
        "2026-02-02",
        "2026-02-11",
        "2026-02-24",
        "2026-11-02",
        "2026-11-11",
        "2026-12-12",
        "2026-12-31",
        "2027-03-01",
    ];
    let clocks = [
        "00:00", "00:30", "01:00", "02:02", "09:09", "11:59", "12:00", "13:00", "23:59",
    ];
    let mut told_apart = 0;
    let mut refused = 0;
    let mut check = |format: &str, texts: &[String]| {
        for min in texts {
            for max in texts.iter().filter(|max| *max >= min) {
                for text in texts.iter().filter(|text| (min..=max).contains(text)) {
                    let field = field(format, min, max);
                    match digits(parts(&field, text)) {
                        Ok(typed) => {
                            assert_eq!(typed, by_hand(format, text), "{format} {min} {max}");
                            told_apart += 1;
                        }
                        Err(said) => {
                            assert_eq!(said, UNTOLD, "{format} {min} {max} {text}");
                            refused += 1;
                        }
                    }
                    if let Some(told) = told(&holding(format, field, text)) {
                        assert_eq!(told, *text, "{format} {min} {max}");
                    }
                }
            }
        }
    };
    let owned = |texts: &[&str]| {
        texts
            .iter()
            .map(|text| (*text).to_owned())
            .collect::<Vec<_>>()
    };
    for format in ["Mdy", "dMy", "yMd", "ydM"] {
        check(format, &owned(&dates));
    }
    let months = dates.map(|date| date[..7].to_owned());
    for format in ["My", "Ly", "yM"] {
        check(format, &months);
    }
    let weeks = ["2026-W01", "2026-W02", "2026-W11", "2026-W12", "2026-W53"];
    check("wy", &owned(&weeks));
    for format in ["hma", "ahm", "aKm", "Kma", "Hm", "km"] {
        check(format, &owned(&clocks));
    }
    let both = dates
        .iter()
        .flat_map(|date| ["00:30", "02:02", "13:00"].map(|time| format!("{date}T{time}")))
        .collect::<Vec<_>>();
    for format in ["Mdyhma", "dMyHm", "HmyMd", "yMdaKm"] {
        check(format, &both);
    }
    assert!(told_apart > refused * 5, "{told_apart} {refused}");
}

/// Blink puts the parts together, finds no such date and gives the page an
/// empty value, while every part still shows its number.
#[test]
fn a_date_the_calendar_does_not_have_is_neither_typed_nor_read() {
    let of = |format: &'static str, texts: &[&'static str]| {
        texts
            .iter()
            .map(move |text| (format, *text))
            .collect::<Vec<_>>()
    };
    let none = [
        of(
            "Mdy",
            &["2026-02-29", "2026-02-31", "2026-04-31", "1900-02-29"],
        ),
        of(
            "dMy",
            &["2025-02-29", "2026-06-31", "2026-09-31", "2026-11-31"],
        ),
        // A date field ends in the middle of a month.
        of("yMd", &["275760-09-14", "275760-10-01", "275760-12-31"]),
        of("wy", &["2025-W53", "2027-W53", "2024-W53", "275760-W38"]),
        of("My", &["275760-10"]),
        of("MdyHm", &["2026-04-31T09:30", "275760-09-13T00:01"]),
    ];
    for (format, text) in none.concat() {
        let field = field(format, "", "");
        assert_eq!(parts(&field, text).unwrap_err(), NO_DATE, "{text}");
        let told = told(&holding(format, field, text));
        assert_eq!(told.as_deref(), Some(""), "{text}");
    }
    let known = [
        of(
            "Mdy",
            &["2024-02-29", "2000-02-29", "2026-02-28", "2026-12-31"],
        ),
        of("yMd", &["275760-09-13", "0001-01-01"]),
        // These years have 53 weeks, and no others from 2015 to 2032.
        of("wy", &["2015-W53", "2020-W53", "2026-W53", "2032-W53"]),
        of("wy", &["2027-W52", "275760-W37", "0001-W01"]),
        of("My", &["275760-09"]),
        of("MdyHm", &["275760-09-13T00:00", "2024-02-29T23:59"]),
    ];
    for (format, text) in known.concat() {
        let field = field(format, "", "");
        let typed = digits(parts(&field, text));
        assert_eq!(typed.unwrap(), by_hand(format, text), "{text}");
        let told = told(&holding(format, field, text));
        assert_eq!(told.as_deref(), Some(text), "{text}");
    }
    let long = (2015..=2032)
        .filter(|year| parts(&field("wy", "", ""), &format!("{year}-W53")).is_ok())
        .collect::<Vec<_>>();
    assert_eq!(long, [2015, 2020, 2026, 2032]);
    // A part can show a zero before it is filled.
    let shown = |value| Shown {
        least: Some(1),
        most: 275_760,
        value: Some(value),
        name: Some("Year"),
    };
    let mut week = field("wy", "", "");
    week[0].value = Some(1);
    week[1] = shown(0);
    assert_eq!(told(&week).as_deref(), Some(""));
}

#[test]
fn a_part_the_browser_names_is_what_it_says() {
    // One day of the fifth of July, or of the seventh of May.
    let mut parts_of_it = field("Mdy", "2026-05-07", "2026-05-07");
    assert_eq!(parts(&parts_of_it, "2026-05-07").unwrap_err(), UNTOLD);
    // The arrows to the side do nothing in a field that runs from the right.
    assert!(UNTOLD.contains("press Tab") && !UNTOLD.contains("ArrowRight"));
    assert_eq!(
        told(&holding("Mdy", parts_of_it.clone(), "2026-05-07")),
        None
    );
    for (part, name) in parts_of_it.iter_mut().zip(["Month", "Day", "Year"]) {
        part.name = Some(name);
    }
    assert_eq!(
        digits(parts(&parts_of_it, "2026-05-07")).unwrap(),
        ["05", "07", "2026"]
    );
    assert_eq!(
        told(&holding("Mdy", parts_of_it, "2026-05-07")).as_deref(),
        Some("2026-05-07")
    );
}

#[test]
fn parts_that_say_nothing_of_themselves_have_no_value() {
    let unknown = Shown {
        least: Some(3),
        most: 17,
        value: Some(3),
        name: None,
    };
    assert_eq!(told(&[unknown]), None);
    assert_eq!(told(&[]), None);
    assert_eq!(parts(&[unknown, unknown], "09:30").unwrap_err(), UNTOLD);
}

#[test]
fn text_that_is_no_value_of_the_field_is_refused_with_its_form() {
    for (format, text, form) in [
        ("Mdy", "12/05/2026", "2026-12-05"),
        ("Mdy", "2026-13-05", "2026-12-05"),
        ("Mdy", "2026-12", "2026-12-05"),
        ("Mdy", "2026-12-05T09:30", "2026-12-05"),
        ("hma", "9:30", "09:30"),
        ("hma", "9:30 AM", "09:30"),
        ("Hm", "24:00", "09:30"),
        ("Hm", "09:30:15", "09:30"),
        ("Ly", "2026-W07", "2026-12"),
        ("wy", "2026-12", "2026-W07"),
        ("MdyHm", "2026-12-05", "2026-12-05T09:30"),
    ] {
        let said = parts(&field(format, "", ""), text).unwrap_err();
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
