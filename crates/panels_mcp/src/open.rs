//! Turning a requested URL into a deep link, and telling when the panel has loaded it.

use url::Url;

const REJECTED_SCHEMES: [&str; 5] = ["about", "chrome", "data", "file", "javascript"];

/// Accepts an http(s) URL or a bare host such as `localhost:3000`, and returns the full URL.
pub(crate) fn normalize_url(input: &str) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err(
            "The URL is empty. Pass an http(s) URL or a host such as localhost:3000.".into(),
        );
    }
    let full = match explicit_scheme(input) {
        Some(scheme) if is_http(scheme) => input.to_owned(),
        Some(scheme) => {
            return Err(format!(
                "The {scheme}: scheme is not allowed. Pass an http(s) URL or a host such as \
                 localhost:3000."
            ));
        }
        None => format!("{}://{input}", default_scheme(input)),
    };
    let url = Url::parse(&full).map_err(|error| {
        format!("\"{input}\" is not a valid URL ({error}). Check it and retry.")
    })?;
    if !is_http(url.scheme()) || url.host_str().is_none_or(str::is_empty) {
        return Err(format!("\"{input}\" has no host. Pass an http(s) URL."));
    }
    Ok(url.into())
}

fn is_http(scheme: &str) -> bool {
    scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
}

/// The scheme written in `input`, telling `javascript:alert(1)` apart from `localhost:3000`.
fn explicit_scheme(input: &str) -> Option<&str> {
    let (scheme, rest) = input.split_once(':')?;
    let well_formed = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !well_formed {
        return None;
    }
    let rejected = REJECTED_SCHEMES
        .iter()
        .any(|rejected| scheme.eq_ignore_ascii_case(rejected));
    let port = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let is_port = !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit());
    (rejected || !is_port).then_some(scheme)
}

/// Local servers rarely have certificates, so bare local hosts get plain http.
fn default_scheme(input: &str) -> &'static str {
    let authority = input.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => host,
        Some(_) | None => authority,
    };
    let local = host.starts_with('[')
        || !host.contains('.')
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.parse::<std::net::Ipv4Addr>().is_ok();
    if local { "http" } else { "https" }
}

/// The deep link that shows the Browser panel and loads `url`.
pub(crate) fn deep_link(url_scheme: &str, url: &str) -> Result<Url, url::ParseError> {
    let mut link = Url::parse(&format!("{url_scheme}://action/open_browser_panel"))?;
    link.query_pairs_mut().append_pair("url", url);
    Ok(link)
}

/// Whether the panel showing `current` means the request for `requested` took effect, given that it
/// showed `before` when the request was made.
pub(crate) fn has_settled(before: Option<&str>, requested: &str, current: &str) -> bool {
    current != "about:blank"
        && (before != Some(current)
            || current.trim_end_matches('/') == requested.trim_end_matches('/'))
}

#[cfg(test)]
#[path = "open_tests.rs"]
mod tests;
