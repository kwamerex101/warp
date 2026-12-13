use super::*;

fn info(id: &str, kind: &str, attached: bool) -> TargetInfo {
    TargetInfo {
        target_id: id.to_owned(),
        kind: kind.to_owned(),
        url: "about:blank".to_owned(),
        attached,
        opener_id: None,
    }
}

#[test]
fn follows_new_page() {
    let mut follower = TargetFollower::new();
    assert_eq!(
        follower.on_created(&info("A", "page", false)),
        Some("A".to_owned())
    );
    assert_eq!(
        follower.on_created(&info("B", "page", false)),
        Some("B".to_owned())
    );
    assert_eq!(follower.current(), Some("B"));
}

#[test]
fn ignores_non_page_targets() {
    let mut follower = TargetFollower::new();
    assert_eq!(
        follower.on_created(&info("W", "service_worker", false)),
        None
    );
    assert_eq!(follower.on_changed(&info("W", "iframe", true)), None);
    assert_eq!(follower.current(), None);
}

#[test]
fn attach_by_another_client_does_not_switch() {
    let mut follower = TargetFollower::new();
    follower.on_created(&info("A", "page", false));
    follower.on_created(&info("B", "page", false));
    assert_eq!(follower.on_changed(&info("A", "page", true)), None);
    assert_eq!(follower.on_changed(&info("B", "page", true)), None);
    assert_eq!(follower.current(), Some("B"));
}

#[test]
fn first_page_seen_by_info_change_is_followed() {
    let mut follower = TargetFollower::new();
    assert_eq!(
        follower.on_changed(&info("A", "page", true)),
        Some("A".to_owned())
    );
}

#[test]
fn falls_back_after_current_closes() {
    let mut follower = TargetFollower::new();
    follower.on_created(&info("A", "page", false));
    follower.on_created(&info("B", "page", false));
    assert_eq!(
        follower.on_destroyed("B"),
        FollowChange::Switch("A".to_owned())
    );
    assert_eq!(follower.current(), Some("A"));
}

#[test]
fn closing_a_background_page_keeps_current() {
    let mut follower = TargetFollower::new();
    follower.on_created(&info("A", "page", false));
    follower.on_created(&info("B", "page", false));
    assert_eq!(follower.on_destroyed("A"), FollowChange::Unchanged);
    assert_eq!(follower.current(), Some("B"));
}

#[test]
fn fallback_is_most_recently_seen_remaining_page() {
    let mut follower = TargetFollower::new();
    follower.on_created(&info("A", "page", false));
    follower.on_created(&info("B", "page", false));
    follower.on_created(&info("C", "page", false));
    assert_eq!(
        follower.on_destroyed("C"),
        FollowChange::Switch("B".to_owned())
    );
}

#[test]
fn needs_blank_when_last_page_closes() {
    let mut follower = TargetFollower::new();
    follower.on_created(&info("A", "page", false));
    assert_eq!(follower.on_destroyed("A"), FollowChange::NeedBlank);
    assert_eq!(follower.current(), None);
}
