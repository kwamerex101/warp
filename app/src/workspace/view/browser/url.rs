//! Address-bar input normalization.

const LOOPBACK_HOSTS: [&str; 4] = ["localhost", "127.0.0.1", "[::1]", "0.0.0.0"];
const SCHEMELESS_PREFIXES: [&str; 5] = ["about:", "data:", "file:", "view-source:", "chrome:"];

/// Turns what the user typed into a navigable URL, or `None` when it looks like a search phrase
/// or is empty. Loopback hosts get `http://`, everything else without a scheme gets `https://`.
pub fn normalize_address(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if has_scheme(input) {
        return Some(input.to_owned());
    }
    if input.contains(' ') && !input.contains('.') {
        return None;
    }
    if is_loopback(input) {
        Some(format!("http://{input}"))
    } else {
        Some(format!("https://{input}"))
    }
}

/// `localhost:3000` parses as a scheme in the URI grammar, so only `://` and a few well-known
/// opaque schemes count here.
fn has_scheme(input: &str) -> bool {
    if let Some((scheme, _)) = input.split_once("://") {
        return !scheme.is_empty()
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    }
    let lower = input.to_ascii_lowercase();
    SCHEMELESS_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn is_loopback(input: &str) -> bool {
    let authority = input.split(['/', '?', '#']).next().unwrap_or_default();
    let host = if authority.starts_with('[') {
        authority
            .find(']')
            .map_or(authority, |end| &authority[..=end])
    } else {
        authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host)
    };
    LOOPBACK_HOSTS
        .iter()
        .any(|loopback| host.eq_ignore_ascii_case(loopback))
}

#[cfg(test)]
#[path = "url_tests.rs"]
mod tests;
