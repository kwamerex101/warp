use super::*;

fn prompt(text: &str, project: Option<&str>, timestamp_ms: i64) -> PastPrompt {
    PastPrompt {
        text: text.to_owned(),
        project: project.map(str::to_owned),
        timestamp_ms,
    }
}

#[test]
fn parses_claude_history_lines() {
    let line = r#"{"display":"fix the flaky test","pastedContents":{},"timestamp":1796975580683,"project":"/repo","sessionId":"d0ec4b82"}"#;
    assert_eq!(
        parse_claude_history_line(line),
        Some(prompt("fix the flaky test", Some("/repo"), 1796975580683))
    );
    let no_project = r#"{"display":"hi there","timestamp":5,"project":""}"#;
    assert_eq!(
        parse_claude_history_line(no_project),
        Some(prompt("hi there", None, 5))
    );
    assert_eq!(parse_claude_history_line("not json"), None);
    assert_eq!(parse_claude_history_line(r#"{"timestamp":5}"#), None);
}

#[test]
fn reads_only_the_most_recent_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");
    let lines: String = (0..MAX_CLAUDE_HISTORY_ENTRIES + 3)
        .map(|index| format!("{{\"display\":\"prompt {index}\",\"timestamp\":{index}}}\nbroken\n"))
        .collect();
    std::fs::write(&path, lines).unwrap();
    let prompts = read_claude_history(&path).unwrap();
    assert_eq!(prompts.len(), MAX_CLAUDE_HISTORY_ENTRIES);
    assert_eq!(prompts[0].text, "prompt 3");
    assert_eq!(
        prompts.last().unwrap().text,
        format!("prompt {}", MAX_CLAUDE_HISTORY_ENTRIES + 2)
    );
}

#[test]
fn completion_ignores_case_and_keeps_the_first_line() {
    assert_eq!(
        completion_after("Refactor the parser\nand more", "refac"),
        Some("tor the parser")
    );
    assert_eq!(completion_after("Refactor", "refacto"), None);
    assert_eq!(completion_after("Refactor", "rename"), None);
    assert_eq!(completion_after("ß is sharp", "SS"), None);
}

#[test]
fn needs_three_typed_characters() {
    let prompts = [prompt("explain this error", None, 1)];
    assert_eq!(best_completion("ex", None, &prompts), None);
    assert_eq!(
        best_completion("exp", None, &prompts).as_deref(),
        Some("lain this error")
    );
}

#[test]
fn prefers_the_project_then_the_most_recent() {
    let prompts = [
        prompt("run the tests again", Some("/other"), 30),
        prompt("run the linter", Some("/repo"), 10),
        prompt("run the build", Some("/repo"), 20),
    ];
    assert_eq!(
        best_completion("run the", Some("/repo/app"), &prompts).as_deref(),
        Some(" build")
    );
    assert_eq!(
        best_completion("run the", Some("/elsewhere"), &prompts).as_deref(),
        Some(" tests again")
    );
}

#[test]
fn skips_slash_commands_and_paste_placeholders_unless_typing_a_slash() {
    let prompts = [
        prompt("/compact the conversation", None, 3),
        prompt("summarize [Pasted text #1 +20 lines]", None, 2),
        prompt("summarize [Image #1]", None, 4),
    ];
    assert_eq!(best_completion("sum", None, &prompts), None);
    assert_eq!(
        best_completion("/co", None, &prompts).as_deref(),
        Some("mpact the conversation")
    );
}
