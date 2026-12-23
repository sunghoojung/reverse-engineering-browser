//! One comparison's report and its pages: the two modules analyzed and
//! matched, the summary and omissions, and each page of rows kept under the
//! MCP server's inline limit.
use super::{
    Budget, FINGERPRINT_VERSION, Limits, MAX_BODY_BYTES, MAX_CANDIDATES, MAX_COMPARISONS,
    MAX_NEIGHBOURHOOD, METHODS, MIN_ADDRESS, Matcher, Module, PAGE_BYTES, PAGE_MAX_ROWS, Report,
    Row, SIMILARITY_THRESHOLD, STATUSES, Side, TIE_MARGIN, UNCLASSIFIED, WHAT, analyze::analyze,
};
use crate::{
    count_text::plural,
    error::{Error, Result, check_cancelled},
};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

fn sides(module: Module) -> (Vec<Side>, Vec<String>) {
    let sides = module
        .funcs
        .into_iter()
        .map(|f| Side {
            index: f.index,
            start: f.start,
            end: f.end,
            name: f.section_name.or(f.export),
            import: f.import.map(|i| (i.module, i.name)),
            ty: f.ty,
            instructions: f.shape.instructions,
            normalized: f.normalized,
            structure: f.structure,
        })
        .collect();
    (sides, module.type_text)
}

#[cfg(test)]
pub(super) fn compare(a_bytes: &[u8], b_bytes: &[u8], a: Value, b: Value) -> Result<Report> {
    compare_with(
        a_bytes,
        b_bytes,
        a,
        b,
        Limits::DEFAULT,
        &AtomicBool::new(false),
    )
}

/// A cancelled request gets an error, not the part compared before the
/// flag was seen.
pub(super) fn compare_with(
    a_bytes: &[u8],
    b_bytes: &[u8],
    a: Value,
    b: Value,
    limits: Limits,
    cancelled: &AtomicBool,
) -> Result<Report> {
    let mut budget = Budget::new(limits, cancelled);
    let mut omissions = Vec::new();
    let module_a = analyze(a_bytes, "A", &mut budget, &mut omissions)?;
    let module_b = analyze(b_bytes, "B", &mut budget, &mut omissions)?;
    if module_a.declared() == 0 || module_b.declared() == 0 {
        omissions.push(
            "A module declares no functions, so every function of the other is added or removed."
                .into(),
        );
    }
    let mut matcher = Matcher::new(&module_a, &module_b, budget);
    matcher.same_index_space = module_a.index_sections.len() == module_b.index_sections.len()
        && module_a
            .index_sections
            .iter()
            .zip(&module_b.index_sections)
            .all(|((x, xr), (y, yr))| x == y && a_bytes[xr.clone()] == b_bytes[yr.clone()]);
    let (rows, groups, budget, structural_incomplete) = matcher.run();
    check_cancelled(cancelled, WHAT)?;
    let mut counts = [0u64; 7];
    let mut methods = [0u64; 7];
    for row in &rows {
        counts[row.status as usize] += 1;
        if row.a.is_some()
            && row.b.is_some()
            && let Some(method) = row.method
        {
            methods[method as usize] += 1;
        }
    }
    if let Some((step, reason)) = budget.stopped {
        omissions.push(format!(
            "The {step} step stopped at the {reason}; {} unclassified, not added or removed.",
            plural(
                counts[UNCLASSIFIED as usize],
                "unmatched function is",
                "unmatched functions are"
            )
        ));
    }
    if structural_incomplete {
        omissions.push(
            "The structural pass did not score every candidate, so none of its pairs or ties were kept."
                .into(),
        );
    }
    let side_meta = |mut meta: Value, module: &Module| {
        meta["imported_functions"] = json!(module.imported);
        meta["defined_functions"] = json!(module.defined);
        meta["analyzed_functions"] = json!(module.funcs.len());
        meta
    };
    let a = side_meta(a, &module_a);
    let b = side_meta(b, &module_b);
    let matched = methods.iter().sum::<u64>();
    let summary = json!({
        "matched": matched,
        "statuses": STATUSES.iter().zip(counts).map(|(name, count)| (name.to_string(), json!(count))).collect::<serde_json::Map<_, _>>(),
        "methods": METHODS.iter().zip(methods).map(|(name, count)| (name.to_string(), json!(count))).collect::<serde_json::Map<_, _>>(),
        "ambiguous_groups": groups.len(),
        "comparisons": budget.comparisons,
        "elapsed_ms": budget.started.elapsed().as_millis() as u64,
    });
    // Complete means nothing was left uncompared. A note such as "this
    // module declares no functions" describes a complete answer.
    let complete = budget.stopped.is_none()
        && !structural_incomplete
        && !module_a.truncated
        && !module_b.truncated;
    let (a_sides, a_types) = sides(module_a);
    let (b_sides, b_types) = sides(module_b);
    Ok(Report {
        a,
        b,
        a_sides,
        b_sides,
        a_types,
        b_types,
        rows,
        groups: groups.iter().map(|g| (g.a.len(), g.b.len())).collect(),
        summary,
        omissions,
        complete,
    })
}

/// Which rows a page returns.
pub struct Page {
    pub offset: usize,
    pub limit: usize,
    pub statuses: Option<Vec<String>>,
}

