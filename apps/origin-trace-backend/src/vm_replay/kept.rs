//! What the job knows of a replay it made, in a file beside the states: which places
//! were followed, what the whole search came to, and which older replays it took the
//! place of. A replay that a person made with the command has no such file, and is never
//! touched.
use super::read_report;
use crate::recording_stream::replays::{self, FOLLOWED, Replay};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

const SCHEMA: &str = "reb-vm-followed-v1";

/// Writes beside the states what is known of each site. Only a help for whoever
/// reads them: without it the sites have no names.
pub fn keep(folder: &Path, sites: &[Value]) {
    write(folder, &json!({"schema": SCHEMA, "sites": sites}));
}

/// Writes there what the search came to that left this replay. The backend that ran it
/// forgets that, and without it nobody knows later that a thread was not searched.
pub fn came_to(folder: &Path, search: Value) {
    let known = read_report(&folder.join(FOLLOWED));
    if let Some(mut known) = known.filter(|known| known["schema"] == SCHEMA) {
        known["search"] = search;
        write(folder, &known);
    }
}

fn write(folder: &Path, known: &Value) {
    let path = folder.join(FOLLOWED);
    let _ = std::fs::remove_file(&path);
    let _ = crate::write_private_noclobber(&path, known.to_string().as_bytes());
}

fn report(folder: &Path) -> Value {
    read_report(&folder.join("replay.json")).unwrap_or_default()
}

/// Why a site of a replay has no states, when it has none.
pub fn not_reached(folder: &Path, site: usize) -> Option<String> {
    let report = report(folder);
    let told = &report["values"]["sites"][site];
    if told["states"].as_u64() != Some(0) {
        return None;
    }
    let why = told["problem"].as_str().filter(|why| !why.is_empty());
    Some(why.map_or_else(
        || "The replay did not come to this place".into(),
        |why| format!("No state could be kept at this place: {why}"),
    ))
}

/// The places a replay of the job followed, each with the steps it has of it. `None`
/// for a replay that the job did not make.
fn places(folder: &Path) -> Option<HashMap<String, u64>> {
    let known = read_report(&folder.join(FOLLOWED)).filter(|known| known["schema"] == SCHEMA)?;
    let report = report(folder);
    let sites = known["sites"].as_array()?.iter().enumerate();
    let place = |(nth, site): (usize, &Value)| {
        let one = &site["dispatcher"];
        let place = json!([
            one["kind"],
            one["id"],
            one["function"],
            one["offset"],
            one["module_sha256"]
        ]);
        let steps = report["values"]["sites"][nth]["states"].as_u64();
        (place.to_string(), steps.unwrap_or(0))
    };
    Some(sites.map(place).collect())
}

/// Notes in the replay `number` which older ones of the job it takes the place of, and
/// gives their folders: those of the same thread that have no place it has not, and of
/// none more steps. One that left the recording has steps of its own, which count for
/// nothing.
pub fn take_the_place_of_older(session: &Path, number: u64) -> Vec<PathBuf> {
    let at = |number: u64| session.join(replays::FOLDER).join(number.to_string());
    let all = replays::list(session).unwrap_or_default();
    let newer = all.iter().find(|one| one.number == number);
    let Some(newer) = newer.filter(|one| one.verdict.starts_with("matched")) else {
        return Vec::new();
    };
    let Some(own) = places(&at(number)) else {
        return Vec::new();
    };
    let is_replaced = |one: &&Replay| {
        let same = one.number < number && one.recorded_stream == newer.recorded_stream;
        let theirs = same.then(|| places(&at(one.number))).flatten();
        theirs.is_some_and(|theirs| {
            theirs.iter().all(|(place, steps)| {
                let has = own.get(place).copied();
                has.is_some_and(|has| has >= *steps || one.went_its_own_way())
            })
        })
    };
    let older: Vec<u64> = all
        .iter()
        .filter(is_replaced)
        .map(|one| one.number)
        .collect();
    if older.is_empty() {
        return Vec::new();
    }
    // A number that was replaced before is found here all the same.
    let mut gone: Vec<u64> = older
        .iter()
        .flat_map(|one| replays::replaces(&at(*one)))
        .collect();
    gone.extend(&older);
    gone.sort_unstable();
    let mut known = read_report(&at(number).join(FOLLOWED)).unwrap_or_default();
    known["replaces"] = json!(gone);
    write(&at(number), &known);
    older.into_iter().map(at).collect()
}
