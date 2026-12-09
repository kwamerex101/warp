use super::*;

fn status(connected: bool, control_ready: bool) -> Status {
    Status {
        connected,
        control_ready,
        ..Default::default()
    }
}

#[test]
fn panel_status_follows_phase_and_status() {
    assert_eq!(
        panel_status(Phase::NotInstalled, None),
        PanelStatus::NotInstalled
    );
    assert_eq!(panel_status(Phase::Idle, None), PanelStatus::Starting);
    assert_eq!(
        panel_status(Phase::Connecting, Some(&status(true, true))),
        PanelStatus::Starting
    );
    assert_eq!(panel_status(Phase::Connected, None), PanelStatus::Starting);
    assert_eq!(
        panel_status(Phase::Connected, Some(&status(false, true))),
        PanelStatus::NoPhone
    );
    assert_eq!(
        panel_status(Phase::Connected, Some(&status(true, false))),
        PanelStatus::ViewOnly
    );
    assert_eq!(
        panel_status(Phase::Connected, Some(&status(true, true))),
        PanelStatus::Live
    );
}

#[test]
fn max_width_is_quantized_and_clamped() {
    assert_eq!(quantize_max_width(None), DEFAULT_MAX_WIDTH);
    assert_eq!(quantize_max_width(Some(f32::NAN)), DEFAULT_MAX_WIDTH);
    assert_eq!(quantize_max_width(Some(0.)), DEFAULT_MAX_WIDTH);
    assert_eq!(quantize_max_width(Some(1.)), MIN_MAX_WIDTH);
    assert_eq!(quantize_max_width(Some(640.)), 640);
    assert_eq!(quantize_max_width(Some(640.5)), 672);
    assert_eq!(quantize_max_width(Some(100_000.)), MAX_MAX_WIDTH);
}

#[test]
fn backoff_grows_and_caps() {
    assert_eq!(backoff(1), Duration::from_millis(250));
    assert_eq!(backoff(2), Duration::from_millis(500));
    assert_eq!(backoff(4), Duration::from_secs(2));
    assert_eq!(backoff(100), MAX_BACKOFF);
}
