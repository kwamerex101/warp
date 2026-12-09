use pathfinder_color::ColorU;

use super::*;

#[test]
fn selected_index_finds_option() {
    assert_eq!(
        selected_index(&INPUT_MODE_OPTIONS, &InputMode::PinnedToBottom),
        Some(0)
    );
    assert_eq!(
        selected_index(&INPUT_MODE_OPTIONS, &InputMode::Waterfall),
        Some(1)
    );
    assert_eq!(
        selected_index(&INPUT_MODE_OPTIONS, &InputMode::PinnedToTop),
        Some(2)
    );
}

#[test]
fn selected_index_is_none_for_missing_option() {
    let options = session_mode_card_options(false, false);
    assert_eq!(
        selected_index(&options, &DefaultSessionMode::DockerSandbox),
        None
    );
    assert_eq!(
        selected_index(&options, &DefaultSessionMode::TabConfig),
        None
    );
    assert_eq!(
        selected_index::<DefaultSessionMode>(&[], &DefaultSessionMode::Terminal),
        None
    );
}

#[test]
fn clicking_selected_card_does_not_change_selection() {
    assert!(!click_changes_selection(Some(1), 1));
    assert!(click_changes_selection(Some(1), 0));
    assert!(click_changes_selection(None, 0));
}

#[test]
fn mix_interpolates_and_clamps() {
    let black = ColorU::new(0, 0, 0, 255);
    let white = ColorU::new(255, 255, 255, 255);
    assert_eq!(mix(black, white, 0.), black);
    assert_eq!(mix(black, white, 1.), white);
    assert_eq!(mix(black, white, 0.5), ColorU::new(128, 128, 128, 255));
    assert_eq!(mix(black, white, -1.), black);
    assert_eq!(mix(black, white, 2.), white);
}

#[test]
fn opacity_to_alpha_maps_percentages() {
    assert_eq!(opacity_to_alpha(0), 0);
    assert_eq!(opacity_to_alpha(50), 128);
    assert_eq!(opacity_to_alpha(100), 255);
    assert_eq!(opacity_to_alpha(200), 255);
}

#[test]
fn blur_softening_scales_with_radius() {
    assert_eq!(blur_softening(0, 64), 0.);
    assert_eq!(blur_softening(64, 64), MAX_BLUR_SOFTENING);
    assert_eq!(blur_softening(200, 64), MAX_BLUR_SOFTENING);
    assert!((blur_softening(32, 64) - MAX_BLUR_SOFTENING / 2.).abs() < f32::EPSILON);
    assert_eq!(blur_softening(10, 0), 0.);
}

#[test]
fn sample_font_size_is_clamped() {
    assert_eq!(sample_font_size(13.), 13.);
    assert_eq!(sample_font_size(1.), SAMPLE_MIN_FONT_SIZE);
    assert_eq!(sample_font_size(120.), SAMPLE_MAX_FONT_SIZE);
}

#[test]
fn absolute_gutter_numbers_count_up() {
    assert_eq!(gutter_numbers(false, 3, 5), vec![1, 2, 3, 4, 5]);
}

#[test]
fn relative_gutter_numbers_measure_distance_to_cursor() {
    assert_eq!(gutter_numbers(true, 3, 5), vec![2, 1, 3, 1, 2]);
    assert_eq!(gutter_numbers(true, 1, 3), vec![1, 1, 2]);
    assert!(gutter_numbers(true, 1, 0).is_empty());
}

#[test]
fn redacted_secret_matches_display_mode() {
    assert_eq!(
        redacted_secret(SecretDisplayMode::Asterisks, "sk-123"),
        "******"
    );
    assert_eq!(
        redacted_secret(SecretDisplayMode::Strikethrough, "sk-123"),
        "sk-123"
    );
    assert_eq!(
        redacted_secret(SecretDisplayMode::AlwaysShow, "sk-123"),
        "sk-123"
    );
    assert_eq!(redacted_secret(SecretDisplayMode::Asterisks, ""), "");
}

#[test]
fn session_mode_cards_follow_availability() {
    assert_eq!(
        session_mode_card_options(false, false),
        vec![DefaultSessionMode::Terminal, DefaultSessionMode::Agent]
    );
    assert_eq!(
        session_mode_card_options(false, true),
        vec![
            DefaultSessionMode::Terminal,
            DefaultSessionMode::Agent,
            DefaultSessionMode::DockerSandbox,
        ]
    );
    let all = session_mode_card_options(true, true);
    assert_eq!(all.len(), MAX_SESSION_MODE_CARDS);
    assert!(!all.contains(&DefaultSessionMode::TabConfig));
}

#[test]
fn card_options_cover_every_setting_value() {
    assert!(
        enum_iterator::all::<CursorDisplayType>()
            .all(|cursor| CURSOR_TYPE_OPTIONS.contains(&cursor))
    );
    for mode in INPUT_MODE_OPTIONS {
        assert!(!input_mode_card_label(mode).is_empty());
    }
    assert_eq!(
        TAB_BAR_VISIBILITY_OPTIONS.map(tab_bar_visibility_card_label),
        ["Always", "When windowed", "Only on hover"]
    );
    assert_eq!(
        TAB_CLOSE_BUTTON_OPTIONS.map(tab_close_button_card_label),
        ["Right", "Left"]
    );
    assert_eq!(
        INPUT_TYPE_OPTIONS.map(input_type_card_label),
        ["Warp", "Shell (PS1)"]
    );
}

#[test]
fn backend_maps_to_matching_cli_agent() {
    assert_eq!(
        backend_cli_agent(LocalAgentBackend::Claude),
        CLIAgent::Claude
    );
    assert_eq!(backend_cli_agent(LocalAgentBackend::Codex), CLIAgent::Codex);
    for backend in LocalAgentBackend::ALL {
        let agent = backend_cli_agent(backend);
        assert!(agent.icon().is_some());
        assert!(agent.brand_color().is_some());
    }
}
