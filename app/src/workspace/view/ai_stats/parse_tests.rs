use super::*;

const CLAUDE_SESSION: &str = include_str!("testdata/claude_session.jsonl");
const CODEX_SESSION: &str = include_str!("testdata/codex_session.jsonl");

fn parse_all(agent: Agent, text: &str) -> (LineParser, Vec<ParsedLine>) {
    let mut parser = LineParser::new(agent, &ResumeState::default());
    let parsed = text
        .lines()
        .filter_map(|line| parser.parse_line(line.as_bytes()))
        .collect();
    (parser, parsed)
}

fn usages(parsed: &[ParsedLine]) -> Vec<UsageEvent> {
    parsed
        .iter()
        .filter_map(|line| line.usage.clone())
        .collect()
}

#[test]
fn claude_usage_is_extracted_and_deduplicated() {
    let (parser, parsed) = parse_all(Agent::Claude, CLAUDE_SESSION);
    let usages = usages(&parsed);
    assert_eq!(
        usages.len(),
        3,
        "duplicate, synthetic and broken lines are dropped"
    );

    let first = &usages[0];
    assert_eq!(first.model, "claude-opus-5-5");
    assert_eq!(first.project, "/work/app");
    assert_eq!(first.timestamp, 1_796_896_805);
    assert_eq!(
        first.tokens,
        TokenCounts {
            input: 10,
            cache_write_5m: 100,
            cache_write_1h: 200,
            cache_read: 1000,
            output: 50,
            reasoning: 5,
            web_searches: 1,
        }
    );
    assert_eq!(parser.session(), Some("s-claude"));
}

#[test]
fn claude_aliases_map_to_current_models() {
    let (_, parsed) = parse_all(Agent::Claude, CLAUDE_SESSION);
    let usages = usages(&parsed);
    assert_eq!(usages[1].model, "claude-opus-5-5");
    assert_eq!(canonical_claude_model("sonnet"), "claude-sonnet-5-5");
    assert_eq!(canonical_claude_model("fable"), "claude-fable-5-2");
    assert_eq!(canonical_claude_model("claude-opus-4-8"), "claude-opus-4-8");
}

#[test]
fn claude_cache_writes_without_a_split_count_as_five_minute_writes() {
    let (_, parsed) = parse_all(Agent::Claude, CLAUDE_SESSION);
    let last = usages(&parsed).pop().unwrap();
    assert_eq!(last.project, "/work/lib");
    assert_eq!(last.tokens.cache_write_5m, 300);
    assert_eq!(last.tokens.cache_write_1h, 0);
}

#[test]
fn claude_dedupe_survives_a_resume() {
    let lines: Vec<&str> = CLAUDE_SESSION.lines().collect();
    let mut first = LineParser::new(Agent::Claude, &ResumeState::default());
    assert!(first.parse_line(lines[1].as_bytes()).is_some());

    let mut resumed = LineParser::new(Agent::Claude, &first.resume_state());
    assert!(
        resumed.parse_line(lines[2].as_bytes()).is_none(),
        "the repeated response after the resume point is a duplicate"
    );
    assert!(resumed.parse_line(lines[3].as_bytes()).is_some());
}

#[test]
fn codex_uses_last_usage_and_turn_model() {
    let (parser, parsed) = parse_all(Agent::Codex, CODEX_SESSION);
    let usages = usages(&parsed);
    assert_eq!(usages.len(), 2, "the repeated token count is skipped");

    assert_eq!(usages[0].model, "gpt-6.2-sol");
    assert_eq!(usages[0].project, "/work/app");
    assert_eq!(
        usages[0].tokens,
        TokenCounts {
            input: 600,
            cache_read: 400,
            output: 100,
            reasoning: 30,
            ..Default::default()
        }
    );
    assert_eq!(usages[1].model, "gpt-6.1-sol");
    assert_eq!(usages[1].tokens.input, 500);
    assert_eq!(usages[1].tokens.output, 50);
    assert_eq!(parser.session(), Some("s-codex"));
}

#[test]
fn codex_rate_limits_are_reported_with_and_without_usage() {
    let (_, parsed) = parse_all(Agent::Codex, CODEX_SESSION);
    let limits: Vec<&CodexLimits> = parsed
        .iter()
        .filter_map(|line| line.limits.as_ref())
        .collect();
    assert_eq!(limits.len(), 3);

    let latest = limits.last().unwrap();
    assert_eq!(latest.plan_type.as_deref(), Some("prolite"));
    assert_eq!(latest.observed_at, 1_796_893_207);
    let primary = latest.primary.unwrap();
    assert_eq!(primary.used_percent, 17.0);
    assert_eq!(primary.window_minutes, Some(300));
    let secondary = latest.secondary.unwrap();
    assert_eq!(secondary.window_minutes, Some(10_080));
    assert_eq!(secondary.resets_at, Some(1_797_319_732));

    let credits = limits[0].credits.as_ref().unwrap();
    assert!(!credits.has_credits);
}

#[test]
fn codex_model_and_cwd_carry_across_a_resume() {
    let lines: Vec<&str> = CODEX_SESSION.lines().collect();
    let mut first = LineParser::new(Agent::Codex, &ResumeState::default());
    for line in &lines[..3] {
        first.parse_line(line.as_bytes());
    }
    let mut resumed = LineParser::new(Agent::Codex, &first.resume_state());
    let repeated = resumed.parse_line(lines[3].as_bytes()).unwrap();
    assert!(
        repeated.usage.is_none(),
        "the running total was carried over"
    );
    assert_eq!(resumed.session(), Some("s-codex"));
}

#[test]
fn lines_without_markers_are_not_parsed() {
    let mut claude = LineParser::new(Agent::Claude, &ResumeState::default());
    assert!(claude.parse_line(b"not json at all").is_none());
    let mut codex = LineParser::new(Agent::Codex, &ResumeState::default());
    assert!(
        codex
            .parse_line(b"{\"type\":\"token_count\" broken")
            .is_none()
    );
}
