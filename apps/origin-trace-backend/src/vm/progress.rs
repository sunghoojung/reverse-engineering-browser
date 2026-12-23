//! The parts of one analysis, and how far it is in them.
use crate::progress::Phases;

pub(crate) type Progress = crate::progress::Progress<Phase>;

/// The parts of an analysis, in the order it does them.
#[derive(Clone, Copy)]
pub(crate) enum Phase {
    ArtifactManifest,
    Events,
    /// The event store read again, because records of one identity disagree.
    ConflictingEvents,
    Artifacts,
    Documents,
}

impl Phases for Phase {
    const WORK: &'static str = "VM analysis";
    const ALL: &'static [(&'static str, &'static str)] = &[
        ("artifact_manifest", "bytes"),
        ("events", "bytes"),
        ("conflicting_events", "bytes"),
        ("artifacts", "artifacts"),
        ("documents", "documents"),
    ];
    fn index(self) -> u8 {
        self as u8
    }
}
