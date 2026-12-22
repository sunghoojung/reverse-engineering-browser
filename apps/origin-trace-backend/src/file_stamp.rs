//! One state of one file, told from another without reading it.
use std::fs::Metadata;

/// What tells one state of a file from another without reading it. The change
/// time is part of it: a program can put a modification time back, not that.
/// Damage that changes none of them (a failing disk) is not seen by a stamp;
/// `verify=contents` of the completeness verdict reads every byte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub bytes: u64,
    pub inode: u64,
    pub modified: i64,
    pub changed: i64,
}

impl Stamp {
    pub fn of(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let nanoseconds = |seconds: i64, rest: i64| {
                seconds.saturating_mul(1_000_000_000).saturating_add(rest)
            };
            Self {
                bytes: metadata.len(),
                inode: metadata.ino(),
                modified: nanoseconds(metadata.mtime(), metadata.mtime_nsec()),
                changed: nanoseconds(metadata.ctime(), metadata.ctime_nsec()),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                bytes: metadata.len(),
                ..Self::default()
            }
        }
    }
}
