use warp_features::FeatureFlag;
use warpui::App;

use super::HeaderToolbarItemKind;
use crate::test_util::settings::initialize_settings_for_tests;

#[test]
fn imirror_is_unsupported_without_local_only_flag() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(false);
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert!(!HeaderToolbarItemKind::IMirror.is_supported(ctx));
            assert!(!HeaderToolbarItemKind::IMirror.is_available(ctx));
        });
    });
    assert!(!HeaderToolbarItemKind::default_left().contains(&HeaderToolbarItemKind::IMirror));
    assert_eq!(
        HeaderToolbarItemKind::default_left(),
        vec![
            HeaderToolbarItemKind::TabsPanel,
            HeaderToolbarItemKind::ToolsPanel,
            HeaderToolbarItemKind::AgentManagement,
        ]
    );
}

#[test]
fn imirror_follows_local_only_flag_on_macos() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(true);
    let expected = cfg!(target_os = "macos");
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert_eq!(HeaderToolbarItemKind::IMirror.is_supported(ctx), expected);
            assert_eq!(HeaderToolbarItemKind::IMirror.is_available(ctx), expected);
        });
    });
    let left = HeaderToolbarItemKind::default_left();
    if expected {
        assert_eq!(
            left,
            vec![
                HeaderToolbarItemKind::TabsPanel,
                HeaderToolbarItemKind::ToolsPanel,
                HeaderToolbarItemKind::IMirror,
                HeaderToolbarItemKind::AiStats,
                HeaderToolbarItemKind::Linear,
                HeaderToolbarItemKind::Notes,
                HeaderToolbarItemKind::Browser,
                HeaderToolbarItemKind::AgentManagement,
            ]
        );
    } else {
        assert!(!left.contains(&HeaderToolbarItemKind::IMirror));
    }
}

#[test]
fn ai_stats_is_unsupported_without_local_only_flag() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(false);
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert!(!HeaderToolbarItemKind::AiStats.is_supported(ctx));
            assert!(!HeaderToolbarItemKind::AiStats.is_available(ctx));
        });
    });
    assert!(!HeaderToolbarItemKind::default_left().contains(&HeaderToolbarItemKind::AiStats));
}

#[test]
fn ai_stats_follows_local_only_flag_on_macos() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(true);
    let expected = cfg!(target_os = "macos");
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert_eq!(HeaderToolbarItemKind::AiStats.is_supported(ctx), expected);
            assert_eq!(HeaderToolbarItemKind::AiStats.is_available(ctx), expected);
        });
    });
    let left = HeaderToolbarItemKind::default_left();
    let position = |item| left.iter().position(|kind| *kind == item);
    if expected {
        assert_eq!(
            position(HeaderToolbarItemKind::AiStats),
            position(HeaderToolbarItemKind::IMirror).map(|index| index + 1),
            "AI stats sits right after iMirror"
        );
    } else {
        assert_eq!(position(HeaderToolbarItemKind::AiStats), None);
    }
    assert!(HeaderToolbarItemKind::all_items().contains(&HeaderToolbarItemKind::AiStats));
}

#[test]
fn saved_configs_without_imirror_still_deserialize() {
    let kinds: Vec<HeaderToolbarItemKind> =
        serde_json::from_str(r#"["TabsPanel","ToolsPanel","CodeReview"]"#).unwrap();
    assert_eq!(kinds.len(), 3);
    let imirror: HeaderToolbarItemKind = serde_json::from_str(r#""IMirror""#).unwrap();
    assert_eq!(imirror, HeaderToolbarItemKind::IMirror);
    let ai_stats: HeaderToolbarItemKind = serde_json::from_str(r#""AiStats""#).unwrap();
    assert_eq!(ai_stats, HeaderToolbarItemKind::AiStats);
    let linear: HeaderToolbarItemKind = serde_json::from_str(r#""Linear""#).unwrap();
    assert_eq!(linear, HeaderToolbarItemKind::Linear);
}

#[test]
fn saved_configs_from_before_linear_still_deserialize() {
    let kinds: Vec<HeaderToolbarItemKind> =
        serde_json::from_str(r#"["TabsPanel","ToolsPanel","IMirror","AiStats","AgentManagement"]"#)
            .unwrap();
    assert_eq!(kinds.len(), 5);
    assert!(!kinds.contains(&HeaderToolbarItemKind::Linear));
}

#[test]
fn linear_is_unsupported_without_local_only_flag() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(false);
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert!(!HeaderToolbarItemKind::Linear.is_supported(ctx));
            assert!(!HeaderToolbarItemKind::Linear.is_available(ctx));
        });
    });
    assert!(!HeaderToolbarItemKind::default_left().contains(&HeaderToolbarItemKind::Linear));
}

#[test]
fn linear_follows_local_only_flag_on_macos() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(true);
    let expected = cfg!(target_os = "macos");
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert_eq!(HeaderToolbarItemKind::Linear.is_supported(ctx), expected);
            assert_eq!(HeaderToolbarItemKind::Linear.is_available(ctx), expected);
        });
    });
    let left = HeaderToolbarItemKind::default_left();
    let position = |item| left.iter().position(|kind| *kind == item);
    if expected {
        assert_eq!(
            position(HeaderToolbarItemKind::Linear),
            position(HeaderToolbarItemKind::AiStats).map(|index| index + 1),
            "Linear sits right after AI stats"
        );
    } else {
        assert_eq!(position(HeaderToolbarItemKind::Linear), None);
    }
    assert!(HeaderToolbarItemKind::all_items().contains(&HeaderToolbarItemKind::Linear));
}

