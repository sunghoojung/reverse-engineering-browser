//! A walk's artifacts decoded: its own frames and task segments, and each
//! scheduling stack its chain names, read once per digest and depth.
use crate::flow_graph::{
    FxMap,
    records::{Shape, Walk, Where},
};
use crate::request_stack::{self, Frame, Segment};
use std::sync::Arc;

/// A scheduling stack's frames, shared by every stack whose chain names it,
/// and where this stack reads them.
pub(in crate::flow_graph) type SegmentFrames = (Arc<Vec<Frame>>, Where);
/// A scheduling stack read once per digest and depth: its frames and, for a
/// version 3 artifact, its own scope, or why it was not decoded. Without a
/// scope, each stack reads the frames in its own process: identical version 1
/// or 2 bytes from two renderers name different scripts.
pub(in crate::flow_graph) type SegmentRead =
    std::result::Result<(Arc<Vec<Frame>>, Option<request_stack::ScriptScope>), &'static str>;

/// A scheduling stack's artifact, decoded, or why it was not.
pub(in crate::flow_graph) fn read_segment(
    content: crate::error::Result<&[u8]>,
    recorded: u32,
) -> SegmentRead {
    let content = content.map_err(|_| "stack_artifact_missing")?;
    request_stack::decode_segment_artifact(content, recorded)
        .map(|(frames, scope)| (Arc::new(frames), scope))
        .ok_or("stack_artifact_malformed")
}

/// A decoded stack: synchronous frames innermost first, the await chain, and
/// each task segment with its scheduling frames when they were retained.
pub(in crate::flow_graph) struct Decoded {
    pub sync: Vec<Frame>,
    pub omitted: u32,
    pub asyncs: Vec<Frame>,
    /// Many stacks share one scheduling stack, so its frames are shared. They
    /// are read where their own artifact says they were walked: a message
    /// carries segments from another thread or process.
    pub segments: Vec<(Segment, Option<SegmentFrames>)>,
    /// Record flags bit 2, bit 3 and bit 4.
    pub asyncs_truncated: bool,
    pub chain_cut: bool,
    pub chain_truncated: bool,
    /// A scheduling stack whose walk stopped at 256 frames: its outermost
    /// recorded frame is not the first frame of its task.
    pub bounded: bool,
    pub retained: bool,
    /// Why the stack's own frames are unknown, when they are.
    pub reason: Option<&'static str>,
    /// Retained scheduling stacks that were not read.
    pub segments_missing: u32,
}

/// One walk's own artifact, decoded: recorded depth, omitted run, record
/// flags, frames (innermost first) and task segments.
pub(in crate::flow_graph) type Main = (u32, u32, u8, Vec<Frame>, Vec<Segment>);

/// A walk's own artifact decoded against its record or its own header. A
/// scheduling stack is read as a segment instead (`scheduling_main`).
pub(in crate::flow_graph) fn decode_main(
    walk: &Walk,
    content: Option<&[u8]>,
) -> std::result::Result<Main, &'static str> {
    let decoded = content.and_then(|content| match &walk.shape {
        Shape::Record(record) => request_stack::decode_artifact(content, record, walk.process).map(
            |(frames, segments)| {
                (
                    record.recorded,
                    record.omitted,
                    record.flags,
                    frames,
                    segments,
                )
            },
        ),
        // Read as a segment instead, by `scheduling_main`.
        Shape::Scheduling(_) => None,
        Shape::Alone => {
            request_stack::decode_artifact_alone(content).map(|(record, frames, segments)| {
                (
                    record.recorded,
                    record.omitted,
                    record.flags,
                    frames,
                    segments,
                )
            })
        }
    });
    decoded.ok_or(if walk.unretained {
        "frames_not_retained"
    } else if content.is_none() {
        "stack_artifact_missing"
    } else {
        "stack_artifact_malformed"
    })
}

/// A scheduling stack's walk, from its artifact read as a segment, so a stack
/// that is both a walk and a segment of other chains is decoded once. None
/// when the artifact lookup does not hold it.
pub(in crate::flow_graph) fn scheduling_main(
    recorded: u32,
    read: Option<&SegmentRead>,
) -> std::result::Result<Main, &'static str> {
    match read {
        Some(Ok((frames, _))) => Ok((recorded, 0, 0, frames.to_vec(), Vec::new())),
        Some(Err(reason)) => Err(reason),
        None => Err("stack_artifact_missing"),
    }
}

/// Completes a decoded walk with its task segments' scheduling frames, each
/// read once per digest and depth.
pub(in crate::flow_graph) fn decode(
    walk: &Walk,
    main: std::result::Result<Main, &'static str>,
    segments_by_digest: &FxMap<([u8; 32], u32), SegmentRead>,
) -> Decoded {
    let (recorded, omitted, flags, mut frames, segments) = match main {
        Ok(main) => main,
        Err(reason) => {
            return Decoded {
                sync: vec![walk.innermost],
                omitted: 0,
                asyncs: Vec::new(),
                segments: Vec::new(),
                asyncs_truncated: false,
                chain_cut: false,
                chain_truncated: false,
                bounded: walk.bounded,
                retained: false,
                reason: Some(reason),
                segments_missing: 0,
            };
        }
    };
    let asyncs = frames.split_off(recorded as usize);
    let mut segments_missing = 0;
    let mut segments: Vec<_> = segments
        .into_iter()
        .map(|segment| {
            // States 7 and 8 end the chain; 4 and 5 cut it; 6 is a frameless
            // microtask hop. State 1 names the scheduling stack.
            if segment.state != 1 {
                return (segment, None);
            }
            let frames = segments_by_digest
                .get(&(segment.digest, segment.recorded))
                .and_then(|read| read.as_ref().ok())
                .cloned()
                // A version 1 or 2 artifact is this walk's own document.
                .map(|(frames, scope)| {
                    let at = scope.map_or((walk.process, 0), |(process, scope)| {
                        (process, scope.isolate_key)
                    });
                    (frames, at)
                });
            segments_missing += u32::from(frames.is_none());
            (segment, frames)
        })
        .collect();
    let mut bounded = walk.bounded;
    // No script ran when the request started: the script that had asked for
    // it, the nearest segment, is what the request hangs from.
    if frames.is_empty() && !segments.is_empty() {
        let (asked, stack) = segments.remove(0);
        bounded = asked.flags & 1 != 0 || stack.is_none();
        frames = stack.map_or_else(|| vec![walk.innermost], |(frames, _)| frames.to_vec());
    }
    Decoded {
        sync: frames,
        omitted,
        asyncs,
        segments,
        asyncs_truncated: flags & 0x04 != 0,
        chain_cut: flags & 0x08 != 0,
        chain_truncated: flags & 0x10 != 0,
        bounded,
        retained: true,
        reason: None,
        segments_missing,
    }
}
