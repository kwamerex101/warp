use super::*;

#[test]
fn only_local_websocket_addresses_are_accepted() {
    assert!(check_local("ws://127.0.0.1:9339/devtools/page/1").is_ok());
    assert!(check_local("ws://localhost:9339/devtools/page/1").is_ok());
    for address in [
        "ws://example.com/devtools/page/1",
        "ws://127.0.0.1.example.com/x",
        "ws://127.0.0.1@example.com/x",
        "http://127.0.0.1:9339/x",
        "nonsense",
    ] {
        assert!(
            matches!(check_local(address), Err(CdpError::NotLocal(_))),
            "{address}"
        );
    }
}
