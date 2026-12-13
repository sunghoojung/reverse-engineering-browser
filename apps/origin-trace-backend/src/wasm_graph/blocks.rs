//! Basic blocks from decoded control flow: leaders, labelled edges and the
//! entry, reachability, exit and trap flags of each block.
use super::{
    BRANCH, Bits, Clause, Decoded, ENTRY, EXCEPTION, EXIT, FALLTHROUGH, Flow, Graph, NONE,
    NOT_TAKEN, REACHABLE, TABLE, TABLE_DEFAULT, TAKEN, TRAP, UNRESOLVED,
    decoder::{clause_target, frame_target, raise},
};
use std::fmt::Write as _;

/// Turns an ordered list of case numbers into a `0-3,9` label. Every case is
/// named: the arms are in the body, so the label is no longer than it.
pub(super) fn case_label(cases: &[u32]) -> String {
    let mut text = String::new();
    let mut position = 0;
    while position < cases.len() {
        let start = cases[position];
        let mut stop = start;
        while position + 1 < cases.len() && cases[position + 1] == stop + 1 {
            position += 1;
            stop = cases[position];
        }
        position += 1;
        if !text.is_empty() {
            text.push(',');
        }
        let _ = if stop == start {
            write!(text, "{start}")
        } else {
            write!(text, "{start}-{stop}")
        };
    }
    text
}