impl Page {
    /// A validated page request: `limit` is 1 to `PAGE_MAX_ROWS`, and an
    /// unknown or repeated status is refused.
    pub fn new(offset: usize, limit: usize, statuses: Option<&str>) -> Result<Self> {
        if limit == 0 || limit > PAGE_MAX_ROWS {
            return Err(Error::bad("row_limit is 1 to 1000"));
        }
        Ok(Self {
            offset,
            limit,
            statuses: statuses.map(requested_statuses).transpose()?,
        })
    }
}

/// Parses a `status` request into known status names, refusing an unknown or
/// repeated one instead of widening to every row.
pub fn requested_statuses(raw: &str) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for name in raw.split(',') {
        if !STATUSES.contains(&name) {
            return Err(Error::bad(format!(
                "A WASM module diff status names only: {}",
                STATUSES.join(", ")
            )));
        }
        if names.iter().any(|known| known == name) {
            return Err(Error::bad("Name each WASM module diff status once"));
        }
        names.push(name.to_owned());
    }
    Ok(names)
}

fn hex16(value: u64) -> String {
    format!("{value:016x}")
}

fn side_json(side: &Side, types: &[String]) -> Value {
    let defined = side.import.is_none();
    json!({
        "function": side.index,
        "byte_offset": side.start,
        "byte_end": side.end,
        "name": side.name,
        "import": side.import.as_ref().map(|(module, name)| json!({"module": module, "name": name})),
        "type": types.get(side.ty as usize).cloned().unwrap_or_else(|| format!("type {}", side.ty)),
        "instructions": defined.then_some(side.instructions),
        "normalized": defined.then(|| hex16(side.normalized)),
        "structure": defined.then(|| hex16(side.structure)),
    })
}

fn row_json(report: &Report, row: &Row) -> Value {
    let a = |index: u32| side_json(&report.a_sides[index as usize], &report.a_types);
    let b = |index: u32| side_json(&report.b_sides[index as usize], &report.b_types);
    let mut value = json!({
        "status": STATUSES[row.status as usize],
        "method": row.method.map(|m| METHODS[m as usize]),
        "score": row.method.map(|_| (row.score * 1000.0).round() / 1000.0),
        "a": row.a.map(a),
        "b": row.b.map(b),
    });
    if let Some(id) = row.group {
        let (in_a, in_b) = report.groups[id as usize];
        value["group"] = json!({"id": id, "a": in_a, "b": in_b});
    }
    value
}

/// Bytes `value` adds to a pretty-printed document as an element of the
/// top-level `rows` array: its own pretty text, indented four more spaces on
/// every line, and a separator.
fn pretty_row_bytes(value: &Value) -> usize {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.len() + 4 * (text.matches('\n').count() + 1) + 2
}

pub(super) fn render(report: &Report, page: &Page) -> Result<Value> {
    let selected = |row: &&Row| {
        page.statuses.as_ref().is_none_or(|names| {
            names
                .iter()
                .any(|name| name == STATUSES[row.status as usize])
        })
    };
    let total = report.rows.iter().filter(selected).count();
    if page.offset > total {
        return Err(Error::bad("row_offset exceeds the row count"));
    }
    let document = |rows: Vec<Value>| {
        let next = page.offset + rows.len();
        json!({
            "schema": "wasm-module-diff-v1",
            "fingerprint_version": FINGERPRINT_VERSION,
            "artifact_id": report.a["artifact_id"],
            "compare_artifact_id": report.b["artifact_id"],
            "status": if report.complete { "complete" } else { "partial" },
            "a": report.a,
            "b": report.b,
            "summary": report.summary,
            "requested_statuses": page.statuses,
            "row_window": {
                "offset": page.offset,
                "rows": rows.len(),
                "total_rows": total,
                "next_offset": if next < total { json!(next) } else { Value::Null },
            },
            "rows": rows,
            "omissions": report.omissions,
            "limits": {
                "max_body_bytes": MAX_BODY_BYTES,
                "max_comparisons": MAX_COMPARISONS,
                "max_candidates_per_function": MAX_CANDIDATES,
                "max_neighbourhood": MAX_NEIGHBOURHOOD,
                "max_page_rows": PAGE_MAX_ROWS,
                "page_bytes": PAGE_BYTES,
                "similarity_threshold": SIMILARITY_THRESHOLD,
                "tie_margin": TIE_MARGIN,
                "min_address": MIN_ADDRESS,
            },
            "notice": "Static comparison of declared function bodies. A match is a correspondence hypothesis with its method and score, not proof of equal behavior. Neither module was executed.",
        })
    };
    let pretty =
        |value: &Value| serde_json::to_string_pretty(value).map_or(usize::MAX, |t| t.len());
    let mut budget = PAGE_BYTES.saturating_sub(pretty(&document(Vec::new())));
    let mut kept = Vec::new();
    for row in report
        .rows
        .iter()
        .filter(selected)
        .skip(page.offset)
        .take(page.limit)
    {
        let value = row_json(report, row);
        let size = pretty_row_bytes(&value);
        if !kept.is_empty() && size > budget {
            break;
        }
        budget = budget.saturating_sub(size);
        kept.push(value);
    }
    // The estimate is exact for rows; this only guards the window numbers,
    // which grow by a digit or two with the row count.
    let mut built = document(kept.clone());
    while kept.len() > 1 && pretty(&built) > PAGE_BYTES {
        kept.pop();
        built = document(kept.clone());
    }
    Ok(built)
}
