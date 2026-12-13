use super::*;

#[test]
fn localhost_with_port_and_path_gets_http() {
    assert_eq!(
        normalize_address("localhost:5173/path?x=1").as_deref(),
        Some("http://localhost:5173/path?x=1")
    );
    assert_eq!(
        normalize_address("localhost").as_deref(),
        Some("http://localhost")
    );
}

#[test]
fn loopback_ip_gets_http() {
    assert_eq!(
        normalize_address("127.0.0.1:8000").as_deref(),
        Some("http://127.0.0.1:8000")
    );
    assert_eq!(
        normalize_address("[::1]:3000/x").as_deref(),
        Some("http://[::1]:3000/x")
    );
    assert_eq!(
        normalize_address("0.0.0.0:80").as_deref(),
        Some("http://0.0.0.0:80")
    );
}

#[test]
fn bare_domain_gets_https() {
    assert_eq!(
        normalize_address("  example.com/docs ").as_deref(),
        Some("https://example.com/docs")
    );
    assert_eq!(
        normalize_address("localhost.evil.com").as_deref(),
        Some("https://localhost.evil.com")
    );
}

#[test]
fn scheme_is_kept() {
    assert_eq!(
        normalize_address("http://example.com").as_deref(),
        Some("http://example.com")
    );
    assert_eq!(
        normalize_address("about:blank").as_deref(),
        Some("about:blank")
    );
    assert_eq!(
        normalize_address("file:///tmp/a.html").as_deref(),
        Some("file:///tmp/a.html")
    );
}

#[test]
fn empty_is_none() {
    assert_eq!(normalize_address(""), None);
    assert_eq!(normalize_address("   "), None);
}

#[test]
fn spaced_text_without_dot_is_none() {
    assert_eq!(normalize_address("how do i center a div"), None);
}
