//! One state of one file, told from another without reading it.
use std::{fs::Metadata, time::Duration};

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

/// How often, and how long apart, a store that looks changed in place is
/// looked at again. A writer's append sets the times before the length on some
/// file systems, and the length follows at once.
const LOOKS: u32 = 5;
const LOOK_EVERY: Duration = Duration::from_millis(10);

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

    /// Whether an append-only store read under this stamp was changed in place
    /// since: it is as long as it was, and its times are not. An append makes
    /// it longer, so only a change of bytes it already held does that, or a
    /// change of its permissions, which nothing tells from one. `now` is the
    /// stamp just taken of `file`. A change followed by an append before the
    /// next look is not seen here.
    pub fn changed_in_place(&self, file: &std::fs::File, now: Self) -> std::io::Result<bool> {
        if now.bytes != self.bytes || now == *self {
            return Ok(false);
        }
        for _ in 0..LOOKS {
            std::thread::sleep(LOOK_EVERY);
            if file.metadata()?.len() != self.bytes {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
