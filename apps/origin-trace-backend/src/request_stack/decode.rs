//! Decoding of a stack's own bytes: the 128-byte record, its frames artifact
//! (versions 1 to 3) and the async segment artifacts it names.
use super::{
    ASYNC_LIMIT, FRAME, Frame, HEADER, MAX_ARTIFACT, Record, SCOPED_HEADER, SEGMENT, SYNC_LIMIT,
    Scope, ScriptScope, Segment, TASK_LIMIT, u16_at, u32_at,
};

pub fn decode_record(payload: &[u8]) -> Option<Record> {
    if payload.len() != 128 || !matches!(payload[..4], [1..=4, 0, 128, 0]) {
        return None;
    }
    // Version 4 says who asked for a request that no script started: bit 5,
    // or byte 96 of a no_script record.
    let starters = payload[0] == 4;
    let scoped = payload[0] >= 3;
    let tasks = payload[0] != 1;
    let known = match payload[0] {
        1 => 0x0f,
        2 | 3 => 0x1f,
        _ => 0x3f,
    };
    let starter = payload[96];
    if starter > if starters && payload[4] == 2 { 4 } else { 0 }
        || payload[97..].iter().any(|b| *b != 0)
        || (!scoped && payload[80..96].iter().any(|b| *b != 0))
        || payload[5] & !known != 0
        || (!tasks && payload[6..8] != [0, 0])
    {
        return None;
    }
    // Version 3: a thread with no worker or document isolate names no scope.
    let scope = match (scoped, payload[4]) {
        (false, _) => Scope::DOCUMENT,
        (true, 3) => payload[80..96]
            .iter()
            .all(|b| *b == 0)
            .then_some(Scope::default())?,
        (true, _) => Scope::read(&payload[80..96])?,
    };
    let record = Record {
        version: u16::from(payload[0]),
        scope,
        task_segments: u32::from(u16_at(payload, 6)),
        state: payload[4],
        flags: payload[5],
        total: u32_at(payload, 8),
        recorded: u32_at(payload, 12),
        omitted: u32_at(payload, 16),
        async_frames: u32::from(u16_at(payload, 20)),
        async_segments: u32::from(u16_at(payload, 22)),
        wasm_frames: u32_at(payload, 24),
        scripts: u32_at(payload, 28),
        digest: payload[32..64].try_into().unwrap(),
        innermost: Frame::read(&payload[64..80]),
        starter,
    };
    let frames = u64::from(record.recorded) + u64::from(record.async_frames);
    let unwalked = || {
        record.flags & !(if tasks { 0 } else { 0x08 }) == 0
            && record.task_segments == 0
            && payload[8..80].iter().all(|b| *b == 0)
    };
    let chain = if tasks {
        record.task_segments <= TASK_LIMIT
            && record.async_segments == record.async_frames + record.task_segments
            && (record.flags & 0x10 == 0 || record.task_segments == TASK_LIMIT)
    } else {
        record.async_segments <= record.async_frames
    };
    let valid = match record.state {
        // 6, version 3: a worker past the renderer's stack table limit.
        2 | 3 => unwalked(),
        6 if scoped => unwalked(),
        // Nothing was walked, and the nearest task segment is the script that asked.
        1 | 4 if record.asked_earlier() => {
            payload[8..22].iter().all(|b| *b == 0)
                && payload[24..32].iter().all(|b| *b == 0)
                && record.task_segments != 0
                && chain
                && record.flags & 0x06 == 0
                && (record.flags & 0x01 == 0 || record.state == 1)
                && record.digest.iter().any(|b| *b != 0)
                && record.innermost.valid(false)
        }
        1 | 4 | 5 if !record.asked_earlier() => {
            (1..=SYNC_LIMIT).contains(&record.recorded)
                && u64::from(record.recorded) + u64::from(record.omitted) == u64::from(record.total)
                && (record.omitted != 0) == (record.flags & 0x02 != 0)
                && (record.omitted == 0 || record.recorded == SYNC_LIMIT)
                && record.async_frames <= ASYNC_LIMIT
                && chain
                && (record.flags & 0x04 == 0 || record.async_frames == ASYNC_LIMIT)
                && (record.flags & 0x01 == 0 || record.state == 1)
                && u64::from(record.wasm_frames) <= frames
                && u64::from(record.scripts) <= frames
                && record.digest.iter().any(|b| *b != 0)
                && record.innermost.valid(false)
        }
        _ => false,
    };
    valid.then_some(record)
}