pub(super) fn build(decoded: &Decoded) -> Graph {
    let count = decoded.offsets.len();
    let mut leader_bits = Bits::new(count + 2);
    if count > 0 {
        leader_bits.set(0);
    }
    let target = |frame: u32| frame_target(&decoded.frames, frame);
    let mark_next = |bits: &mut Bits, index: u32| {
        if (index as usize) + 1 < count {
            bits.set(index as usize + 1);
        }
    };
    let mark_target = |bits: &mut Bits, frame: u32| {
        if let Some(position) = target(frame) {
            bits.set(position as usize);
        }
    };
    for &(index, flow) in &decoded.flows {
        match flow {
            Flow::Br(frame) | Flow::BrIf(frame) | Flow::BrOn(frame) => {
                mark_target(&mut leader_bits, frame);
                mark_next(&mut leader_bits, index);
            }
            Flow::BrTable {
                arms,
                count: arm_count,
                default,
            } => {
                for &frame in &decoded.arms[arms as usize..(arms + arm_count) as usize] {
                    if frame != NONE {
                        mark_target(&mut leader_bits, frame);
                    }
                }
                if default != NONE {
                    mark_target(&mut leader_bits, default);
                }
                mark_next(&mut leader_bits, index);
            }
            Flow::If(frame) => {
                mark_next(&mut leader_bits, index);
                match decoded.frames[frame as usize].else_at {
                    NONE => mark_target(&mut leader_bits, frame),
                    at => mark_next(&mut leader_bits, at),
                }
            }
            Flow::Else(frame) => {
                mark_next(&mut leader_bits, index);
                mark_target(&mut leader_bits, frame);
            }
            Flow::Catch(frame) => {
                mark_next(&mut leader_bits, index);
                mark_target(&mut leader_bits, frame);
            }
            Flow::Return | Flow::Trap | Flow::Out(_) | Flow::Throw | Flow::BadDepth => {
                mark_next(&mut leader_bits, index);
            }
        }
    }
    let handler = |clause: &Clause| clause_target(decoded, clause);
    for scope in &decoded.scopes {
        for clause in &scope.clauses {
            if let Some(position) = handler(clause) {
                leader_bits.set(position as usize);
            }
        }
    }
    let mut leaders: Vec<u32> = Vec::new();
    for index in 0..count {
        if leader_bits.get(index) {
            leaders.push(index as u32);
        }
    }
    let block_of = |instruction: u32| -> u32 {
        leaders.partition_point(|leader| *leader <= instruction) as u32 - 1
    };
    let mut edges: Vec<(u32, Option<u32>, u8, Option<String>)> = Vec::new();
    let mut flags = vec![0u32; leaders.len()];
    if let Some(entry) = flags.first_mut() {
        *entry |= ENTRY;
    }
    let mut omissions = Vec::new();
    let mut unresolved_frame = false;
    let resolve = |edges: &mut Vec<(u32, Option<u32>, u8, Option<String>)>,
                   block: u32,
                   frame: u32,
                   kind: u8,
                   label: Option<String>,
                   unresolved_frame: &mut bool| {
        match target(frame) {
            Some(position) => edges.push((block, Some(block_of(position)), kind, label)),
            None => {
                *unresolved_frame = true;
                let text = label.map_or_else(
                    || "target past the decoded range".to_owned(),
                    |text| format!("{text}: target past the decoded range"),
                );
                edges.push((block, None, UNRESOLVED, Some(text)));
            }
        }
    };
    let mut cursor = 0usize;
    for block in 0..leaders.len() as u32 {
        let last = leaders
            .get(block as usize + 1)
            .map_or(count as u32 - 1, |next| next - 1);
        while cursor < decoded.flows.len() && decoded.flows[cursor].0 < last {
            cursor += 1;
        }
        let flow = decoded
            .flows
            .get(cursor)
            .filter(|(index, _)| *index == last)
            .map(|(_, flow)| *flow);
        let has_next = (block as usize + 1) < leaders.len();
        let fallthrough = |edges: &mut Vec<(u32, Option<u32>, u8, Option<String>)>,
                           kind: u8,
                           label: Option<&str>| {
            if has_next {
                edges.push((block, Some(block + 1), kind, label.map(str::to_owned)));
            }
        };
        match flow {
            None => {
                if has_next {
                    fallthrough(&mut edges, FALLTHROUGH, None);
                } else {
                    flags[block as usize] |= EXIT;
                }
            }
            Some(Flow::Br(frame)) => {
                resolve(
                    &mut edges,
                    block,
                    frame,
                    BRANCH,
                    Some("br".into()),
                    &mut unresolved_frame,
                );
            }
            Some(Flow::BrIf(frame)) | Some(Flow::BrOn(frame)) => {
                resolve(
                    &mut edges,
                    block,
                    frame,
                    TAKEN,
                    Some("true".into()),
                    &mut unresolved_frame,
                );
                fallthrough(&mut edges, NOT_TAKEN, Some("false"));
            }
            Some(Flow::BrTable {
                arms,
                count: arm_count,
                default,
            }) => {
                let mut pairs: Vec<(u32, u32)> = decoded.arms
                    [arms as usize..(arms + arm_count) as usize]
                    .iter()
                    .enumerate()
                    .map(|(case, frame)| (*frame, case as u32))
                    .collect();
                pairs.sort_unstable();
                let mut position = 0;
                while position < pairs.len() {
                    let frame = pairs[position].0;
                    let mut cases = Vec::new();
                    while position < pairs.len() && pairs[position].0 == frame {
                        cases.push(pairs[position].1);
                        position += 1;
                    }
                    let label = case_label(&cases);
                    if frame == NONE {
                        edges.push((
                            block,
                            None,
                            UNRESOLVED,
                            Some(format!("case {label}: label out of range")),
                        ));
                    } else {
                        resolve(
                            &mut edges,
                            block,
                            frame,
                            TABLE,
                            Some(label),
                            &mut unresolved_frame,
                        );
                    }
                }
                if default == NONE {
                    edges.push((
                        block,
                        None,
                        UNRESOLVED,
                        Some("default: label out of range".into()),
                    ));
                } else {
                    resolve(
                        &mut edges,
                        block,
                        default,
                        TABLE_DEFAULT,
                        Some("default".into()),
                        &mut unresolved_frame,
                    );
                }
            }
            Some(Flow::If(frame)) => {
                fallthrough(&mut edges, TAKEN, Some("true"));
                let at = decoded.frames[frame as usize].else_at;
                if at == NONE {
                    resolve(
                        &mut edges,
                        block,
                        frame,
                        NOT_TAKEN,
                        Some("false".into()),
                        &mut unresolved_frame,
                    );
                } else if (at as usize) + 1 < count {
                    edges.push((
                        block,
                        Some(block_of(at + 1)),
                        NOT_TAKEN,
                        Some("false".into()),
                    ));
                }
            }
            Some(Flow::Else(frame)) | Some(Flow::Catch(frame)) => {
                resolve(
                    &mut edges,
                    block,
                    frame,
                    BRANCH,
                    Some("end".into()),
                    &mut unresolved_frame,
                );
            }
            Some(Flow::Return) => flags[block as usize] |= EXIT,
            Some(Flow::Trap) => flags[block as usize] |= TRAP,
            Some(Flow::Throw) => {}
            Some(Flow::Out(what)) => edges.push((block, None, UNRESOLVED, Some(what.to_owned()))),
            Some(Flow::BadDepth) => {
                edges.push((
                    block,
                    None,
                    UNRESOLVED,
                    Some("label out of range".to_owned()),
                ));
            }
        }
    }
    // Exception edges run from the block of each instruction that may throw
    // to every handler that may catch it. A block keeps one edge per handler,
    // named by the clause; one only a call reaches says so.
    let mut raised: Vec<(u32, Option<u32>, u8, String, bool)> = Vec::new();
    for site in &decoded.throws {
        let block = block_of(site.at);
        let before = raised.len();
        let caught = raise(decoded, site, |clause| {
            let name = match clause.tag {
                Some(tag) => format!("{} {tag}", clause.name),
                None => clause.name.to_owned(),
            };
            match handler(clause) {
                Some(position) => {
                    raised.push((block, Some(block_of(position)), EXCEPTION, name, site.call));
                }
                None if clause.handler == NONE => raised.push((
                    block,
                    None,
                    UNRESOLVED,
                    format!("{name}: label out of range"),
                    site.call,
                )),
                None => {
                    unresolved_frame = true;
                    raised.push((
                        block,
                        None,
                        UNRESOLVED,
                        format!("{name}: target past the decoded range"),
                        site.call,
                    ));
                }
            }
        });
        if !caught && !site.call {
            let label = if raised.len() == before {
                site.what.to_owned()
            } else {
                format!("{}: may escape", site.what)
            };
            raised.push((block, None, UNRESOLVED, label, false));
        }
    }
    raised.sort_unstable_by(|a, b| (a.0, a.1, a.2, &a.3, a.4).cmp(&(b.0, b.1, b.2, &b.3, b.4)));
    raised.dedup_by(|later, kept| {
        (later.0, later.1, later.2, &later.3) == (kept.0, kept.1, kept.2, &kept.3)
    });
    for (block, to, kind, label, call) in raised {
        let label = if call {
            format!("call: {label}")
        } else {
            label
        };
        edges.push((block, to, kind, Some(label)));
    }
    if unresolved_frame {
        omissions
            .push("A branch targets a frame that never closed before decoding stopped.".to_owned());
    }
    // Reachability walks declared edges from the entry block. False means this
    // graph has no declared path here, not that the code never runs.
    let mut heads = vec![u32::MAX; leaders.len()];
    let mut next = vec![u32::MAX; edges.len()];
    for (position, edge) in edges.iter().enumerate() {
        next[position] = heads[edge.0 as usize];
        heads[edge.0 as usize] = position as u32;
    }
    if !flags.is_empty() {
        let mut stack = vec![0u32];
        flags[0] |= REACHABLE;
        while let Some(block) = stack.pop() {
            let mut edge = heads[block as usize];
            while edge != u32::MAX {
                if let Some(to) = edges[edge as usize].1
                    && flags[to as usize] & REACHABLE == 0
                {
                    flags[to as usize] |= REACHABLE;
                    stack.push(to);
                }
                edge = next[edge as usize];
            }
        }
    }
    Graph {
        leaders,
        edges,
        flags,
        omissions,
    }
}
