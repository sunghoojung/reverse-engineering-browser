//! Endpoint selection from a session directory or an endpoint file.
use super::*;

#[test]
fn session_dir_reads_only_its_own_endpoint_file() {
    let root = tempfile::tempdir().unwrap();
    let selected = root.path().join("7");
    let newer = root.path().join("8");
    std::fs::create_dir(&selected).unwrap();
    std::fs::create_dir(&newer).unwrap();
    let _selected = origin_trace_backend::PublishedEndpoint::new(
        Some(&selected.join("research-ui.endpoint")),
        "127.0.0.1:9".parse().unwrap(),
    )
    .unwrap();
    let _newer = origin_trace_backend::PublishedEndpoint::new(
        Some(&newer.join("research-ui.endpoint")),
        "127.0.0.1:10".parse().unwrap(),
    )
    .unwrap();
    assert_eq!(
        read_session_endpoint(&selected).unwrap(),
        "http://127.0.0.1:9"
    );
    // The same bytes with no running publisher, as a killed backend leaves them.
    let killed = root.path().join("killed");
    std::fs::create_dir(&killed).unwrap();
    std::fs::write(killed.join("research-ui.endpoint"), "http://127.0.0.1:9\n").unwrap();
    let error = read_session_endpoint(&killed).unwrap_err().to_string();
    assert!(error.contains("is stale"), "{error}");
    let missing = root.path().join("9");
    std::fs::create_dir(&missing).unwrap();
    let error = read_session_endpoint(&missing).unwrap_err().to_string();
    assert!(error.contains("research-ui.endpoint"), "{error}");
    assert!(error.contains("no newer session"), "{error}");
    let link = root.path().join("linked");
    std::os::unix::fs::symlink(&newer, &link).unwrap();
    let error = read_session_endpoint(&link).unwrap_err().to_string();
    assert!(error.contains("symlink"), "{error}");
    let handshake = root.path().join("handshake");
    std::fs::write(&handshake, "http://127.0.0.1:9/?native=1\n").unwrap();
    let error = read_endpoint_file(&handshake).unwrap_err().to_string();
    assert!(error.contains("loopback"), "{error}");
    assert!(!error.contains("native=1"), "{error}");
    let absent = root.path().join("missing-endpoint");
    let error = read_endpoint_file(&absent).unwrap_err().to_string();
    assert!(error.contains("does not exist"), "{error}");
    assert!(validated_loopback_root("https://example.test:443").is_err());
}
