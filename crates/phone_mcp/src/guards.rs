use std::collections::HashMap;
use std::fmt;

const IRREVERSIBLE_WORDS: [&str; 21] = [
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
    "signout",
    "logout",
    "sign",
    "execute",
    "reject",
];
/// Pairs whose first word is irreversible on its own but which only start a session.
const EXEMPT_PHRASES: [[&str; 2]; 2] = [["sign", "in"], ["sign", "up"]];
const IRREVERSIBLE_PHRASES: [[&str; 2]; 6] = [
    ["sign", "out"],
    ["log", "out"],
    ["cash", "out"],
    ["log", "off"],
    ["place", "order"],
    ["top", "up"],
];

/// Taps within this distance (in points) of the first tap of a run count as the same place.
const SAME_PLACE_RADIUS: f64 = 10.0;
const TAPS_BEFORE_STUCK: u32 = 3;
const FAILURES_BEFORE_STUCK: u32 = 2;

/// Splits a label into lowercase words at non-alphanumerics, camelCase and letter/digit boundaries.
fn split_words(label: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut previous: Option<char> = None;
    for c in label.chars() {
        if !c.is_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            previous = None;
            continue;
        }
        let boundary = previous.is_some_and(|p| {
            (p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() != c.is_alphabetic())
        });
        if boundary && !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
        current.extend(c.to_lowercase());
        previous = Some(c);
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Whether tapping an element with this label may move money, destroy data or end a session.
pub(crate) fn is_irreversible(label: &str) -> bool {
    let words = split_words(label);
    let exempt = |index: usize| {
        words.get(index + 1).is_some_and(|next| {
            EXEMPT_PHRASES
                .iter()
                .any(|phrase| words[index] == phrase[0] && *next == phrase[1])
        })
    };
    words
        .iter()
        .enumerate()
        .any(|(index, word)| IRREVERSIBLE_WORDS.contains(&word.as_str()) && !exempt(index))
        || words.windows(2).any(|pair| {
            IRREVERSIBLE_PHRASES
                .iter()
                .any(|phrase| pair[0] == phrase[0] && pair[1] == phrase[1])
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StuckReason {
    SameStepFailedTwice,
    SamePlaceTappedThrice,
}

impl fmt::Display for StuckReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StuckReason::SameStepFailedTwice => f.write_str("the same step failed twice"),
            StuckReason::SamePlaceTappedThrice => f.write_str("tapped the same place three times"),
        }
    }
}

/// Tracks a run's failures and taps to detect it going in circles.
#[derive(Debug, Default)]
pub(crate) struct Progress {
    failures: HashMap<usize, u32>,
    tap_origin: Option<(f64, f64)>,
    taps_at_origin: u32,
}

impl Progress {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn step_failed(&mut self, index: usize) -> Option<StuckReason> {
        let count = self.failures.entry(index).or_insert(0);
        *count += 1;
        (*count >= FAILURES_BEFORE_STUCK).then_some(StuckReason::SameStepFailedTwice)
    }

    #[allow(
        dead_code,
        reason = "taps click elements by id, so no coordinates reach the run loop yet"
    )]
    pub(crate) fn tapped(&mut self, x: f64, y: f64) -> Option<StuckReason> {
        match self.tap_origin {
            Some((ox, oy)) if (x - ox).hypot(y - oy) <= SAME_PLACE_RADIUS => {
                self.taps_at_origin += 1;
            }
            _ => {
                self.tap_origin = Some((x, y));
                self.taps_at_origin = 1;
            }
        }
        (self.taps_at_origin >= TAPS_BEFORE_STUCK).then_some(StuckReason::SamePlaceTappedThrice)
    }
}

#[cfg(test)]
#[path = "guards_tests.rs"]
mod tests;
