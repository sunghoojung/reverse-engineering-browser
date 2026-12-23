//! The records an export's rows are written from.
use super::{BATCH, Export, root_of};
use crate::error::{Error, Result};
use crate::event_query::{RecordRange, RequestRecords};
use crate::request_headers::Drops;
use serde_json::Value;
use std::collections::HashMap;

/// A page can end after any row, so it looks for the records of a few rows at
/// first and of twice as many each time it goes on. An archive of every row
/// looks for all of them at once.
const FIRST_ROWS: usize = 8;

/// Where the records of the next rows stand, and the drops of each session.
pub(super) struct Records<'a> {
    rows: &'a [i64],
    /// The rows looked for so far, and how many are next.
    to: usize,
    next: usize,
    found: RequestRecords,
    drops: HashMap<String, Drops>,
}

impl<'a> Records<'a> {
    pub(super) fn new(rows: &'a [i64], export: &Export) -> Self {
        Self {
            rows,
            to: 0,
            next: if export.page.is_some() {
                FIRST_ROWS
            } else {
                rows.len()
            },
            found: RequestRecords::default(),
            drops: HashMap::new(),
        }
    }

    /// Every record of the root request of the row at `at`, oldest first, and
    /// what its session dropped. `None` for a row without a root.
    pub(super) fn of(
        &mut self,
        at: usize,
        row: &Value,
        export: &Export,
    ) -> Result<Option<(Vec<Value>, &Drops)>> {
        let Some((session, _, request)) = root_of(row) else {
            return Ok(None);
        };
        self.look_for(at, export)?;
        let number = |text: &Value, why: &str| {
            let number = text.as_str().and_then(|text| text.parse::<u64>().ok());
            number.ok_or_else(|| Error::new(500, why))
        };
        let range = RecordRange {
            first: number(&row["first_offset"], "A request row has no byte range")?,
            end: number(&row["end_offset"], "A request row has no byte range")?,
            indexed: true,
        };
        let id = |text: &str| number(&text.into(), "A request row has a malformed root");
        let key = (id(&session)?, id(&request)?);
        let records = self.found.read(export.store, key, range)?;
        if !self.drops.contains_key(&session) {
            let tally = export.gaps.drops(export.store, &session)?;
            self.drops.insert(session.clone(), tally);
        }
        Ok(Some((records, &self.drops[&session])))
    }

    fn look_for(&mut self, at: usize, export: &Export) -> Result<()> {
        while at >= self.to {
            let rows = &self.rows[self.to..self.rows.len().min(self.to + self.next)];
            let mut ranges = Vec::with_capacity(rows.len());
            for batch in rows.chunks(BATCH) {
                ranges.extend(export.requests.with(|index| index.export_ranges(batch))?);
            }
            self.found = RequestRecords::find(export.store, &ranges)?;
            self.to += rows.len();
            self.next = self.next.saturating_mul(2);
        }
        Ok(())
    }
}
