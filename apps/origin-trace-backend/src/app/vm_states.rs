//! Routes about the states of guest VMs: what a replay of the recording saw in the
//! registers, the stack and the memory of an interpreter at every one of its steps.
//!
//! Reading starts nothing. Only the action `start` runs recorded code, and it has to
//! say so. Every answer about a machine is read from one replay, which `replay`
//! names, and carries what that replay was.
use super::{App, Query, recording::wait_of};
use crate::{
    error::{Error, Result},
    validation,
    vm_replay::{self, Asked, Only, Start},
    vm_state::view::{Open, Wanted},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const SCHEMA: &str = "vm-states-v1";
const POLL: Duration = Duration::from_millis(100);
/// What every question about one machine takes.
const MACHINE: [&str; 5] = ["replay", "site", "position", "program", "operation_offset"];
/// How far from the position the operation can be said to be.
const MOST_OFFSET: i64 = 64;
/// Rows of one page.
const MAX_ROWS: usize = 1000;
/// Items of each list one state shows.
const MAX_ITEMS: usize = 256;
/// Characters, items or bytes of one read of a value.
const MAX_READ: u64 = 65_536;
/// Rows and columns of a set of pictures.
const MAX_PICTURES: usize = 64;
const MAX_COLUMNS: u32 = 2000;

fn step(q: &Query, name: &str, default: Option<&str>) -> Result<u32> {
    Ok(q.number(name, default, 32, false)? as u32)
}

fn optional_step(q: &Query, name: &str) -> Result<Option<u32>> {
    q.one(name)?
        .is_some()
        .then(|| step(q, name, None))
        .transpose()
}

fn optional_place(q: &Query, name: &str) -> Result<Option<i64>> {
    let parse = |text: &str| {
        text.parse()
            .map_err(|_| Error::bad(format!("{name} must be a whole number")))
    };
    q.one(name)?.map(parse).transpose()
}

impl App {
    pub(super) async fn vm_states_route(&self, path: &str, q: Query) -> Result<Value> {
        let mut answer = match path {
            "/api/recording/states" => return self.vm_state_list(q).await,
            "/api/recording/states/machine" => {
                q.only(&MACHINE, &["limit"])?;
                let limit = q.limit(MAX_ROWS, MAX_ROWS)?;
                self.vm_machine(&q, move |open| Ok(open.overview(limit)))
                    .await?
            }
            "/api/recording/states/program" => {
                q.only(&MACHINE, &["code", "from", "limit"])?;
                let (from, limit) = (optional_place(&q, "from")?, q.limit(200, MAX_ROWS)?);
                let code = step(&q, "code", Some("0"))?;
                self.vm_machine(&q, move |open| open.program(code, from, limit))
                    .await?
            }
            "/api/recording/states/steps" => {
                q.only(
                    &MACHINE,
                    &["step", "limit", "operation", "at", "code", "writes"],
                )?;
                let (from, limit) = (step(&q, "step", Some("0"))?, q.limit(100, MAX_ROWS)?);
                let filters = [q.one("operation")?, q.one("at")?, q.one("writes")?];
                if filters.iter().flatten().count() > 1 {
                    return Err(Error::bad("Give one of operation, at and writes"));
                }
                let code = optional_step(&q, "code")?;
                if code.is_some() && filters[1].is_none() {
                    return Err(Error::bad("code goes with at"));
                }
                let wanted = match filters {
                    [Some(op), ..] => Wanted::Op(op.to_owned()),
                    [_, Some(_), _] => Wanted::Place(optional_place(&q, "at")?.unwrap_or(0), code),
                    [.., Some(cell)] => Wanted::Writes(cell.to_owned()),
                    _ => Wanted::All,
                };
                self.vm_machine(&q, move |open| open.steps(from, limit, &wanted))
                    .await?
            }
            "/api/recording/states/at" => {
                q.only(&MACHINE, &["step", "compare_with", "items"])?;
                let (at, against) = (step(&q, "step", None)?, optional_step(&q, "compare_with")?);
                let items = q
                    .number("items", Some("64"), 32, true)?
                    .min(MAX_ITEMS as u64) as usize;
                self.vm_machine(&q, move |open| open.state(at, against, items))
                    .await?
            }
            "/api/recording/states/value" => {
                q.only(&MACHINE, &["cell", "step", "offset", "limit"])?;
                let (cell, at) = (q.required("cell")?.to_owned(), step(&q, "step", None)?);
                let offset = q.number("offset", Some("0"), 64, false)?;
                let limit = q.number("limit", Some("256"), 64, true)?.min(MAX_READ);
                self.vm_machine(&q, move |open| open.look(&cell, at, offset, limit))
                    .await?
            }
            "/api/recording/states/trace" => {
                q.only(&MACHINE, &["cell", "step", "direction", "limit"])?;
                let (cell, at) = (q.required("cell")?.to_owned(), step(&q, "step", None)?);
                let forward = match q.one("direction")? {
                    None | Some("back") => false,
                    Some("forward") => true,
                    Some(_) => return Err(Error::bad("direction is back or forward")),
                };
                let limit = q.limit(100, MAX_ROWS)?;
                self.vm_machine(&q, move |open| open.trace(&cell, at, forward, limit))
                    .await?
            }
            "/api/recording/states/pictures" => {
                q.only(&MACHINE, &["cells", "from", "to", "columns"])?;
                let cells: Vec<String> =
                    q.required("cells")?.split(',').map(str::to_owned).collect();
                if cells.len() > MAX_PICTURES {
                    return Err(Error::bad(format!("cells names at most {MAX_PICTURES}")));
                }
                let (from, to) = (step(&q, "from", Some("0"))?, optional_step(&q, "to")?);
                let columns = q
                    .number("columns", Some("240"), 32, true)?
                    .min(MAX_COLUMNS.into()) as u32;
                self.vm_machine(&q, move |open| {
                    let cells: Vec<&str> = cells.iter().map(String::as_str).collect();
                    open.pictures(
                        &cells,
                        from,
                        to.unwrap_or(open.machine.steps() - 1),
                        columns,
                    )
                })
                .await?
            }
            _ => return Err(Error::new(404, "Application resource not found")),
        };
        answer["schema"] = json!(SCHEMA);
        Ok(answer)
    }

    /// Asks one machine something. When this request goes away and no other waits for the
    /// same machine, the search for what it is ends.
    async fn vm_machine(
        &self,
        q: &Query,
        ask: impl FnOnce(&Open) -> std::result::Result<Value, String> + Send + 'static,
    ) -> Result<Value> {
        let asked = Asked {
            replay: q.number("replay", None, 64, false)?,
            site: q.number("site", Some("0"), 64, false)?,
            position: q.one("position")?.map(str::to_owned),
            program: q.one("program")?.map(str::to_owned),
            operation_offset: optional_place(q, "operation_offset")?,
        };
        if asked
            .operation_offset
            .is_some_and(|offset| offset.abs() > MOST_OFFSET)
        {
            return Err(Error::bad(format!(
                "operation_offset is between -{MOST_OFFSET} and {MOST_OFFSET}"
            )));
        }
        let (session, states) = (self.session_folder()?, self.vm_replay.clone());
        let site = asked.site;
        let caller = self
            .blocking(move || states.machines.ask(&session, &asked))
            .await?;
        // No reader slot is held while it is found out what the machine is.
        let open = caller.found().await?;
        self.blocking(move || {
            let mut answer = ask(&open).map_err(Error::bad)?;
            answer["site"] = json!(site);
            Ok(answer)
        })
        .await
    }

    /// The replays that have states, and the job that makes one.
    async fn vm_state_list(&self, q: Query) -> Result<Value> {
        q.only(&["wait_ms"], &[])?;
        let wait = wait_of(&q, 0)?;
        let began = Instant::now();
        let _waiter = self.recording_waiter(wait)?;
        while let Some(wait) = wait
            && self.vm_replay.jobs.is_running()
            && began.elapsed() < wait
        {
            tokio::time::sleep(POLL).await;
        }
        let (session, states) = (self.session_folder()?, self.vm_replay.clone());
        self.blocking(move || {
            // The job first: when it says that it is over, its replay is in the list.
            let job = states.jobs.state();
            let replays = vm_replay::list(&session)?;
            states.machines.keep_only(&replays);
            Ok(json!({
                "schema": SCHEMA, "tools": states.jobs.tools(), "recording": states.jobs.recording()?,
                "job": job, "replays": replays,
            }))
        })
        .await
    }

    /// `start` runs the page's recorded code again, offline, and `stop` ends that.
    pub(super) async fn vm_state_action(&self, value: &Value) -> Result<Value> {
        let states = self.vm_replay.clone();
        match value["action"].as_str() {
            Some("start") => {
                let start = start_of(value)?;
                self.blocking(move || Ok(json!({"ok": true, "job": states.jobs.start(start)?})))
                    .await
            }
            Some("stop") => {
                validation::fields(value, &["action"], "VM state action")?;
                Ok(json!({"ok": true, "stopping": states.jobs.stop(), "job": states.jobs.state()}))
            }
            _ => Err(Error::bad("The action is start or stop")),
        }
    }
}

fn start_of(value: &Value) -> Result<Start> {
    let known = [
        "action",
        "confirm_offline_execution",
        "stream",
        "most_steps",
        "dispatcher",
    ];
    if let Some(key) = value
        .as_object()
        .into_iter()
        .flatten()
        .map(|one| one.0)
        .find(|key| !known.contains(&key.as_str()))
    {
        return Err(Error::bad(format!("Unknown field {key}")));
    }
    if value["confirm_offline_execution"] != json!(true) {
        return Err(Error::bad(
            "This runs the page's recorded code again on this machine, without a network. Send confirm_offline_execution true when the session's authorization covers that",
        ));
    }
    let number = |value: &Value, name: &str| match value {
        Value::Null => Ok(None),
        value => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| Error::bad(format!("{name} must be a whole number"))),
    };
    let small = |value: &Value, name: &str| {
        let number = number(value, name)?;
        number
            .map(|one| u32::try_from(one).map_err(|_| Error::bad(format!("{name} is too large"))))
            .transpose()
    };
    let dispatcher = &value["dispatcher"];
    let only = if dispatcher.is_null() {
        None
    } else {
        let kind = dispatcher["kind"]
            .as_str()
            .filter(|kind| ["js", "wasm"].contains(kind));
        let required = |name: &str| {
            small(&dispatcher[name], name)?
                .ok_or_else(|| Error::bad(format!("dispatcher needs {name}")))
        };
        Some(Only {
            kind: kind
                .ok_or_else(|| Error::bad("dispatcher needs kind, js or wasm"))?
                .into(),
            id: required("id")?,
            function: small(&dispatcher["function"], "function")?,
            offset: required("offset")?,
        })
    };
    let most_steps = number(&value["most_steps"], "most_steps")?;
    if most_steps == Some(0) {
        return Err(Error::bad("most_steps must be above 0"));
    }
    Ok(Start {
        stream: number(&value["stream"], "stream")?,
        most_steps,
        only,
    })
}