/// A version 3 artifact's scope: renderer process, thread and isolate key.
pub(super) fn artifact_scope(content: &[u8]) -> Option<ScriptScope> {
    let process = u32_at(content, 32);
    let scope = Scope::read(&[&content[36..37], &[0u8; 7][..], &content[40..48]].concat())?;
    (process != 0 && content[37..40].iter().all(|b| *b == 0)).then_some((process, scope))
}

/// Frames and task chain of a stack artifact that agrees with its record.
/// A version 3 artifact names the same process and isolate as the record.
pub fn decode_artifact(
    content: &[u8],
    record: &Record,
    process_id: u32,
) -> Option<(Vec<Frame>, Vec<Segment>)> {
    if content.len() < HEADER || content.len() > MAX_ARTIFACT || u32_at(content, 0) != 0x4b53_4252 {
        return None;
    }
    let version = u16_at(content, 4);
    // Navigation stacks keep record version 2 and, from the scoped producer,
    // a version 3 artifact.
    let expected = match record.version {
        1 => version == 1,
        2 => matches!(version, 2 | 3),
        _ => version == 3,
    };
    let header = if version == 3 { SCOPED_HEADER } else { HEADER };
    if !expected
        || content.len() < header
        || (version == 3 && artifact_scope(content) != Some((process_id, record.scope)))
    {
        return None;
    }
    let count = (u64::from(record.recorded) + u64::from(record.async_frames)) as usize;
    let header_flags = if record.version != 1 { 0x1e } else { 0x06 };
    if u16_at(content, 6) as usize != header
        || u16_at(content, 8) as usize != FRAME
        || u16_at(content, 10) != u16::from(record.flags & header_flags)
        || u32_at(content, 12) != record.total
        || u32_at(content, 16) != record.recorded
        || u32_at(content, 20) != record.omitted
        || u32::from(u16_at(content, 24)) != record.async_frames
        || u32::from(u16_at(content, 26)) != record.async_segments
        || u32::from(u16_at(content, 28)) != record.task_segments
        || u16_at(content, 30) != 0
        || content.len() != header + FRAME * count + SEGMENT * record.task_segments as usize
    {
        return None;
    }
    let chain = header + FRAME * count;
    let frames: Vec<Frame> = content[header..chain]
        .as_chunks::<FRAME>()
        .0
        .iter()
        .map(|chunk| Frame::read(chunk))
        .collect();
    let segments: Option<Vec<Segment>> = content[chain..]
        .as_chunks::<SEGMENT>()
        .0
        .iter()
        .map(|chunk| Segment::read(chunk, version))
        .collect();
    // A segment scheduled with no script, or received with a rejected origin,
    // ends the chain, neither cut nor truncated.
    let terminal = segments.as_ref().is_some_and(|segments| {
        segments
            .iter()
            .position(Segment::ends_chain)
            .is_none_or(|at| at + 1 == segments.len() && record.flags & 0x18 == 0)
    });
    let valid = terminal
        && frames
            .iter()
            .enumerate()
            .all(|(i, frame)| frame.valid(i >= record.recorded as usize))
        && if record.asked_earlier() {
            segments
                .as_ref()
                .and_then(|segments| segments.first())
                .is_some_and(Segment::has_frames)
        } else {
            frames.first() == Some(&record.innermost)
        };
    valid
        .then_some(())
        .and(segments)
        .map(|segments| (frames, segments))
}

