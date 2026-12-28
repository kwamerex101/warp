use super::*;

#[test]
fn accepts_http_urls_and_bare_hosts() {
    for (input, expected) in [
        ("https://example.com/a?b=1", "https://example.com/a?b=1"),
        ("HTTP://Example.com", "http://example.com/"),
        ("localhost:3000", "http://localhost:3000/"),
        ("  localhost  ", "http://localhost/"),
        ("127.0.0.1:8080/x", "http://127.0.0.1:8080/x"),
        ("[::1]:5173", "http://[::1]:5173/"),
        ("example.com:8443/path", "https://example.com:8443/path"),
        ("example.com/a:b", "https://example.com/a:b"),
    ] {
        assert_eq!(normalize_url(input).as_deref(), Ok(expected), "{input}");
    }
}

#[test]
fn rejects_empty_and_other_schemes() {
    for input in [
        "",
        "   ",
        "file:///etc/passwd",
        "FILE:/etc/passwd",
        "javascript:alert(1)",
        "javascript:1",
        "chrome://settings",
        "data:text/html,hi",
        "about:blank",
        "ftp://example.com",
        "mailto:someone@example.com",
        "user:secret@example.com",
        "http://",
    ] {
        assert!(normalize_url(input).is_err(), "{input}");
    }
}

#[test]
fn deep_link_round_trips_the_target_url() {
    let target = normalize_url("https://example.com/a b?x=1&y=%20+z#part two").unwrap();
    let link = deep_link("lazyterminal", &target).unwrap();
    assert_eq!(link.scheme(), "lazyterminal");
    assert_eq!(link.host_str(), Some("action"));
    assert_eq!(link.path(), "/open_browser_panel");
    assert_eq!(link.fragment(), None);
    let pairs: Vec<_> = link.query_pairs().collect();
    assert_eq!(pairs, [("url".into(), target.as_str().into())]);
    let query = link.query().unwrap();
    assert!(!query.contains(['&', '#', ' ', '?']), "{query}");
}

#[test]
fn settles_on_a_new_or_requested_url() {
    let requested = "http://localhost:3000/";
    let old = "https://old.example/";
    assert!(has_settled(Some(old), requested, requested));
    assert!(has_settled(
        Some(old),
        requested,
        "http://localhost:3000/login"
    ));
    assert!(has_settled(None, requested, requested));
    assert!(has_settled(
        Some("http://localhost:3000"),
        requested,
        "http://localhost:3000"
    ));
    assert!(!has_settled(Some(old), requested, old));
    assert!(!has_settled(Some(old), requested, "about:blank"));
    assert!(!has_settled(None, requested, "about:blank"));
}
