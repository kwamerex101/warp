use super::*;

#[test]
fn error_text_becomes_a_sentence() {
    assert_eq!(sentence("sign-in timed out"), "Sign-in timed out.");
    assert_eq!(sentence("Already done."), "Already done.");
    assert_eq!(sentence(""), "");
}