/// The record a stack artifact's own header states, before its frames are
/// checked against it.
pub(super) fn header_record(content: &[u8], innermost: Frame) -> Option<Record> {
    // Read alone, a version 1 or 2 artifact is the document main thread's.
    (content.len() >= HEADER).then(|| Record {
        version: u16_at(content, 4),
        scope: Scope::DOCUMENT,
        task_segments: u32::from(u16_at(content, 28)),
        state: 1,
        flags: content[10],
        total: u32_at(content, 12),
        recorded: u32_at(content, 16),
        omitted: u32_at(content, 20),
        async_frames: u32::from(u16_at(content, 24)),
        async_segments: u32::from(u16_at(content, 26)),
        wasm_frames: 0,
        scripts: 0,
        digest: [0; 32],
        innermost,
        starter: 0,
    })
}

/// A stack artifact read by its own header, for a digest that no stack record
/// describes here (a `script_cookie` write's walk). The header is checked
/// against the frames exactly as a record's would be.
pub(crate) fn decode_artifact_alone(content: &[u8]) -> Option<(Record, Vec<Frame>, Vec<Segment>)> {
    if content.len() < HEADER + FRAME || content[11] != 0 {
        return None;
    }
    let record = header_record(content, Frame::read(&content[HEADER..HEADER + FRAME]))?;
    let bounded = matches!(record.version, 1 | 2)
        && (1..=SYNC_LIMIT).contains(&record.recorded)
        && record.async_frames <= ASYNC_LIMIT
        && record.task_segments <= TASK_LIMIT
        && u64::from(record.recorded) + u64::from(record.omitted) == u64::from(record.total);
    let (frames, segments) = bounded
        .then(|| decode_artifact(content, &record, 0))
        .flatten()?;
    Some((record, frames, segments))
}

/// A scheduling stack's frames and, for a version 3 artifact, where its
/// script IDs are read. A version 1 artifact is the document main thread's.
pub(crate) fn decode_segment_artifact(
    content: &[u8],
    recorded: u32,
) -> Option<(Vec<Frame>, Option<ScriptScope>)> {
    let count = recorded as usize;
    let version = if content.len() >= HEADER {
        u16_at(content, 4)
    } else {
        0
    };
    let header = if version == 3 { SCOPED_HEADER } else { HEADER };
    let shape = content.len() == header + FRAME * count
        && u32_at(content, 0) == 0x4b53_4252
        && matches!(version, 1 | 3)
        && u16_at(content, 6) as usize == header
        && u16_at(content, 8) as usize == FRAME
        && u16_at(content, 10) == 0
        && u32_at(content, 12) == recorded
        && u32_at(content, 16) == recorded
        && content[20..32].iter().all(|b| *b == 0);
    let scope = if version == 3 && shape {
        Some(artifact_scope(content)?)
    } else {
        None
    };
    let frames: Vec<Frame> = content
        .get(header..)
        .filter(|_| shape)?
        .as_chunks::<FRAME>()
        .0
        .iter()
        .map(|chunk| Frame::read(chunk))
        .collect();
    frames
        .iter()
        .all(|frame| frame.valid(false))
        .then_some((frames, scope))
}

/// The segment digests a version 2 or 3 artifact names, before it is validated.
pub(super) fn segment_digests(content: &[u8]) -> Vec<String> {
    let version = if content.len() >= HEADER {
        u16_at(content, 4)
    } else {
        0
    };
    let header = match version {
        2 => HEADER,
        3 => SCOPED_HEADER,
        _ => return Vec::new(),
    };
    let frames = u32_at(content, 16) as usize + usize::from(u16_at(content, 24));
    let start = header + FRAME * frames;
    content
        .get(start..)
        .unwrap_or_default()
        .as_chunks::<SEGMENT>()
        .0
        .iter()
        .filter(|chunk| chunk[16..48].iter().any(|b| *b != 0))
        .map(|chunk| hex::encode(&chunk[16..48]))
        .collect()
}
