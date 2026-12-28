//! Address-bar input normalization.

const LOOPBACK_HOSTS: [&str; 4] = ["localhost", "127.0.0.1", "[::1]", "0.0.0.0"];
const SCHEMELESS_PREFIXES: [&str; 5] = ["about:", "data:", "file:", "view-source:", "chrome:"];
/// Search engines treat headless Chrome as a bot. This one asks the user to solve a puzzle, where
/// Bing silently serves junk results and Google, Brave and Ecosia block the page.
const SEARCH_URL: &str = "https://duckduckgo.com/";

/// Turns what the user typed into a navigable URL, or `None` when it is empty. Without a scheme,
/// loopback hosts get `http://`, other addresses get `https://` and anything else is a web search.
pub fn normalize_address(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if has_scheme(input) {
        return Some(input.to_owned());
    }
    if is_loopback(input) {
        Some(format!("http://{input}"))
    } else if is_address(input) {
        Some(format!("https://{input}"))
    } else {
        search_url(input)
    }
}

fn search_url(query: &str) -> Option<String> {
    ::url::Url::parse_with_params(SEARCH_URL, [("q", query)])
        .ok()
        .map(String::from)
}

fn authority(input: &str) -> &str {
    input.split(['/', '?', '#']).next().unwrap_or_default()
}

fn is_port(port: &str) -> bool {
    port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok()
}

/// Whether schemeless input names a host rather than being words to search for.
fn is_address(input: &str) -> bool {
    let authority = authority(input);
    if input.contains(char::is_whitespace) || authority.contains('@') {
        return false;
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        return bracketed.split_once(']').is_some_and(|(host, rest)| {
            host.contains(':') && (rest.is_empty() || rest.strip_prefix(':').is_some_and(is_port))
        });
    }
    let (host, has_port) = match authority.rsplit_once(':') {
        Some((host, port)) if is_port(port) => (host, true),
        Some(_) | None => (authority, false),
    };
    let mut inner = host.chars();
    inner.next();
    inner.next_back();
    !host.is_empty()
        && (has_port || inner.as_str().contains('.') || input[authority.len()..].starts_with('/'))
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
    let authority = authority(input);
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
