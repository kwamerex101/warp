use super::*;

#[test]
fn money_is_rounded_and_grouped() {
    assert_eq!(money(58.274), "$58.27");
    assert_eq!(money(0.), "$0.00");
    assert_eq!(money(0.004), "<$0.01");
    assert_eq!(money(12_345.6), "$12,346");
    assert_eq!(optional_money(None), "—");
}

#[test]
fn token_counts_use_short_units() {
    assert_eq!(tokens(999), "999");
    assert_eq!(tokens(12_300), "12.3K");
    assert_eq!(tokens(104_000_000), "104M");
    assert_eq!(tokens(2_500_000_000), "2.5B");
}

#[test]
fn durations_show_two_units() {
    assert_eq!(duration(45), "45s");
    assert_eq!(duration(12 * 60 + 5), "12m");
    assert_eq!(duration(4 * 3600 + 14 * 60), "4h 14m");
    assert_eq!(duration(3 * 86_400 + 23 * 3600 + 59 * 60), "3d 23h");
    assert_eq!(duration(-5), "0s");
    assert_eq!(ago(12), "12 s ago");
    assert_eq!(ago(3 * 60), "3m ago");
}

#[test]
fn hours_use_twelve_hour_labels() {
    assert_eq!(hour_label(0), "12 AM");
    assert_eq!(hour_label(6), "6 AM");
    assert_eq!(hour_label(12), "12 PM");
    assert_eq!(hour_label(23), "11 PM");
    assert_eq!(thousands(2140), "2,140");
    assert_eq!(percent(0.954), "95%");
}