#[test]
fn browser_follows_local_only_flag_on_macos() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(true);
    let expected = cfg!(target_os = "macos");
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert_eq!(HeaderToolbarItemKind::Browser.is_supported(ctx), expected);
            assert_eq!(HeaderToolbarItemKind::Browser.is_available(ctx), expected);
        });
    });
    let left = HeaderToolbarItemKind::default_left();
    let position = |item| left.iter().position(|kind| *kind == item);
    if expected {
        assert_eq!(
            position(HeaderToolbarItemKind::Browser),
            position(HeaderToolbarItemKind::Notes).map(|index| index + 1),
            "Browser sits right after Notes"
        );
    } else {
        assert_eq!(position(HeaderToolbarItemKind::Browser), None);
    }
    assert!(HeaderToolbarItemKind::all_items().contains(&HeaderToolbarItemKind::Browser));
}

#[test]
fn saved_configs_without_browser_still_deserialize() {
    let kinds: Vec<HeaderToolbarItemKind> =
        serde_json::from_str(r#"["TabsPanel","ToolsPanel","IMirror","AiStats","Linear"]"#).unwrap();
    assert_eq!(kinds.len(), 5);
    assert!(!kinds.contains(&HeaderToolbarItemKind::Browser));
    let browser: HeaderToolbarItemKind = serde_json::from_str(r#""Browser""#).unwrap();
    assert_eq!(browser, HeaderToolbarItemKind::Browser);
}

#[test]
fn browser_is_unsupported_without_local_only_flag() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(false);
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert!(!HeaderToolbarItemKind::Browser.is_supported(ctx));
            assert!(!HeaderToolbarItemKind::Browser.is_available(ctx));
        });
    });
    assert!(!HeaderToolbarItemKind::default_left().contains(&HeaderToolbarItemKind::Browser));
}

#[test]
fn session_history_follows_local_only_flag_on_macos() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(true);
    let expected = cfg!(target_os = "macos");
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            let item = HeaderToolbarItemKind::SessionHistory;
            assert_eq!(item.is_supported(ctx), expected);
            assert_eq!(item.is_available(ctx), expected);
        });
    });
    let right = HeaderToolbarItemKind::default_right();
    let position = |item| right.iter().position(|kind| *kind == item);
    if expected {
        assert_eq!(
            position(HeaderToolbarItemKind::SessionHistory),
            position(HeaderToolbarItemKind::NotificationsMailbox).map(|index| index - 1),
            "session history sits right before notifications"
        );
    } else {
        assert_eq!(position(HeaderToolbarItemKind::SessionHistory), None);
    }
    assert!(HeaderToolbarItemKind::all_items().contains(&HeaderToolbarItemKind::SessionHistory));
}

#[test]
fn session_history_is_unsupported_without_local_only_flag() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(false);
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert!(!HeaderToolbarItemKind::SessionHistory.is_supported(ctx));
            assert!(!HeaderToolbarItemKind::SessionHistory.is_available(ctx));
        });
    });
    assert!(
        !HeaderToolbarItemKind::default_right().contains(&HeaderToolbarItemKind::SessionHistory)
    );
}

#[test]
fn saved_configs_without_session_history_still_deserialize() {
    let kinds: Vec<HeaderToolbarItemKind> =
        serde_json::from_str(r#"["CodeReview","NotificationsMailbox"]"#).unwrap();
    assert!(!kinds.contains(&HeaderToolbarItemKind::SessionHistory));
    let item: HeaderToolbarItemKind = serde_json::from_str(r#""SessionHistory""#).unwrap();
    assert_eq!(item, HeaderToolbarItemKind::SessionHistory);
}

#[test]
fn notes_is_unsupported_without_local_only_flag() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(false);
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert!(!HeaderToolbarItemKind::Notes.is_supported(ctx));
            assert!(!HeaderToolbarItemKind::Notes.is_available(ctx));
        });
    });
    assert!(!HeaderToolbarItemKind::default_left().contains(&HeaderToolbarItemKind::Notes));
}

#[test]
fn notes_follows_local_only_flag_on_macos() {
    let _flag = FeatureFlag::LocalOnlyNoAccount.override_enabled(true);
    let expected = cfg!(target_os = "macos");
    App::test((), |mut app| async move {
        initialize_settings_for_tests(&mut app);
        app.read(|ctx| {
            assert_eq!(HeaderToolbarItemKind::Notes.is_supported(ctx), expected);
            assert_eq!(HeaderToolbarItemKind::Notes.is_available(ctx), expected);
        });
    });
    let left = HeaderToolbarItemKind::default_left();
    let position = |item| left.iter().position(|kind| *kind == item);
    if expected {
        assert_eq!(
            position(HeaderToolbarItemKind::Notes),
            position(HeaderToolbarItemKind::Linear).map(|index| index + 1),
            "Notes sits right after Linear"
        );
    } else {
        assert_eq!(position(HeaderToolbarItemKind::Notes), None);
    }
    assert!(HeaderToolbarItemKind::all_items().contains(&HeaderToolbarItemKind::Notes));
}

#[test]
fn saved_configs_without_notes_still_deserialize() {
    let kinds: Vec<HeaderToolbarItemKind> =
        serde_json::from_str(r#"["TabsPanel","ToolsPanel","IMirror","AiStats","Linear"]"#).unwrap();
    assert!(!kinds.contains(&HeaderToolbarItemKind::Notes));
    let notes: HeaderToolbarItemKind = serde_json::from_str(r#""Notes""#).unwrap();
    assert_eq!(notes, HeaderToolbarItemKind::Notes);
}
