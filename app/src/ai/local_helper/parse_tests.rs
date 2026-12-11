use super::*;

#[test]
fn single_command_line_accepts_a_bare_command() {
    assert_eq!(
        single_command_line("git push origin main\n").as_deref(),
        Some("git push origin main")
    );
}

#[test]
fn single_command_line_strips_fences_quotes_and_prompt_marker() {
    assert_eq!(
        single_command_line("```bash\ngit status\n```").as_deref(),
        Some("git status")
    );
    assert_eq!(
        single_command_line("`cargo test`").as_deref(),
        Some("cargo test")
    );
    assert_eq!(single_command_line("\"ls -la\"").as_deref(), Some("ls -la"));
    assert_eq!(
        single_command_line("$ make build").as_deref(),
        Some("make build")
    );
}

#[test]
fn single_command_line_keeps_inner_quotes() {
    assert_eq!(
        single_command_line(r#"git commit -m "fix: typo""#).as_deref(),
        Some(r#"git commit -m "fix: typo""#)
    );
    assert_eq!(
        single_command_line(r#""a b" "c d""#).as_deref(),
        Some(r#""a b" "c d""#)
    );
    assert_eq!(
        single_command_line("[ -f Cargo.toml ] && cargo build").as_deref(),
        Some("[ -f Cargo.toml ] && cargo build")
    );
}

#[test]
fn single_command_line_rejects_anything_but_one_command() {
    assert_eq!(single_command_line(""), None);
    assert_eq!(single_command_line("```\n```"), None);
    assert_eq!(single_command_line("git add -A\ngit commit"), None);
    assert_eq!(single_command_line(r#"{"command": "ls"}"#), None);
    assert_eq!(single_command_line(&"x".repeat(MAX_COMMAND_LEN + 1)), None);
}

#[test]
fn parse_command_suggestions_reads_a_json_array() {
    let output = r#"[
        {"command": "find . -name '*.rs'", "description": "Find Rust files"},
        {"command": "fd -e rs", "description": "Find Rust files with fd\nsecond line"}
    ]"#;
    assert_eq!(
        parse_command_suggestions(output).unwrap(),
        vec![
            CommandSuggestion {
                command: "find . -name '*.rs'".to_owned(),
                description: "Find Rust files".to_owned(),
            },
            CommandSuggestion {
                command: "fd -e rs".to_owned(),
                description: "Find Rust files with fd".to_owned(),
            },
        ]
    );
}

#[test]
fn parse_command_suggestions_strips_a_fence_and_keeps_three() {
    let output = "```json\n[\
        {\"command\": \"a\", \"description\": \"1\"},\
        {\"command\": \"b\", \"description\": \"2\"},\
        {\"command\": \"c\", \"description\": \"3\"},\
        {\"command\": \"d\", \"description\": \"4\"}\
    ]\n```";
    let commands: Vec<String> = parse_command_suggestions(output)
        .unwrap()
        .into_iter()
        .map(|suggestion| suggestion.command)
        .collect();
    assert_eq!(commands, ["a", "b", "c"]);
}

#[test]
fn parse_command_suggestions_rejects_other_shapes() {
    assert!(parse_command_suggestions("ls -la").is_err());
    assert!(parse_command_suggestions(r#"{"command": "ls", "description": "x"}"#).is_err());
    assert!(parse_command_suggestions("[]").is_err());
    assert!(
        parse_command_suggestions(r#"[{"command": "ls", "description": "x", "extra": 1}]"#)
            .is_err()
    );
    assert!(parse_command_suggestions(r#"[{"command": "", "description": "x"}]"#).is_err());
    assert!(parse_command_suggestions(r#"[{"command": "a\nb", "description": "x"}]"#).is_err());
}

#[test]
fn text_answer_strips_a_fence() {
    assert_eq!(
        text_answer("```\nFix crash on empty input\n\nGuard the parser.\n```").as_deref(),
        Some("Fix crash on empty input\n\nGuard the parser.")
    );
    assert_eq!(text_answer("  \n"), None);
}

#[test]
fn pr_title_takes_the_first_line_without_heading_or_quotes() {
    assert_eq!(
        pr_title("# \"Add local AI helper\"\n\nmore").as_deref(),
        Some("Add local AI helper")
    );
    assert_eq!(pr_title(&"t".repeat(MAX_TITLE_LEN + 1)), None);
    assert_eq!(pr_title(""), None);
}

#[test]
fn prompt_completion_accepts_an_answer_that_continues_the_typed_text() {
    assert_eq!(
        prompt_completion("Add a test for the parser edge cases", "add a test for").as_deref(),
        Some(" the parser edge cases")
    );
    assert_eq!(
        prompt_completion("\"add a test for empty input\"", "add a test for").as_deref(),
        Some(" empty input")
    );
}

#[test]
fn prompt_completion_rejects_unusable_answers() {
    assert_eq!(
        prompt_completion("Write a test for it", "add a test for"),
        None
    );
    assert_eq!(
        prompt_completion("add a test for x\nmore", "add a test for"),
        None
    );
    assert_eq!(prompt_completion("add a test for", "add a test for"), None);
    let long = format!("add a test for{}", " word".repeat(MAX_COMPLETION_WORDS + 1));
    assert_eq!(prompt_completion(&long, "add a test for"), None);
}
