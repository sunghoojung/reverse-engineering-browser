//! Calls the versioned Origin Trace loopback API by operation ID and serves
//! it as a stdio MCP server. Each command family lives in a child module under
//! `reb_api/`.
use clap::Parser;
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::Path,
};

#[path = "reb_api/catalog.rs"]
mod catalog;
#[path = "reb_api/cli.rs"]
mod cli;
#[path = "reb_api/endpoint.rs"]
mod endpoint;
#[path = "reb_api/exchange.rs"]
mod exchange;
#[path = "reb_api/mcp.rs"]
mod mcp;
#[path = "reb_api/pretty.rs"]
mod pretty;
#[path = "reb_api/session.rs"]
mod session;

use catalog::{describe, describe_text, discovery, operations, read_only_eligible, specification};
use cli::{Action, Options, check_timeout};
use endpoint::{McpEndpointGuard, confirm_mcp_health, endpoint_text, resolve_mcp_endpoint};
use exchange::{ExchangeRequest, bounded_http_error, exchange, ignored_filters, wait_allowance};
use session::run_session;
// The MCP server names these through `super::`.
use catalog::{Operation, missing_parameter, reference_target, resolve};
use endpoint::probe_mcp_health;
use exchange::{CompletedExchange, MEMORY_RESPONSE_BYTES};

