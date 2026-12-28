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

fn search(query: &str) -> Option<String> {
    Some(format!("https://duckduckgo.com/?q={query}"))
}

#[test]
fn words_and_phrases_are_searched() {
    for (input, query) in [
        ("google", "google"),
        ("how do i center a div", "how+do+i+center+a+div"),
        ("what is node.js", "what+is+node.js"),
        ("c++ & rust?", "c%2B%2B+%26+rust%3F"),
        ("user@example.com", "user%40example.com"),
        (".hidden", ".hidden"),
        ("define:word", "define%3Aword"),
    ] {
        assert_eq!(normalize_address(input), search(query), "{input}");
    }
}

#[test]
fn hosts_are_addresses() {
    for input in [
        "myserver:8080",
        "intranet/",
        "[2001:db8::1]",
        "[2001:db8::1]:8080/x",
        "example.com?q=1",
        "3.14",
    ] {
        assert_eq!(
            normalize_address(input),
            Some(format!("https://{input}")),
            "{input}"
        );
    }
}
