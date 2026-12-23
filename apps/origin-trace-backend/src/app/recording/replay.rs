//! What an answer read from a replay says of itself: which replay it was, and
//! up to which of its steps it is known to be what the page did.

use super::{App, Query, failure};
use crate::{
    error::Result,
    recording_stream::{
        replays::{self, Replay},
        service::Proven,
    },
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The replay a request names.
pub(super) fn number_of(q: &Query) -> Result<Option<u64>> {
    q.one("replay")?
        .map(|_| q.number("replay", None, 64, false))
        .transpose()
}

/// Why a replay does not hold a stream, and which replay does: each plays one
/// stream of the recording and holds no other.
pub(super) fn other_stream(session: &Path, number: u64, stream: u64) -> Result<String> {
    let all = replays::list(session).map_err(failure)?;
    let played = all
        .iter()
        .find(|one| one.number == number)
        .and_then(|one| one.recorded_stream)
        .map_or(String::new(), |played| {
            format!("played stream {played} and ")
        });
    let others: Vec<String> = all
        .iter()
        .filter(|one| one.recorded_stream == Some(stream) && one.has_an_answer())
        .map(|one| format!("{} ({})", one.number, one.verdict))
        .collect();
    let instead = if others.is_empty() {
        format!("no replay of this session played stream {stream}")
    } else {
        format!("stream {stream} is in replay {}", others.join(", "))
    };
    Ok(format!(
        "Replay {number} {played}holds no stream {stream}: {instead}"
    ))
}

impl App {
    /// The replay a request about a recording names with `replay`, for its
    /// answer to carry: what is read there was not captured from the page.
    pub(in crate::app) async fn recording_replay(
        &self,
        path: &str,
        q: &Query,
    ) -> Result<Option<Replay>> {
        if !path.starts_with("/api/recording/") {
            return Ok(None);
        }
        let Some(number) = number_of(q)? else {
            return Ok(None);
        };
        let session = self.session_folder()?;
        self.blocking(move || Ok(Some(replays::open(&session, number).map_err(failure)?.1)))
            .await
    }

    /// The folder whose `recording/` a request reads: the session's, or that of
    /// the replay it names.
    pub(super) async fn recording_folder(&self, q: &Query) -> Result<PathBuf> {
        let session = self.session_folder()?;
        let Some(number) = number_of(q)? else {
            return Ok(session);
        };
        self.blocking(move || Ok(replays::open(&session, number).map_err(failure)?.0))
            .await
    }

    /// Says in an answer that a replay wrote what it holds. One that went its own
    /// way ran on with steps the page never took, and its stream is as whole as
    /// any other: so no `complete` and no `verdict` of it stands, and the answer
    /// says from which step on nothing is proven.
    pub(in crate::app) async fn mark_replay(
        &self,
        value: &mut Value,
        replay: Replay,
    ) -> Result<()> {
        value["replay"] = json!(replay);
        if value["recording"].is_object() {
            limit_verdict(&mut value["recording"], &replay);
        }
        if !replay.went_its_own_way() {
            return Ok(());
        }
        let (session, service) = (self.session_folder()?, self.recordings.clone());
        let asked = replay.clone();
        let proven = self
            .blocking(move || {
                let (folder, _) = replays::open(&session, asked.number).map_err(failure)?;
                Ok(service
                    .proven(&session, &folder, &asked)
                    .map_err(|error| error.to_string()))
            })
            .await?;
        if let Ok(Some(proven)) = &proven {
            value["replay"]["proven_to_word"] = json!(proven.word);
            value["replay"]["proven_to_step"] = json!(proven.step);
        }
        if value["complete"] == true {
            value["complete"] = json!(false);
        }
        let said = unproven(&replay, &proven);
        value["incomplete"] = json!(match value["incomplete"].as_str() {
            Some(before) => format!("{said} {before}"),
            None => said,
        });
        Ok(())
    }
}

/// The verdict of a replay's recording is about the stream the replay wrote.
/// Read as one about the page, `complete` is wrong for all but a full match.
fn limit_verdict(recording: &mut Value, replay: &Replay) {
    let number = replay.number;
    let place = match (replay.agreed_to_word, replay.recorded_stream) {
        (Some(word), Some(stream)) => format!(" at word {word} of stream {stream}"),
        _ => String::new(),
    };
    let reason = match replay.verdict {
        "left" => {
            format!("replay {number} left the recording{place}: from there on it is another run")
        }
        "refused" => format!("replay {number} could not go on{place}"),
        "matched_incomplete" => format!("the recording that replay {number} matched is not whole"),
        _ => return,
    };
    recording["complete"] = json!(false);
    recording["verdict"] = json!("not_complete");
    if let Some(reasons) = recording["reasons"].as_array_mut() {
        reasons.push(json!(reason));
    }
}

fn unproven(replay: &Replay, proven: &std::result::Result<Option<Proven>, String>) -> String {
    let what = if replay.verdict == "left" {
        format!("Replay {} left the recording", replay.number)
    } else {
        format!("Replay {} could not go on", replay.number)
    };
    match proven {
        Ok(Some(Proven { step: Some(0), .. })) => {
            format!("{what}: none of its steps is proven to be what the page did.")
        }
        Ok(Some(Proven {
            step: Some(step), ..
        })) => format!("{what}: only its steps below {step} are proven to be what the page did."),
        Ok(Some(Proven { step: None, .. })) => format!(
            "{what}, and its index does not say yet from which step on. Ask again with wait_ms."
        ),
        Ok(None) => format!("{what}, and nothing says at which of its steps: take none as proven."),
        Err(error) => format!(
            "{what}, and at which of its steps could not be read ({error}): take none as proven."
        ),
    }
}
