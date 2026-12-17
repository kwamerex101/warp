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
fn signing_executing_and_rejecting_are_irreversible() {
    for label in [
        "Sign",
        "Sign transaction",
        "Sign proposal",
        "Execute",
        "Reject",
    ] {
        assert!(is_irreversible(label), "{label}");
    }
}

#[test]
fn signing_in_and_up_are_not() {
    for label in [
        "Sign in",
        "Sign up",
        "Sign In with Apple",
        "SignIn",
        "signin",
        "signup",
        "sign-in",
        "Sign-Up",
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

#[test]
fn every_listed_word_and_pair_is_irreversible() {
    let words = [
        "send",
        "pay",
        "transfer",
        "confirm",
        "delete",
        "remove",
        "withdraw",
        "submit",
        "buy",
        "purchase",
        "withdrawal",
        "checkout",
        "approve",
        "authorize",
        "unlink",
        "donate",
    ];
    let pairs = [
        "sign out",
        "log out",
        "cash out",
        "log off",
        "place order",
        "top up",
    ];
    for label in words.iter().chain(pairs.iter()) {
        assert!(is_irreversible(label), "{label}");
    }
}

#[test]
fn compound_and_symbol_labels_are_irreversible() {
    for label in [
        "Send ₵50",
        "Confirm & Pay",
        "SendMoney",
        "ConfirmPayment",
        "Send50",
        "Withdrawal",
        "Cash Out",
        "CashOut",
    ] {
        assert!(is_irreversible(label), "{label}");
    }
}

#[test]
fn near_miss_words_stay_false() {
    for label in [
        "Signed out",
        "Sender name",
        "Payment history",
        "Confirmed",
        "Topic",
        "Cash",
    ] {
        assert!(!is_irreversible(label), "{label}");
    }
}

#[test]
fn failures_of_other_steps_do_not_reset_the_count() {
    let mut progress = Progress::new();
    assert_eq!(progress.step_failed(2), None);
    assert_eq!(progress.step_failed(3), None);
    assert_eq!(
        progress.step_failed(2),
        Some(StuckReason::SameStepFailedTwice)
    );
}

#[test]
fn slow_drift_does_not_extend_the_reference_point() {
    let mut progress = Progress::new();
    assert_eq!(progress.tapped(0.0, 0.0), None);
    assert_eq!(progress.tapped(8.0, 0.0), None);
    assert_eq!(progress.tapped(16.0, 0.0), None);
}
