//! One window of a finished lift: the byte ranges and text of each line, and
//! the window document with its callees and the frames around it.
use super::{
    Closed, Lift, Line, MAX_FRAMES_LISTED, MAX_INDENT, MAX_LINE_RANGES, Names, text::display_name,
};
use serde_json::{Value, json};
use std::fmt::Write as _;

/// Byte ranges a line covers: its own instructions and those it names,
/// merged where they touch, and its header span.
fn ranges(lift: &Lift, line: &Line) -> (Vec<[u32; 2]>, bool) {
    let mut indexes: Vec<u32> = line.owned.iter().chain(&line.refs).copied().collect();
    indexes.sort_unstable();
    indexes.dedup();
    let mut out: Vec<[u32; 2]> = Vec::new();
    if let Some((start, end)) = line.span {
        out.push([start, end]);
    }
    for index in indexes {
        let (start, end) = (lift.starts[index as usize], lift.ends[index as usize]);
        match out.last_mut() {
            Some(last) if last[1] == start => last[1] = end,
            _ => out.push([start, end]),
        }
    }
    if out.len() > MAX_LINE_RANGES {
        // One line can own tens of thousands of scattered instructions (a
        // return of many values). The rest become one covering span, which
        // also covers bytes other lines own; `truncation.merged_ranges`
        // counts the lines cut this way.
        let end = out[out.len() - 1][1];
        out.truncate(MAX_LINE_RANGES);
        out[MAX_LINE_RANGES - 1][1] = end;
        return (out, true);
    }
    (out, false)
}

fn rendered(lift: &Lift, line: &Line) -> String {
    let mut text = String::new();
    for _ in 0..line.depth.min(MAX_INDENT) {
        text.push_str("  ");
    }
    if line.depth > MAX_INDENT {
        let _ = write!(text, "[depth {}] ", line.depth);
    }
    let mut body = line.text.clone();
    if let Some((first, count)) = line.run {
        body = format!("block x{count} L{first}..L{} {{", first + count - 1);
    } else if let Some((label, at)) = line.label
        && lift.targeted.get(label as usize).copied().unwrap_or(false)
        && at <= body.len()
    {
        body.insert_str(at, &format!(" L{label}"));
    }
    text.push_str(&body);
    text
}

/// The line that owns module byte `byte`: the one its instruction folded into,
/// or the header line that covers it. A byte no line owns, which only a partial
/// lift leaves, reads from the first line.
pub(super) fn line_of(lift: &Lift, byte: usize) -> usize {
    let instruction = lift
        .starts
        .partition_point(|start| *start as usize <= byte)
        .checked_sub(1)
        .filter(|index| byte < lift.ends[*index] as usize)
        .map(|index| index as u32);
    lift.lines
        .iter()
        .position(|line| {
            instruction.is_some_and(|instruction| line.owned.contains(&instruction))
                || line
                    .span
                    .is_some_and(|(start, end)| (start as usize..end as usize).contains(&byte))
        })
        .unwrap_or(0)
}

/// The functions the window's lines call, in index order.
pub(super) fn callees(lift: &Lift, line_offset: usize, count: usize) -> Vec<u32> {
    let window = line_offset..line_offset + count;
    let mut callees: Vec<u32> = lift
        .calls
        .iter()
        .filter(|(line, _)| window.contains(&(*line as usize)))
        .map(|(_, function)| *function)
        .collect();
    callees.sort_unstable();
    callees.dedup();
    callees
}

/// Fills the window's lines, text, callees and frames into `document`, and
/// says whether frames around the window were left out.
pub(super) fn window_document(
    merged: &mut usize,
    document: &mut Value,
    lift: &Lift,
    names: &Names,
    line_offset: usize,
    count: usize,
) -> bool {
    let mut text = String::new();
    let mut lines = Vec::with_capacity(count);
    for line in lift.lines.iter().skip(line_offset).take(count) {
        text.push_str(&rendered(lift, line));
        text.push('\n');
        let (covered, cut) = ranges(lift, line);
        if cut {
            *merged += 1;
        }
        lines.push(json!([
            line.depth,
            line.kind as u8,
            line.owned.len(),
            covered
        ]));
    }
    let stop = line_offset + count;
    let callees: Vec<Value> = callees(lift, line_offset, count)
        .into_iter()
        .map(|index| {
            let (name, source) = display_name(names, index);
            json!([index, name, source])
        })
        .collect();
    let relevant: Vec<&Closed> = lift
        .closed
        .iter()
        .filter(|frame| {
            frame.open_line < stop && frame.close_line.is_none_or(|close| close >= line_offset)
        })
        .collect();
    let frames: Vec<Value> = relevant
        .iter()
        .take(MAX_FRAMES_LISTED)
        .map(|frame| {
            json!([
                frame.open_line,
                frame.close_line,
                frame.depth,
                frame.kind.name(),
                frame.label,
                frame.byte_offset
            ])
        })
        .collect();
    document["lines"] = Value::Array(lines);
    document["text"] = Value::String(text);
    document["callees"] = Value::Array(callees);
    document["frames"] = Value::Array(frames);
    relevant.len() > MAX_FRAMES_LISTED
}
