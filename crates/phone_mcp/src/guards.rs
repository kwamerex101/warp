use std::collections::HashMap;
use std::fmt;

const IRREVERSIBLE_WORDS: [&str; 12] = [
    "send", "pay", "transfer", "confirm", "delete", "remove", "withdraw", "submit", "buy",
    "purchase", "signout", "logout",
];
const IRREVERSIBLE_PHRASES: [[&str; 2]; 2] = [["sign", "out"], ["log", "out"]];

/// Taps within this distance (in points) of the first tap of a run count as the same place.
const SAME_PLACE_RADIUS: f64 = 10.0;
const TAPS_BEFORE_STUCK: u32 = 3;

/// Whether tapping an element with this label may move money, destroy data or end a session.
pub(crate) fn is_irreversible(label: &str) -> bool {
    let words: Vec<String> = label
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    words
        .iter()
        .any(|word| IRREVERSIBLE_WORDS.contains(&word.as_str()))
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
        (*count >= 2).then_some(StuckReason::SameStepFailedTwice)
    }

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
