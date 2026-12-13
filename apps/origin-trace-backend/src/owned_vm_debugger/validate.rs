//! Validation of each native reply against the session it claims to continue.
use super::{
    PCS,
    model::{Decimal, RecorderStats, Snapshot},
    native::{NativeReply, NativeState, RecorderResult},
    owner::Runtime,
    uncertain,
};
use crate::error::{Cause, Result};

pub(super) fn validate_native(session: &Runtime, reply: &NativeReply, initial: bool) -> Result<()> {
    let v = &reply.view;
    let old = &session.view;
    let malformed = || uncertain(Cause::InvalidReply);
    if v.schema != "reb-owned-vm-helper-v1"
        || v.fixture != session.spec.fixture
        || v.program_id != session.spec.fixture.program()
        || v.fixture_revision != 1
        || v.session_id.0 != session.spec.session
        || v.document_id.0 != 1
        || v.invocation_id.0 != session.spec.generation
        || v.run_generation.0 != session.spec.generation
        || v.tick_units != "monotonic-nanoseconds"
        || !v.snapshot.valid_at(v.fixture, v.executed_count.0)
        || v.executed_count.0 > 9
        || v.retained_count.0 > 64
        || v.retained_count != v.stats.recorded
        || v.stats.recorded.0 > v.executed_count.0
        || v.stats.partial.0 > v.stats.recorded.0
        || v.stats.attempted.0 > v.executed_count.0
        || v.stats
            .recorded
            .0
            .checked_add(v.stats.full.0)
            .and_then(|n| n.checked_add(v.stats.malformed.0))
            != Some(v.stats.attempted.0)
        || v.snapshot.pc.0 != PCS[v.executed_count.0 as usize]
        || v.snapshot.halted != (v.executed_count.0 == 9)
    {
        return Err(malformed());
    }
    if initial {
        if reply.status != 0
            || v.state != NativeState::Paused
            || v.executed_count.0 != 0
            || v.retained_count.0 != 0
            || v.transition.is_some()
            || v.recorder_result.is_some()
            || v.stats != RecorderStats::default()
            || v.snapshot != Snapshot::initial(v.fixture)
        {
            return Err(malformed());
        }
        return Ok(());
    }
    if reply.status != 0 {
        // The only admitted post-handshake operation is execute_one. A close
        // response is never its acknowledgment, and halted must be real HALT.
        if reply.status == 9 || (reply.status == 6 && !v.snapshot.halted) {
            return Err(malformed());
        }
        if v.executed_count != old.executed_count
            || old.current_snapshot.as_ref() != Some(&v.snapshot)
            || v.retained_count != old.retained_count
            || v.state
                != (match reply.status {
                    1 | 7 | 8 => NativeState::Failed,
                    5 => NativeState::Expired,
                    6 => NativeState::Halted,
                    9 => NativeState::Stopped,
                    _ => {
                        if v.snapshot.halted {
                            NativeState::Halted
                        } else {
                            NativeState::Paused
                        }
                    }
                })
            || v.transition.is_some()
            || v.recorder_result.is_some()
            || v.stats != old.recorder.stats
        {
            return Err(malformed());
        }
        return Ok(());
    }
    if v.executed_count.0 != old.executed_count.0.checked_add(1).ok_or_else(malformed)?
        || v.state
            != (if v.snapshot.halted {
                NativeState::Halted
            } else {
                NativeState::Paused
            })
    {
        return Err(malformed());
    }
    let previous = &old.recorder.stats;
    for (a, b) in [
        (v.stats.attempted, previous.attempted),
        (v.stats.recorded, previous.recorded),
        (v.stats.full, previous.full),
        (v.stats.malformed, previous.malformed),
        (v.stats.wrong_document, previous.wrong_document),
        (v.stats.stale_generation, previous.stale_generation),
        (v.stats.exhausted, previous.exhausted),
        (v.stats.expired, previous.expired),
        (v.stats.partial, previous.partial),
    ] {
        if a < b || a.0 - b.0 > 1 {
            return Err(malformed());
        }
    }
    let mut expected_stats = previous.clone();
    let increment = |value: &mut Decimal| -> Result<()> {
        value.0 = value.0.checked_add(1).ok_or_else(malformed)?;
        Ok(())
    };
    match v.recorder_result {
        Some(RecorderResult::Recorded) => {
            increment(&mut expected_stats.attempted)?;
            increment(&mut expected_stats.recorded)?;
            if v.transition
                .as_ref()
                .is_some_and(|r| r.partial || r.before.partial || r.after.partial)
            {
                increment(&mut expected_stats.partial)?;
            }
        }
        Some(RecorderResult::Full) => {
            increment(&mut expected_stats.attempted)?;
            increment(&mut expected_stats.full)?;
        }
        Some(RecorderResult::Malformed) => {
            increment(&mut expected_stats.attempted)?;
            increment(&mut expected_stats.malformed)?;
        }
        Some(RecorderResult::WrongDocument) => increment(&mut expected_stats.wrong_document)?,
        Some(RecorderResult::StaleGeneration) => increment(&mut expected_stats.stale_generation)?,
        Some(RecorderResult::Expired) => increment(&mut expected_stats.expired)?,
        Some(RecorderResult::Exhausted) => increment(&mut expected_stats.exhausted)?,
        Some(RecorderResult::Disabled) => (),
        None => return Err(malformed()),
    }
    if expected_stats != v.stats {
        return Err(malformed());
    }
    match (&v.transition, v.recorder_result) {
        (Some(record), Some(RecorderResult::Recorded)) => {
            if !record.valid(v.fixture)
                || old.records.len() >= 64
                || record.after != v.snapshot
                || old.current_snapshot.as_ref() != Some(&record.before)
                || record.sequence != v.stats.attempted
                || v.retained_count.0 != old.retained_count.0 + 1
                || v.stats.attempted.0 != previous.attempted.0 + 1
                || old
                    .records
                    .last()
                    .is_some_and(|r| r.sequence >= record.sequence || r.tick > record.tick)
            {
                return Err(malformed());
            }
        }
        (None, Some(result)) if result != RecorderResult::Recorded => {
            if v.retained_count != old.retained_count {
                return Err(malformed());
            }
        }
        _ => return Err(malformed()),
    }
    Ok(())
}
