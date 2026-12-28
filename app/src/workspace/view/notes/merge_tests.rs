use super::*;

#[test]
fn keeps_ours_when_the_file_is_unchanged() {
    assert_eq!(merge_external_append("a\n", "a\nmine", "a\n"), "a\nmine");
}

#[test]
fn adds_what_was_appended_elsewhere() {
    assert_eq!(
        merge_external_append("a\n", "a\nmine\n", "a\nagent\n"),
        "a\nmine\nagent\n"
    );
}

#[test]
fn puts_the_appended_text_on_its_own_line() {
    assert_eq!(
        merge_external_append("a\n", "a\nmine", "a\nagent\n"),
        "a\nmine\nagent\n"
    );
    assert_eq!(
        merge_external_append("a", "a mine", "a\nagent"),
        "a mine\nagent"
    );
}

#[test]
fn appends_to_an_emptied_note_without_a_leading_newline() {
    assert_eq!(
        merge_external_append("old\n", "", "old\nagent\n"),
        "agent\n"
    );
}

#[test]
fn appends_to_a_file_that_did_not_exist() {
    assert_eq!(merge_external_append("", "mine", "agent"), "mine\nagent");
}

#[test]
fn keeps_ours_when_the_file_was_rewritten() {
    assert_eq!(merge_external_append("abc", "mine", "xyz"), "mine");
    assert_eq!(merge_external_append("abc", "mine", "ab"), "mine");
}

#[test]
fn handles_multibyte_text() {
    assert_eq!(
        merge_external_append(
            "caf\u{e9}\n",
            "caf\u{e9} \u{1f980}\n",
            "caf\u{e9}\n\u{65e5}\n"
        ),
        "caf\u{e9} \u{1f980}\n\u{65e5}\n"
    );
}
