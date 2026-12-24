//! The Console record format: answer deadlines, reply headers, and the
//! reasons a reply status carries without copying page content.
use super::*;
use crate::native_console::wire::{
    MAGIC, NEVER_BEGAN, ResponseHeader, VERSION, answer_deadline, never_began,
};

#[test]
fn browser_work_deadline_grows_with_the_command() {
    assert_eq!(answer_deadline(true, 0), Duration::from_secs(35));
    assert_eq!(answer_deadline(false, 0), Duration::from_secs(6));
    assert_eq!(
        answer_deadline(false, (4 << 20) - 1),
        Duration::from_secs(6)
    );
    assert_eq!(answer_deadline(false, 64 << 20), Duration::from_secs(22));
    // A command at the record bound still has time to be read and parsed.
    assert_eq!(
        answer_deadline(false, u32::MAX as usize),
        Duration::from_secs(6 + 1023)
    );
}

#[test]
fn wire_status_reasons_preserve_native_application_text() {
    for (status, code) in [
        (1, "invalid_request"),
        (2, "target_unavailable"),
        (3, "state_conflict"),
        (4, "application_failed"),
        (5, "command_outcome_unknown"),
    ] {
        let header = ResponseHeader {
            status,
            kind: 0,
            truncated: false,
            document_start: false,
            stop_answered: false,
            count: 0,
            bytes: 0,
        };
        let result = header.value(b"synthetic private value", "1").unwrap();
        assert_eq!(result["text"], "synthetic private value");
        assert_eq!(result["code"], code);
        assert!(!result["details"].to_string().contains("private"));
        if status == 5 {
            assert_eq!(
                result["details"],
                json!({"phase":"command_exchange","cause":"timeout"})
            );
        }
    }
    let header = ResponseHeader {
        status: 0,
        kind: 0,
        truncated: false,
        document_start: false,
        stop_answered: false,
        count: 0,
        bytes: 0,
    };
    let result = header.value(b"success", "1").unwrap();
    assert!(result.get("code").is_none());
    assert!(result.get("details").is_none());
}

/// The browser and this backend must mean the same words, since they are what
/// tells a command that never began from one that was stopped.
#[test]
fn a_command_that_never_began_is_known_by_the_browsers_own_words() {
    let overlay = "browser/integration/brave/overlay/components/reverse_engineering_browser";
    let header = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(overlay)
        .join("common/native_console_protocol.h");
    let header = std::fs::read_to_string(header).unwrap();
    assert!(header.contains(&format!("kNativeConsoleNeverBegan[] = \"{NEVER_BEGAN}\";")));
    let answer = |status: u16, text: &str| {
        ResponseHeader {
            status,
            kind: 0,
            truncated: false,
            document_start: false,
            stop_answered: false,
            count: 0,
            bytes: text.len(),
        }
        .value(text.as_bytes(), "1")
        .unwrap()
    };
    let never = answer(7, NEVER_BEGAN);
    assert!(never_began(&never));
    assert_eq!(never["code"], "cancelled");
    assert!(!never_began(&answer(
        7,
        "Stopped; changes are not rolled back"
    )));
    // A page's own value may read like it.
    assert!(!never_began(&answer(0, NEVER_BEGAN)));
}

#[test]
fn runtime_failure_details_do_not_copy_runtime_content() {
    let header = ResponseHeader {
        status: 0,
        kind: 11,
        truncated: false,
        document_start: false,
        stop_answered: false,
        count: 0,
        bytes: 0,
    };
    let payload = br#"{"status":"exception","text":"synthetic private text","stack":[]}"#;
    let result = header.value(payload, "1").unwrap();
    assert_eq!(
        result["runtime"],
        serde_json::from_slice::<Value>(payload).unwrap()
    );
    assert_eq!(result["code"], "application_failed");
    assert_eq!(result["details"], json!({}));
}

#[test]
fn retired_session_does_not_claim_the_command_had_no_effect() {
    for (status, cause) in [(5u16, "timeout"), (6, "disconnected")] {
        let mut bytes = [0; 32];
        bytes[..4].copy_from_slice(&MAGIC.to_le_bytes());
        bytes[4..6].copy_from_slice(&VERSION.to_le_bytes());
        bytes[6..8].copy_from_slice(&status.to_le_bytes());
        bytes[8..16].copy_from_slice(&1u64.to_le_bytes());
        let error = ResponseHeader::parse(&bytes, 1, 2).err().unwrap();
        assert_eq!(error.status, 409);
        assert_eq!(error.reason.code, Code::CommandOutcomeUnknown);
        assert_eq!(
            serde_json::to_value(error).unwrap()["details"],
            json!({"phase":"command_exchange","cause":cause})
        );
        // With text it is one command's unknown outcome, and the
        // connection stays usable.
        bytes[24..28].copy_from_slice(&21u32.to_le_bytes());
        let parsed = ResponseHeader::parse(&bytes, 1, 2).unwrap();
        let result = parsed.value(b"Renderer disconnected", "1").unwrap();
        assert_eq!(result["code"], "command_outcome_unknown");
        assert_eq!(result["details"]["cause"], cause);
    }
}
