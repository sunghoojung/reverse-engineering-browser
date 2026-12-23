//! What a request to the recording routes may say, read from its query.
use super::{DEFAULT_BUDGET_MS, MAX_BUDGET_MS, Query};
use crate::{
    error::{Error, Result},
    event_query,
    recording_stream::walk::FuncKey,
};
use std::time::Duration;

/// How long the request waits for what it reads, `default` milliseconds when
/// it does not say, none when it does not wait.
pub(in crate::app) fn wait_of(q: &Query, default: u64) -> Result<Option<Duration>> {
    let ms = q.number("wait_ms", Some(&default.to_string()), 64, false)?;
    if ms > event_query::MAX_WAIT_MS {
        return Err(Error::bad(format!(
            "wait_ms must be between 0 and {}",
            event_query::MAX_WAIT_MS
        )));
    }
    Ok((ms > 0).then(|| Duration::from_millis(ms)))
}

/// `kind=wasm` is true, `kind=js` is false, absent is none.
pub(super) fn optional_kind(q: &Query) -> Result<Option<bool>> {
    match q.one("kind")? {
        None => Ok(None),
        Some("wasm") => Ok(Some(true)),
        Some("js") => Ok(Some(false)),
        Some(_) => Err(Error::bad("kind must be wasm or js")),
    }
}

pub(super) fn optional_u32(q: &Query, key: &str) -> Result<Option<u32>> {
    q.one(key)?
        .map(|_| q.number(key, None, 32, false).map(|n| n as u32))
        .transpose()
}

/// The function a request about one place must name.
pub(super) fn required_function(q: &Query) -> Result<FuncKey> {
    let wasm = optional_kind(q)?.ok_or_else(|| Error::bad("kind is required: wasm or js"))?;
    let id = q.number("id", None, 32, false)? as u32;
    let func = if wasm {
        q.number("function", None, 32, false)? as u32
    } else {
        if q.one("function")?.is_some_and(|f| f != "0") {
            return Err(Error::bad(
                "A JavaScript function has no function index: leave function out",
            ));
        }
        0
    };
    Ok(FuncKey { wasm, id, func })
}

pub(super) fn optional_step(q: &Query) -> Result<Option<u64>> {
    q.one("after_step")?
        .map(|_| q.number("after_step", None, 64, false))
        .transpose()
}

pub(super) fn budget_of(q: &Query) -> Result<Duration> {
    let ms = q.number("budget_ms", Some("2000"), 32, false)?;
    if ms == 0 || ms > MAX_BUDGET_MS {
        return Err(Error::bad(format!(
            "budget_ms must be 1 to {MAX_BUDGET_MS} (default {DEFAULT_BUDGET_MS})"
        )));
    }
    Ok(Duration::from_millis(ms))
}

/// `<1 for Wasm, 0 for JavaScript>:<id>:<function>`, the last function a
/// listing returned.
pub(super) fn parse_function_cursor(text: &str) -> Result<FuncKey> {
    let invalid = || Error::bad("cursor is not one this API returned");
    let mut parts = text.split(':');
    let (Some(kind), Some(id), Some(func), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid());
    };
    Ok(FuncKey {
        wasm: match kind {
            "0" => false,
            "1" => true,
            _ => return Err(invalid()),
        },
        id: id.parse().map_err(|_| invalid())?,
        func: func.parse().map_err(|_| invalid())?,
    })
}
