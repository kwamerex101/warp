use super::{Progress, StuckReason, is_irreversible};

#[test]
fn send_and_delete_are_irreversible() {
    for label in [
        "Send",
        "Delete account",
        "Sign out",
        "Pay now",
        "SEND MONEY",
    ] {
        assert!(is_irreversible(label), "{label}");
    }
}

#[test]
fn log_out_variants_are_irreversible() {
    for label in [
        "Log Out", "log out", "Logout", "log-out", "Sign-out", "signout",
    ] {
        assert!(is_irreversible(label), "{label}");
    }
}

#[test]
fn words_inside_other_words_are_not() {
    for label in [
        "Sender name",
        "Payment history",
        "Confirmed",
        "Sign in",
        "Log",
        "Out",
        "",
    ] {
        assert!(!is_irreversible(label), "{label}");
    }
}

#[test]
fn punctuation_splits_words() {
    assert!(is_irreversible("Confirm!"));
    assert!(is_irreversible("(Submit)"));
}

#[test]
fn unicode_label_does_not_panic() {
    assert!(!is_irreversible("İstanbul ✓ 送る"));
    assert!(is_irreversible("Ünïcode, Send"));
}

#[test]
fn second_failure_of_same_step_is_stuck() {
    let mut progress = Progress::new();
    assert_eq!(progress.step_failed(2), None);
    assert_eq!(
        progress.step_failed(2),
        Some(StuckReason::SameStepFailedTwice)
    );
}

#[test]
fn failures_of_different_steps_are_not() {
    let mut progress = Progress::new();
    assert_eq!(progress.step_failed(0), None);
    assert_eq!(progress.step_failed(1), None);
    assert_eq!(progress.step_failed(2), None);
}

#[test]
fn third_tap_near_same_place_is_stuck() {
    let mut progress = Progress::new();
    assert_eq!(progress.tapped(100.0, 200.0), None);
    assert_eq!(progress.tapped(104.0, 203.0), None);
    assert_eq!(
        progress.tapped(100.0, 208.0),
        Some(StuckReason::SamePlaceTappedThrice)
    );
}

#[test]
fn taps_far_apart_reset_the_count() {
    let mut progress = Progress::new();
    assert_eq!(progress.tapped(100.0, 200.0), None);
    assert_eq!(progress.tapped(100.0, 200.0), None);
    assert_eq!(progress.tapped(300.0, 400.0), None);
    assert_eq!(progress.tapped(300.0, 400.0), None);
    assert_eq!(
        progress.tapped(300.0, 400.0),
        Some(StuckReason::SamePlaceTappedThrice)
    );
}

#[test]
fn tap_exactly_ten_points_away_counts_as_near() {
    let mut progress = Progress::new();
    assert_eq!(progress.tapped(0.0, 0.0), None);
    assert_eq!(progress.tapped(6.0, 8.0), None);
    assert_eq!(
        progress.tapped(0.0, 10.0),
        Some(StuckReason::SamePlaceTappedThrice)
    );
}

#[test]
fn tap_just_over_ten_points_away_resets() {
    let mut progress = Progress::new();
    assert_eq!(progress.tapped(0.0, 0.0), None);
    assert_eq!(progress.tapped(0.0, 0.0), None);
    assert_eq!(progress.tapped(0.0, 10.5), None);
}

#[test]
fn stuck_reasons_display() {
    assert_eq!(
        StuckReason::SameStepFailedTwice.to_string(),
        "the same step failed twice"
    );
    assert_eq!(
        StuckReason::SamePlaceTappedThrice.to_string(),
        "tapped the same place three times"
    );
}
