//! Command line parsing: opt-in guards, JSON errors and endpoint flags.
use super::*;

#[test]
fn read_only_guard_and_json_discovery_are_opt_in() {
    assert!(matches!(
        Options::try_parse_from(["reb-api", "list"])
            .unwrap()
            .command,
        Action::List { json: false }
    ));
    assert!(matches!(
        Options::try_parse_from(["reb-api", "list", "--json"])
            .unwrap()
            .command,
        Action::List { json: true }
    ));
    let args = [
        "reb-api",
        "call",
        "get_health",
        "--base-url",
        "http://127.0.0.1:7319",
    ];
    assert!(matches!(
        Options::try_parse_from(args).unwrap().command,
        Action::Call {
            read_only: false,
            ..
        }
    ));
    assert!(matches!(
        Options::try_parse_from(args.into_iter().chain(["--read-only"]))
            .unwrap()
            .command,
        Action::Call {
            read_only: true,
            ..
        }
    ));
    assert!(Options::try_parse_from(["reb-api", "call", "get_health", "--read-only"]).is_err());
}

#[test]
fn json_error_mode_is_opt_in_and_does_not_dump_headers() {
    let args = [
        "reb-api",
        "call",
        "get_health",
        "--base-url",
        "http://127.0.0.1:7319",
    ];
    assert!(matches!(
        Options::try_parse_from(args).unwrap().command,
        Action::Call {
            json_errors: false,
            ..
        }
    ));
    assert!(matches!(
        Options::try_parse_from(args.into_iter().chain(["--json-errors"]))
            .unwrap()
            .command,
        Action::Call {
            json_errors: true,
            ..
        }
    ));
    assert!(
        Options::try_parse_from(args.into_iter().chain(["--json-errors", "--show-headers"]))
            .is_err()
    );
}

#[test]
fn mcp_requires_a_loopback_endpoint_and_hides_effects_by_default() {
    assert!(Options::try_parse_from(["reb-api", "mcp"]).is_err());
    assert!(matches!(
        Options::try_parse_from(["reb-api", "mcp", "--base-url", "http://127.0.0.1:7319",])
            .unwrap()
            .command,
        Action::Mcp {
            allow_effects: false,
            ..
        }
    ));
    assert!(matches!(
        Options::try_parse_from([
            "reb-api",
            "mcp",
            "--base-url",
            "http://127.0.0.1:7319",
            "--allow-effects",
        ])
        .unwrap()
        .command,
        Action::Mcp {
            allow_effects: true,
            ..
        }
    ));
    assert!(matches!(
        Options::try_parse_from(["reb-api", "mcp", "--session-dir", "/tmp/session"])
            .unwrap()
            .command,
        Action::Mcp {
            allow_effects: false,
            session_dir: Some(_),
            base_url: None,
            endpoint_file: None,
            ..
        }
    ));
    for extra in [
        vec!["--session-dir", "/tmp/session"],
        vec!["--endpoint-file", "endpoint"],
    ] {
        let mut args = vec!["reb-api", "mcp", "--base-url", "http://127.0.0.1:7319"];
        args.extend(extra);
        assert!(Options::try_parse_from(args).is_err());
    }
    assert!(
        Options::try_parse_from([
            "reb-api",
            "mcp",
            "--endpoint-file",
            "endpoint",
            "--session-dir",
            "/tmp/session",
        ])
        .is_err()
    );
}

#[test]
fn describe_action_flag_is_optional_and_call_still_requires_an_endpoint() {
    assert!(Options::try_parse_from(["reb-api", "list"]).is_ok());
    assert!(Options::try_parse_from(["reb-api", "spec"]).is_ok());
    assert!(Options::try_parse_from(["reb-api", "describe", "capture_action"]).is_ok());
    assert!(
        Options::try_parse_from(["reb-api", "describe", "capture_action", "--action", "stop"])
            .is_ok()
    );
    assert!(Options::try_parse_from(["reb-api", "call", "capture_action"]).is_err());
    assert!(
        Options::try_parse_from([
            "reb-api",
            "call",
            "capture_action",
            "--base-url",
            "http://127.0.0.1:7319",
            "--action",
            "stop"
        ])
        .is_err()
    );
}
