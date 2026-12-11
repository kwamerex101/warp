use super::*;

const VORSSAINT_PRICES: &str = include_str!("testdata/vorssaint_prices.json");

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "expected {expected}, got {actual}"
    );
}

fn table_with(user: PriceList) -> PriceTable {
    PriceTable::new(Some(user), None)
}

#[test]
fn cache_writes_are_priced_by_ttl() {
    let table = table_with(PriceList::defaults());
    let price = table.lookup(Agent::Claude, "claude-opus-5-5").unwrap();
    let tokens = TokenCounts {
        input: 1_000_000,
        cache_write_5m: 1_000_000,
        cache_write_1h: 1_000_000,
        cache_read: 1_000_000,
        output: 1_000_000,
        reasoning: 500_000,
        web_searches: 2,
    };
    // 4 input + 5 (5m write) + 8 (1h write) + 0.2 read + 20 output, plus two searches.
    assert_close(price.cost(&tokens, 0, 0.01), 37.2 + 0.02);
}

#[test]
fn missing_cache_rates_fall_back_to_input_multiples() {
    let price = ModelPrice {
        id: "model".to_string(),
        input: 10.,
        output: 0.,
        cache_read: None,
        cache_write: None,
        cache_write_long: None,
        long_context: None,
    };
    let tokens = TokenCounts {
        cache_write_5m: 1_000_000,
        cache_write_1h: 1_000_000,
        cache_read: 1_000_000,
        ..Default::default()
    };
    assert_close(price.cost(&tokens, 0, 0.), 12.5 + 20. + 1.);
}

#[test]
fn codex_cached_input_is_priced_at_the_cache_read_rate() {
    let table = table_with(PriceList::defaults());
    let price = table.lookup(Agent::Codex, "gpt-6.2-sol").unwrap();
    // Parsed from input_tokens 1,000,000 with 400,000 cached.
    let tokens = TokenCounts {
        input: 600_000,
        cache_read: 400_000,
        output: 100_000,
        reasoning: 30_000,
        ..Default::default()
    };
    assert_close(price.cost(&tokens, 0, 0.), 1.2 + 0.04 + 1.0);
    assert_close(price.cache_savings(&tokens, 0), 0.4 * (2. - 0.1));
}

#[test]
fn unknown_models_have_no_price() {
    let table = table_with(PriceList::defaults());
    assert!(table.lookup(Agent::Claude, "claude-unreleased-9").is_none());
    assert!(
        table.lookup(Agent::Codex, "claude-opus-5-5").is_none(),
        "prices are per agent"
    );
    assert!(
        PriceTable::default()
            .lookup(Agent::Claude, "claude-opus-5-5")
            .is_none()
    );
}

#[test]
fn lookup_strips_dates_and_matches_variant_prefixes() {
    let table = table_with(PriceList::defaults());
    assert_eq!(
        table
            .lookup(Agent::Claude, "claude-opus-5-5-20261101")
            .map(|price| price.id.as_str()),
        Some("claude-opus-5-5")
    );
    assert_eq!(
        table
            .lookup(Agent::Claude, "claude-opus-5-5-fast")
            .map(|price| price.id.as_str()),
        Some("claude-opus-5-5")
    );
    assert!(
        table.lookup(Agent::Claude, "claude-sonnet-5-55").is_none(),
        "a prefix only matches at a dash boundary"
    );
}

#[test]
fn vorssaint_format_parses_models_and_tiered_models() {
    let list = PriceList::parse(VORSSAINT_PRICES).unwrap();
    let claude: Vec<&str> = list.claude.iter().map(|price| price.id.as_str()).collect();
    assert_eq!(
        claude,
        ["claude-opus-5-5", "claude-haiku-4-5"],
        "bad rows are skipped"
    );
    let codex: Vec<&str> = list.codex.iter().map(|price| price.id.as_str()).collect();
    assert_eq!(codex, ["gpt-6.1-sol", "gpt-6.2-sol"]);
    assert_eq!(list.web_search_usd, Some(0.02));
    let opus = &list.claude[0];
    assert_eq!(opus.cache_write_long, Some(8.));
    assert_eq!(list.claude[1].cache_read, None);
}

#[test]
fn user_prices_win_over_the_fallback() {
    let mut user = PriceList::default();
    user.claude.push(ModelPrice {
        id: "claude-opus-5-5".to_string(),
        input: 1.,
        output: 1.,
        cache_read: None,
        cache_write: None,
        cache_write_long: None,
        long_context: None,
    });
    let fallback = PriceList::parse(VORSSAINT_PRICES).unwrap();
    let table = PriceTable::new(Some(user), Some(fallback));
    assert_eq!(
        table
            .lookup(Agent::Claude, "claude-opus-5-5")
            .unwrap()
            .input,
        1.
    );
    assert_eq!(
        table
            .lookup(Agent::Claude, "claude-haiku-4-5")
            .unwrap()
            .input,
        1.
    );
    assert_eq!(
        table.lookup(Agent::Codex, "gpt-6.2-sol").unwrap().output,
        10.
    );
    assert_eq!(table.web_search_usd(), 0.02);
}

#[test]
fn default_price_file_round_trips() {
    let defaults = PriceList::defaults();
    let json = defaults.to_file_json("2026-12-11");
    let parsed = PriceList::parse(&json).unwrap();
    assert_eq!(parsed, defaults);
    let root: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(root["schema"], 1);
    assert_eq!(root["updated"], "2026-12-11");
}

#[test]
fn malformed_price_files_are_rejected() {
    assert!(PriceList::parse("{ not json").is_err());
    assert_eq!(PriceList::parse("{}").unwrap(), PriceList::default());
}

#[test]
fn long_context_rates_apply_from_the_threshold_tier() {
    let table = table_with(PriceList::defaults());
    let price = table.lookup(Agent::Codex, "gpt-6.2-sol").unwrap();
    let tokens = TokenCounts {
        input: 1_000_000,
        cache_read: 1_000_000,
        output: 1_000_000,
        ..Default::default()
    };
    let short = 2. + 0.1 + 10.;
    assert_close(price.cost(&tokens, 0, 0.), short);
    assert_close(price.cost(&tokens, 2, 0.), short);
    assert_close(price.cost(&tokens, 3, 0.), (2. + 0.1) * 2. + 10. * 1.5);
    assert_close(price.cache_savings(&tokens, 3), 1.9 * 2.);
    assert_eq!(super::super::parse::context_tier(272_000), 2);
    assert_eq!(super::super::parse::context_tier(272_001), 3);
}

#[test]
fn vorssaint_long_context_rules_parse() {
    let list = PriceList::parse(VORSSAINT_PRICES).unwrap();
    let long = list.codex[0].long_context.unwrap();
    assert_eq!(long.above, 272_000);
    assert_eq!(long.input_multiplier, 2.);
    assert_eq!(long.output_multiplier, 1., "a missing multiplier is 1");
}
