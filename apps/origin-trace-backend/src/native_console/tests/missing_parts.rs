//! A disposable Console session that lacks its helper or its browser: the
//! state and the refusal name the missing part and the release that has it.
use super::*;
use crate::native_console::refusals::{BROWSER_LOST, BROWSER_MISSING, HELPER_MISSING};

async fn state_and_refusal(console: &NativeConsole) -> (String, String) {
    let state = console.state().await;
    assert_eq!(state["available"], false);
    let error = console
        .action(&json!({"action":"start","url":"https://research.test/"}))
        .await
        .unwrap_err();
    assert_eq!(error.status, 503);
    (state["message"].as_str().unwrap().to_owned(), error.message)
}

#[cfg(unix)]
#[tokio::test]
async fn a_console_that_cannot_start_names_the_missing_part_and_its_release() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let helper = directory.path().join("OriginTraceNativeConsole");
    let mut options = Options::try_parse_from(["origin-trace-backend"]).unwrap();
    options.native_console = Some(helper.clone());
    options.brave_binary = None;
    let expected = (HELPER_MISSING.to_owned(), HELPER_MISSING.to_owned());
    assert_eq!(
        state_and_refusal(&NativeConsole::new(&options)).await,
        expected
    );
    std::fs::write(&helper, "").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let expected = (BROWSER_MISSING.to_owned(), BROWSER_MISSING.to_owned());
    assert_eq!(
        state_and_refusal(&NativeConsole::new(&options)).await,
        expected
    );
    options.brave_binary = Some(helper);
    assert_eq!(
        NativeConsole::new(&options).state().await["available"],
        true
    );
}

// People install a release; only a developer can rebuild the browser.
#[test]
fn a_missing_console_never_asks_for_a_rebuilt_browser() {
    for text in [
        HELPER_MISSING,
        BROWSER_MISSING,
        BROWSER_LOST,
        crate::native_console::live::LIVE_UNAVAILABLE,
        crate::native_console::document_start::DOCUMENT_START_BROWSER_UNSUPPORTED,
    ] {
        assert!(!text.to_lowercase().contains("rebuil"), "{text}");
        assert!(text.contains("v0."), "{text}");
    }
}
