use super::*;

#[test]
fn reads_cached_claude_utilization_and_ignores_other_keys() {
    let json = br#"{
        "numStartups": 3,
        "oauthAccount": {"emailAddress": "someone@example.invalid"},
        "cachedUsageUtilization": {
            "fetchedAtMs": 1796977503490,
            "utilization": {
                "five_hour": {"utilization": 12, "utilization_precise": 11.3, "resets_at": "2026-12-11T12:40:00.403291+00:00"},
                "seven_day": {"utilization": 23, "resets_at": "2026-12-11T21:00:00+00:00"},
                "seven_day_opus": null
            }
        }
    }"#;
    let limits = parse_claude_limits(json).unwrap();
    assert_eq!(limits.fetched_at, 1_796_977_503);
    let session = limits.session.unwrap();
    assert_eq!(session.used_percent, 11.3);
    assert_eq!(session.resets_at, Some(1_796_992_800));
    let weekly = limits.weekly.unwrap();
    assert_eq!(weekly.used_percent, 23.);
    assert_eq!(weekly.resets_at, Some(1_797_022_800));
}

#[test]
fn missing_or_empty_caches_report_no_limits() {
    assert_eq!(parse_claude_limits(br#"{"numStartups": 3}"#), None);
    assert_eq!(
        parse_claude_limits(
            br#"{"cachedUsageUtilization": {"fetchedAtMs": 1, "utilization": {"five_hour": null}}}"#
        ),
        None
    );
    assert_eq!(parse_claude_limits(b"not json"), None);
    assert_eq!(
        read_claude_limits(Path::new("/nonexistent/.claude.json")),
        None
    );
}
