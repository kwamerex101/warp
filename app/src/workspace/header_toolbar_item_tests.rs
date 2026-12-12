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
