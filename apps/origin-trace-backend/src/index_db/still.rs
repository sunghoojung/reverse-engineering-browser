//! The times of an indexed file, kept while nothing writes to it, so a change of
//! bytes the anchors do not cover is noticed: the file is as long as it was and
//! was written since.
use super::{Sidecar, SqlResult};
use crate::{error::Result, file_stamp::Stamp};
use rusqlite::{OptionalExtension, params};
use std::{
    fs::File,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// How long a file has not been written before its times are kept, so the
/// times of one a writer appends to every second are not written as often.
const STILL: Duration = Duration::from_secs(2);
/// How often, and how long apart, a file that looks changed in place is looked
/// at again. A writer's append sets the times before the length on some file
/// systems, and the length follows at once.
const LOOKS: u32 = 5;
const LOOK_EVERY: Duration = Duration::from_millis(10);

impl Sidecar {
    /// The length and times of the file when it was last seen still.
    fn times(&self) -> Result<Option<(u64, i64, i64)>> {
        self.connection
            .prepare_cached("SELECT bytes, modified, changed FROM still WHERE id = 0")
            .sql()?
            .query_row([], |row| {
                Ok((row.get::<_, i64>(0)? as u64, row.get(1)?, row.get(2)?))
            })
            .optional()
            .sql()
    }

    /// Whether the file is as long as when it was last seen still and was
    /// written since. An append makes it longer, so only a change of bytes it
    /// already held does that, anywhere in it. `metadata` is left as the last
    /// look found it. A change to a file no index had yet seen still, or one
    /// followed by an append, is only seen at the ends.
    pub(super) fn changed_in_place(
        &self,
        file: &File,
        metadata: &mut std::fs::Metadata,
    ) -> Result<bool> {
        let Some(still) = self.times()? else {
            return Ok(false);
        };
        for look in 0..LOOKS {
            if look > 0 {
                std::thread::sleep(LOOK_EVERY);
                *metadata = file.metadata()?;
            }
            let now = Stamp::of(metadata);
            if now.bytes != still.0 || (now.modified, now.changed) == (still.1, still.2) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Keeps the file's length and times once it has not been written for
    /// `STILL`.
    pub(super) fn keep_times(&self, metadata: &std::fs::Metadata) -> Result<()> {
        let now = Stamp::of(metadata);
        let times = (now.bytes, now.modified, now.changed);
        let clock = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos() as i64);
        if clock.saturating_sub(now.modified) < STILL.as_nanos() as i64
            || self.times()? == Some(times)
        {
            return Ok(());
        }
        self.connection
            .prepare_cached(
                "INSERT OR REPLACE INTO still(id, bytes, modified, changed) VALUES (0, ?1, ?2, ?3)",
            )
            .sql()?
            .execute(params![now.bytes as i64, now.modified, now.changed])
            .sql()?;
        Ok(())
    }
}
