use super::*;

fn assert_on_boundaries(haystack: &str, matches: &[Range<usize>]) {
    for range in matches {
        assert!(
            haystack.is_char_boundary(range.start) && haystack.is_char_boundary(range.end),
            "{range:?} is not on char boundaries of {haystack:?}"
        );
        assert!(range.start < range.end);
    }
}

#[test]
fn finds_a_case_insensitive_match() {
    assert_eq!(find_matches("Hello World", "world"), vec![6..11]);
    assert_eq!(find_matches("Hello World", "HELLO"), vec![0..5]);
}

#[test]
fn finds_every_occurrence() {
    assert_eq!(find_matches("a-b-A-B", "a"), vec![0..1, 4..5]);
    assert_eq!(find_matches("foo bar foo", "foo"), vec![0..3, 8..11]);
}

#[test]
fn matches_do_not_overlap() {
    assert_eq!(find_matches("aaa", "aa"), vec![0..2]);
    assert_eq!(find_matches("aaaa", "aa"), vec![0..2, 2..4]);
}

#[test]
fn blank_queries_match_nothing() {
    assert!(find_matches("some text", "").is_empty());
    assert!(find_matches("some text", "   ").is_empty());
    assert!(find_matches("some\ttext", "\t\n").is_empty());
}

#[test]
fn no_match_returns_nothing() {
    assert!(find_matches("some text", "xyz").is_empty());
    assert!(find_matches("", "a").is_empty());
    assert!(find_matches("ab", "abc").is_empty());
}

#[test]
fn a_query_with_inner_spaces_matches() {
    assert_eq!(find_matches("one two three", "e t"), vec![2..5]);
}

#[test]
fn unicode_offsets_land_on_char_boundaries() {
    let haystack = "\u{dc}n\u{ef}code \u{fc}n\u{ef}";
    let matches = find_matches(haystack, "\u{dc}N\u{cf}");
    assert_eq!(matches.len(), 2);
    assert_on_boundaries(haystack, &matches);
    assert_eq!(&haystack[matches[0].clone()], "\u{dc}n\u{ef}");
    assert_eq!(&haystack[matches[1].clone()], "\u{fc}n\u{ef}");
}

#[test]
fn offsets_after_multibyte_text_are_byte_offsets() {
    let haystack = "\u{1f980} crab";
    assert_eq!(find_matches(haystack, "crab"), vec![5..9]);
}

#[test]
fn lowercasing_that_changes_length_does_not_panic() {
    // U+0130 lowercases to "i" followed by U+0307, two chars.
    let haystack = "x\u{130}y \u{130}";
    for query in [
        "i",
        "i\u{307}",
        "\u{130}",
        "x\u{130}",
        "\u{307}",
        "i\u{307}y",
    ] {
        let matches = find_matches(haystack, query);
        assert_on_boundaries(haystack, &matches);
    }
    assert_eq!(find_matches(haystack, "\u{130}"), vec![1..3, 5..7]);
    assert_eq!(find_matches(haystack, "x\u{130}y"), vec![0..4]);
}

#[test]
fn a_match_cannot_split_an_expanded_character() {
    // "i" alone would end in the middle of U+0130's lowercase form.
    assert!(find_matches("\u{130}", "i").is_empty());
    assert!(find_matches("\u{130}", "\u{307}").is_empty());
}
