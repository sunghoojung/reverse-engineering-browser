//! What a replay read at each pause of its recipe, with the steps of the replay
//! those pauses belong to. Captured content.

use super::{
    App, MAX_PAGE, Query, failure, note_partial, note_wait, parameters::budget_of, replay,
};
use crate::{
    error::{Code, Error, Result},
    recording_stream::replay_values::{Found, SCHEMA, Values},
};
use serde_json::{Value, json};
use std::time::Instant;

impl App {
    pub(in crate::app) async fn recording_values_route(&self, q: Query) -> Result<Value> {
        q.only(
            &[
                "stream",
                "replay",
                "site",
                "from_word",
                "cursor",
                "limit",
                "budget_ms",
                "wait_ms",
            ],
            &[],
        )?;
        let Some(number) = replay::number_of(&q)? else {
            return Err(Error::bad(
                "replay is required: a recording holds no values, only what a replay of it read",
            ));
        };
        let site = q
            .one("site")?
            .map(|_| q.number("site", None, 32, false))
            .transpose()?
            .map(|site| site as u32);
        let from_word = q
            .one("from_word")?
            .map(|_| q.number("from_word", None, 64, false))
            .transpose()?;
        let cursor = q
            .one("cursor")?
            .map(|_| q.number("cursor", None, 64, false))
            .transpose()?;
        if from_word.is_some() && cursor.is_some() {
            return Err(Error::bad("Specify from_word or cursor, not both"));
        }
        let limit = q.limit(100, MAX_PAGE)?;
        let budget = budget_of(&q)?;
        let folder = self.recording_folder(&q).await?;
        let asked = self.waited_reader(&q).await?;
        let (stream, reader) = (asked.stream, asked.reader.clone());
        let mut answer = self
            .blocking(move || {
                let mut values = match Values::open(&folder).map_err(failure)? {
                    Found::Values(values) => values,
                    Found::Nothing => {
                        return Err(Error::new(
                            404,
                            format!(
                                "Replay {number} wrote no values: it was not asked to read any by name (--values of tools/replay-recording.py)"
                            ),
                        ));
                    }
                    Found::OtherForm => {
                        return Err(Error::new(
                            409,
                            format!(
                                "The values of replay {number} are not in the form read here ({SCHEMA}): play the recording again with tools/replay-recording.py"
                            ),
                        )
                        .with_code(Code::StateConflict));
                    }
                };
                if let Some(site) = site
                    && site as usize >= values.sites.len()
                {
                    return Err(Error::bad(format!(
                        "The recipe of replay {number} has no site {site}: it has {}, numbered from 0",
                        values.sites.len()
                    )));
                }
                let from = match (cursor, from_word) {
                    (Some(at), _) if !values.is_a_start(at).map_err(failure)? => {
                        return Err(Error::bad("cursor must be the next_cursor of a page"));
                    }
                    (Some(at), _) => at,
                    (None, Some(word)) => values.row_at_word(word).map_err(failure)?,
                    (None, None) => values.first,
                };
                let mut page = values
                    .page(from, site, limit, Instant::now() + budget)
                    .map_err(failure)?;
                let found = reader
                    .steps_of_rows(&values.sites, &mut page.rows, budget)
                    .map_err(failure)?;
                // The rows whose steps the time was not enough for come with the
                // next page. A page has one row at least, so that it goes on.
                if let Some(left) = page.rows.get(found.max(1)) {
                    page.next = Some(left.start);
                    page.rows.truncate(found.max(1));
                }
                let progress = reader.progress().map_err(failure)?;
                let without = page.rows.iter().filter(|row| row.step.is_none()).count();
                let mut answer = json!({
                    "schema": "recording-values-v1",
                    "stream": stream,
                    "sites": values.sites,
                    "total_rows": values.rows,
                    "rows": page.rows,
                    "rows_without_step": without,
                    "cut": values.cut,
                    "next_cursor": page.next.map(|at| at.to_string()),
                    "index": progress,
                });
                note_partial(&mut answer, &progress, None);
                Ok(answer)
            })
            .await?;
        note_wait(&mut answer, &asked);
        Ok(answer)
    }
}
