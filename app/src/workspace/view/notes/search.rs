//! Case-insensitive search through the note text.

use std::ops::Range;

/// One lowercased character of the haystack, with the source character it came from.
struct Folded {
    ch: char,
    /// Byte range of the source character in the haystack.
    source: Range<usize>,
    is_first_of_source: bool,
    is_last_of_source: bool,
}

fn fold_haystack(haystack: &str) -> Vec<Folded> {
    let mut folded = Vec::with_capacity(haystack.len());
    for (start, source_char) in haystack.char_indices() {
        let source = start..start + source_char.len_utf8();
        let lowered: Vec<char> = source_char.to_lowercase().collect();
        let last = lowered.len().saturating_sub(1);
        for (index, ch) in lowered.into_iter().enumerate() {
            folded.push(Folded {
                ch,
                source: source.clone(),
                is_first_of_source: index == 0,
                is_last_of_source: index == last,
            });
        }
    }
    folded
}

/// Byte ranges of every non-overlapping, case-insensitive occurrence of `query` in `haystack`.
///
/// Ranges always start and end on character boundaries of `haystack`, even where lowercasing
/// changes a character's length. A match that would begin or end inside one character's
/// lowercase expansion is skipped. A blank query matches nothing.
pub fn find_matches(haystack: &str, query: &str) -> Vec<Range<usize>> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let folded = fold_haystack(haystack);
    let mut matches = Vec::new();
    let mut index = 0;
    while index + needle.len() <= folded.len() {
        let window = &folded[index..index + needle.len()];
        let is_match = window
            .iter()
            .map(|entry| entry.ch)
            .eq(needle.iter().copied())
            && window[0].is_first_of_source
            && window[window.len() - 1].is_last_of_source;
        if is_match {
            matches.push(window[0].source.start..window[window.len() - 1].source.end);
            index += needle.len();
        } else {
            index += 1;
        }
    }
    matches
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
