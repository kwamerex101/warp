//! Keeps text appended to the file elsewhere while the panel has unsaved edits.

/// `ours`, followed by whatever `theirs` added to the end of `base`. Any other difference between
/// `base` and `theirs` is dropped in favor of `ours`.
pub fn merge_external_append(base: &str, ours: &str, theirs: &str) -> String {
    let Some(appended) = theirs.strip_prefix(base).filter(|added| !added.is_empty()) else {
        return ours.to_owned();
    };
    let needs_newline = !ours.is_empty() && !ours.ends_with('\n') && !appended.starts_with('\n');
    let separator = if needs_newline { "\n" } else { "" };
    format!("{ours}{separator}{appended}")
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
