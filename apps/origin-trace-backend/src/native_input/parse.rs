//! Input requests: their targets, validation and how a target resolves to
//! a point, before anything platform specific runs.
use super::*;
use crate::count_text::plural;

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Viewport points from the page's top-left corner.
    Point(f64, f64),
    Element {
        role: Option<String>,
        name: Option<String>,
        nth: Option<usize>,
    },
    /// An element ref from the latest page snapshot (`browser_page`).
    Ref(u64),
}

impl Target {
    /// Whether a control with this role and name is one that is asked for.
    pub(super) fn names(&self, role: &str, name: &str) -> bool {
        let Self::Element {
            role: asked,
            name: part,
            ..
        } = self
        else {
            return false;
        };
        asked.as_deref().is_none_or(|asked| asked == role)
            && part
                .as_ref()
                .is_none_or(|part| name.to_lowercase().contains(&part.to_lowercase()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    List,
    Click {
        target: Target,
        count: u8,
    },
    /// Rests the pointer on `target` without a click.
    Hover {
        target: Target,
    },
    /// `target` clicks that element first; `clear` selects the field's text
    /// and deletes it before typing; `submit` presses Enter after.
    Type {
        text: String,
        target: Option<u64>,
        clear: bool,
        submit: bool,
    },
    Press(&'static str, u16),
    /// With `target`, scrolls that element into view instead of by an amount.
    Scroll {
        dx: i32,
        dy: i32,
        target: Option<u64>,
    },
}

/// Which operation an input request came through. `session_action` keeps
/// its original fields; `browser_action` adds element refs and typing
/// options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    Session,
    Browser,
}

/// An element ref as `browser_page` writes it: `e` and a decimal number.
pub fn parse_ref(value: &Value) -> Result<u64> {
    value
        .as_str()
        .and_then(|text| text.strip_prefix('e'))
        .filter(|digits| {
            (1..=9).contains(&digits.len())
                && !digits.starts_with('0')
                && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
        .and_then(|digits| digits.parse().ok())
        .ok_or_else(|| {
            Error::bad("ref must be an element ref such as e12 from get_browser_snapshot")
        })
}

/// Text to type or to answer a prompt with. Line breaks and other controls
/// are keys with meaning; those are for press.
pub fn parse_text(value: &Value, least: usize) -> Result<String> {
    value
        .as_str()
        .filter(|text| {
            (least..=MAX_TEXT).contains(&text.chars().count())
                && !text.chars().any(char::is_control)
        })
        .map(str::to_owned)
        .ok_or_else(|| {
            Error::bad(format!(
                "text must be {least} to {MAX_TEXT} characters without line breaks or control characters"
            ))
        })
}

fn keys(request: &Value, allowed: &[&str]) -> Result<()> {
    let object = request
        .as_object()
        .ok_or_else(|| Error::bad("Session action must be an object"))?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::bad(format!(
            "{key} is not a field of this input action"
        )));
    }
    Ok(())
}

fn coordinate(value: &Value, label: &str) -> Result<f64> {
    value
        .as_f64()
        .filter(|n| n.is_finite() && (0.0..=MAX_COORDINATE).contains(n))
        .ok_or_else(|| Error::bad(format!("{label} must be a viewport coordinate")))
}

/// What a click or a hover is for: exactly one of a ref, a point and a role or
/// name.
fn parse_target(request: &Value, browser: bool) -> Result<Target> {
    let point = request.get("x").is_some() || request.get("y").is_some();
    let element = ["role", "name", "nth"]
        .iter()
        .any(|key| request.get(*key).is_some());
    let by_ref = request.get("ref").is_some();
    match (point, element, by_ref) {
        (false, false, true) => parse_ref(&request["ref"]).map(Target::Ref),
        (true, false, false) => Ok(Target::Point(
            coordinate(&request["x"], "x")?,
            coordinate(&request["y"], "y")?,
        )),
        (false, true, false) => {
            let role = request["role"].as_str().map(str::to_owned);
            if request.get("role").is_some()
                && !role.as_deref().is_some_and(|role| {
                    role == OPTION || ROLES.iter().any(|(_, _, short)| *short == role)
                })
            {
                return Err(Error::bad("role must be a control role from list_inputs"));
            }
            let name = request["name"].as_str().map(str::to_owned);
            if request.get("name").is_some()
                && !name
                    .as_deref()
                    .is_some_and(|name| (1..=200).contains(&name.chars().count()))
            {
                return Err(Error::bad("name must be 1 to 200 characters"));
            }
            if role.is_none() && name.is_none() {
                return Err(Error::bad("nth needs a role or name"));
            }
            let nth = match request.get("nth") {
                None => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .filter(|n| *n < MAX_ELEMENTS as u64)
                        .ok_or_else(|| Error::bad("nth must be below 200"))?
                        as usize,
                ),
            };
            Ok(Target::Element { role, name, nth })
        }
        _ if browser => Err(Error::bad(
            "It needs exactly one of: ref from get_browser_snapshot, x and y, or a role or name",
        )),
        _ => Err(Error::bad(
            "Click needs either x and y, or a role or name from list_inputs",
        )),
    }
}

/// Validates a `session_action` input action before anything platform
/// specific runs.
pub fn parse(request: &Value) -> Result<Input> {
    parse_on(request, Surface::Session)
}

/// Validates an input action from either operation.
pub fn parse_on(request: &Value, surface: Surface) -> Result<Input> {
    let browser = surface == Surface::Browser;
    match request["action"].as_str() {
        Some("list_inputs") if !browser => {
            keys(request, &["action"])?;
            Ok(Input::List)
        }
        Some("click") => {
            let mut allowed = vec!["action", "x", "y", "role", "name", "nth", "count"];
            if browser {
                allowed.push("ref");
            }
            keys(request, &allowed)?;
            let target = parse_target(request, browser)?;
            let count = match request.get("count") {
                None => 1,
                Some(value) => match value.as_u64() {
                    Some(1) => 1,
                    Some(2) => 2,
                    _ => return Err(Error::bad("count must be 1 or 2")),
                },
            };
            Ok(Input::Click { target, count })
        }
        Some("hover") if browser => {
            keys(request, &["action", "ref", "x", "y", "role", "name", "nth"])?;
            parse_target(request, browser).map(|target| Input::Hover { target })
        }
        Some("type") => {
            if browser {
                keys(request, &["action", "text", "ref", "clear", "submit"])?;
            } else {
                keys(request, &["action", "text"])?;
            }
            let text = parse_text(&request["text"], 1)?;
            let flag = |key: &str| match request.get(key) {
                None => Ok(false),
                Some(Value::Bool(value)) => Ok(*value),
                Some(_) => Err(Error::bad(format!("{key} must be true or false"))),
            };
            Ok(Input::Type {
                text,
                target: match request.get("ref") {
                    None => None,
                    Some(value) => Some(parse_ref(value)?),
                },
                clear: flag("clear")?,
                submit: flag("submit")?,
            })
        }
        Some("press") => {
            keys(request, &["action", "key"])?;
            let name = request["key"].as_str().unwrap_or("");
            KEYS.iter()
                .find(|(key, _)| *key == name)
                .map(|(key, code)| Input::Press(key, *code))
                .ok_or_else(|| {
                    Error::bad(format!(
                        "key must be one of {}",
                        KEYS.iter()
                            .map(|(key, _)| *key)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })
        }
        Some("scroll") => {
            if browser {
                keys(request, &["action", "dx", "dy", "ref"])?;
                if request.get("ref").is_some() {
                    if request.get("dx").is_some() || request.get("dy").is_some() {
                        return Err(Error::bad("Scroll takes either ref or dx and dy"));
                    }
                    return Ok(Input::Scroll {
                        dx: 0,
                        dy: 0,
                        target: Some(parse_ref(&request["ref"])?),
                    });
                }
            } else {
                keys(request, &["action", "dx", "dy"])?;
            }
            let amount = |key: &str| match request.get(key) {
                None => Ok(0),
                Some(value) => value
                    .as_i64()
                    .filter(|n| n.abs() <= MAX_SCROLL)
                    .map(|n| n as i32)
                    .ok_or_else(|| Error::bad(format!("{key} must be within 10000 points"))),
            };
            let (dx, dy) = (amount("dx")?, amount("dy")?);
            if dx == 0 && dy == 0 {
                return Err(Error::bad("Scroll needs a nonzero dx or dy"));
            }
            Ok(Input::Scroll {
                dx,
                dy,
                target: None,
            })
        }
        _ => Err(Error::bad("Input action is invalid")),
    }
}

/// The screen point to click and, for a named control, its index. A point
/// outside the page viewport is refused.
pub fn resolve(listing: &Listing, target: &Target) -> Result<((f64, f64), Option<usize>)> {
    match target {
        Target::Point(x, y) => {
            let point = (listing.viewport.x + x, listing.viewport.y + y);
            if !listing.viewport.contains(point.0, point.1) {
                return Err(Error::bad(format!(
                    "({x}, {y}) is outside the {}x{} page viewport. No input was sent.",
                    listing.viewport.width, listing.viewport.height
                )));
            }
            Ok((point, None))
        }
        Target::Element { nth, .. } => {
            let matches = listing
                .elements
                .iter()
                .enumerate()
                .filter(|(_, element)| listing.visible(element) || element.is_hidden_box())
                .filter(|(_, element)| target.names(element.role, &element.name))
                .collect::<Vec<_>>();
            let (index, element) = match (nth, matches.len()) {
                (_, 0) => {
                    return Err(Error::conflict(
                        "No visible control matches. Call list_inputs to see the page's controls. No input was sent.",
                    )
                    .with_code(Code::TargetUnavailable));
                }
                (Some(nth), count) if *nth >= count => {
                    return Err(Error::bad(format!(
                        "nth {nth} is past the {}. No input was sent.",
                        plural(count, "matching control", "matching controls")
                    )));
                }
                (Some(nth), _) => matches[*nth],
                (None, 1) => matches[0],
                (None, count) => {
                    return Err(Error::bad(format!(
                        "{count} visible controls match; pass nth or a longer name. No input was sent."
                    )));
                }
            };
            let frame = element.frame;
            Ok((
                (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0),
                Some(index),
            ))
        }
        Target::Ref(_) => Err(Error::bad(
            "An element ref is resolved against the latest page snapshot, not the control list",
        )),
    }
}

/// Pointer positions from `from` to `to`, eased like a hand movement.
pub fn path(from: (f64, f64), to: (f64, f64), steps: usize) -> Vec<(f64, f64)> {
    (1..=steps)
        .map(|step| {
            let t = step as f64 / steps as f64;
            let eased = t * t * (3.0 - 2.0 * t);
            (
                from.0 + (to.0 - from.0) * eased,
                from.1 + (to.1 - from.1) * eased,
            )
        })
        .collect()
}