async fn run() -> Result<i32, Box<dyn std::error::Error>> {
    let options = Options::parse();
    let spec = specification()?;
    let ops = operations(&spec)?;
    match options.command {
        Action::Spec => {
            println!("{}", serde_json::to_string_pretty(&spec)?);
            Ok(0)
        }
        Action::List { json: machine } => {
            if machine {
                println!("{}", serde_json::to_string_pretty(&discovery(&spec, &ops))?);
            } else {
                for (id, (method, path, _)) in &ops {
                    println!("{id}\t{method}\t{path}");
                }
            }
            Ok(0)
        }
        Action::Mcp {
            base_url,
            endpoint_file,
            session_dir,
            allow_effects,
            allow_session_start,
            omit_content,
            allow_content,
            permission,
            allow_sensitive_capture: _,
            require_live,
            timeout,
        } => {
            check_timeout(timeout)?;
            let admission = match permission.as_deref() {
                Some(level) => mcp::Admission::for_level(&spec, level)?,
                None => mcp::Admission::flags(
                    allow_effects,
                    allow_session_start,
                    omit_content,
                    allow_content,
                ),
            };
            let allow_session_start = admission.allow_session_start;
            if base_url.is_none()
                && endpoint_file.is_none()
                && session_dir.is_none()
                && !allow_session_start
            {
                return Err("Pass --base-url, --endpoint-file or --session-dir; only --permission full can start without one. No server was started.".into());
            }
            let mut guard = McpEndpointGuard {
                endpoint_file: endpoint_file.clone().or_else(|| {
                    session_dir
                        .as_ref()
                        .map(|dir| dir.join("research-ui.endpoint"))
                }),
                require_live,
                retired: false,
                instance_id: None,
            };
            let selected = base_url.is_some() || endpoint_file.is_some() || session_dir.is_some();
            let connected = async {
                let base = resolve_mcp_endpoint(base_url, endpoint_file, session_dir)?;
                guard.instance_id = confirm_mcp_health(&base, timeout, require_live).await?;
                guard.verify_endpoint(&base)?;
                Ok::<_, Box<dyn std::error::Error>>(base)
            }
            .await;
            // With session start allowed, a missing or idle endpoint is the
            // normal state before the first session: serve unbound until
            // start_live_session binds one.
            let base = match connected {
                Ok(base) => Some(base),
                Err(error) if allow_session_start => {
                    if selected {
                        // Tools are advertised in this mode, so drop that clause.
                        let error = error.to_string().replace(" No tools were advertised.", "");
                        eprintln!(
                            "No live session is bound yet ({error}). start_live_session can start one."
                        );
                    }
                    guard.retired = false;
                    guard.instance_id = None;
                    None
                }
                Err(error) => return Err(error),
            };
            mcp::serve(&spec, &ops, base, admission, timeout, guard).await
        }
        Action::Session { command } => run_session(command).await,
        Action::Describe {
            operation_id,
            action,
        } => {
            let operation = ops
                .get(&operation_id)
                .ok_or_else(|| format!("Unknown operation: {operation_id}"))?;
            let detail = describe(&spec, operation, action.as_deref())?;
            println!("{}", describe_text(&detail)?);
            Ok(0)
        }
        Action::Call {
            operation_id,
            base_url,
            endpoint_file,
            params,
            body_file,
            output,
            show_headers,
            json_errors,
            read_only,
            timeout,
        } => {
            let operation = ops
                .get(&operation_id)
                .ok_or_else(|| format!("Unknown operation: {operation_id}"))?;
            let (method, path, definition) = operation;
            if read_only && !read_only_eligible(&spec, definition) {
                return Err(format!(
                    "--read-only rejects operation {}; inspect its execution metadata with describe. No request was sent",
                    definition["operationId"].as_str().unwrap_or("unknown")
                )
                .into());
            }
            check_timeout(timeout)?;
            let binary = definition["responses"]["200"]["content"]
                .get("application/octet-stream")
                .is_some();
            if binary && output.is_none() {
                return Err("Binary responses require --output PATH or --output -".into());
            }
            // An existing output path is refused before any request, so no
            // call runs only to have its answer thrown away. The write itself
            // still refuses a file created in the meantime.
            if let Some(path) = output.as_deref().filter(|path| *path != "-")
                && std::fs::symlink_metadata(path).is_ok()
            {
                return Err(format!("--output {path} already exists. No request was sent").into());
            }
            let mut values = BTreeMap::new();
            for param in params {
                let (name, value) = param
                    .split_once('=')
                    .filter(|(name, _)| !name.is_empty())
                    .ok_or("--param must be NAME=VALUE")?;
                if value.contains(['\r', '\n'])
                    || values.insert(name.to_owned(), value.to_owned()).is_some()
                {
                    return Err("Duplicate parameter or line break in parameter".into());
                }
            }
            let body = if definition.get("requestBody").is_some() {
                let path =
                    body_file.ok_or("Operation requires --body-file PATH or --body-file -")?;
                let mut raw = Vec::new();
                let limit = definition["x-max-body-bytes"]
                    .as_u64()
                    .unwrap_or(2 * 1024 * 1024);
                if path == "-" {
                    std::io::stdin().take(limit + 1).read_to_end(&mut raw)?;
                } else {
                    std::fs::File::open(path)?
                        .take(limit + 1)
                        .read_to_end(&mut raw)?;
                }
                if raw.len() as u64 > limit {
                    return Err("Request body exceeds its byte limit".into());
                }
                Some(raw)
            } else if body_file.is_some() {
                return Err("Operation does not accept a body".into());
            } else {
                None
            };
            let base = endpoint_text(base_url, endpoint_file)?;
            // A success body streams whole into its destination directory,
            // or for stdout into an unnamed private file, and is published
            // only once it is complete and, unless binary, valid JSON.
            let mut destination = match output.as_deref() {
                Some(path) if path != "-" => {
                    Some(origin_trace_backend::NoclobberFile::new(Path::new(path))?)
                }
                _ => None,
            };
            let mut unnamed = match destination {
                Some(_) => None,
                None => Some(tempfile::tempfile()?),
            };
            let completed = exchange(ExchangeRequest {
                method,
                path,
                definition,
                base: &base,
                params: &values,
                body,
                timeout: timeout + wait_allowance(definition, &values),
                json_errors,
                missing_body: "Operation requires --body-file PATH or --body-file -",
                expected_instance: None,
                spool: destination
                    .as_mut()
                    .map(origin_trace_backend::NoclobberFile::file)
                    .or(unnamed.as_mut()),
            })
            .await?;
            if show_headers {
                eprintln!(
                    "{}",
                    json!({"status": completed.status, "headers": completed.headers})
                );
            }
            if completed.unreadable {
                eprintln!(
                    "{}",
                    bounded_http_error(&spec, completed.status, &completed.bytes)
                );
                return Ok(2);
            }
            if completed.status == 304 {
                return Ok(0);
            }
            if !(200..300).contains(&completed.status) {
                if json_errors {
                    eprintln!(
                        "{}",
                        bounded_http_error(&spec, completed.status, &completed.bytes)
                    );
                } else {
                    eprintln!(
                        "HTTP {}: {}",
                        completed.status,
                        String::from_utf8_lossy(&completed.bytes)
                            .chars()
                            .take(500)
                            .collect::<String>()
                    );
                }
                return Ok(1);
            }
            let spool = destination
                .as_mut()
                .map(origin_trace_backend::NoclobberFile::file)
                .or(unnamed.as_mut());
            if let Some(error) = ignored_filters(definition, &values, &completed, spool) {
                eprintln!("{error}");
                return Ok(1);
            }
            let mut stdout = std::io::stdout().lock();
            if let Some(mut destination) = destination {
                if !completed.spooled {
                    destination.file().write_all(&completed.bytes)?;
                }
                destination.persist()?;
            } else if let Some(file) = unnamed.as_mut().filter(|_| completed.spooled) {
                if output.is_some() {
                    std::io::copy(file, &mut stdout)?;
                } else {
                    let mut printed = std::io::BufWriter::new(&mut stdout);
                    pretty::write(std::io::BufReader::new(file), &mut printed)?;
                    writeln!(printed)?;
                    printed.flush()?;
                }
            } else if output.is_some() {
                stdout.write_all(&completed.bytes)?;
            } else {
                pretty::write(completed.bytes.as_slice(), &mut stdout)?;
                writeln!(stdout)?;
            }
            stdout.flush()?;
            Ok(0)
        }
    }
}

#[tokio::main]
async fn run_main() {
    match run().await {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("reb-api: {e}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
#[path = "reb_api/tests.rs"]
mod tests;

fn main() {
    origin_trace_backend::javascript_worker_entry();
    run_main()
}

#[cfg(test)]
origin_trace_backend::javascript_worker_test_entry!();
