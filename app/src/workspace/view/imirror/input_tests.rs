use std::time::Duration;

use instant::Instant;

use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::vec2f;
use warpui::keymap::Keystroke;

use super::*;

fn rect(x: f32, y: f32, width: f32, height: f32) -> RectF {
    RectF::new(vec2f(x, y), vec2f(width, height))
}

fn assert_rect_eq(actual: RectF, expected: RectF) {
    let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
    assert!(
        close(actual.origin_x(), expected.origin_x())
            && close(actual.origin_y(), expected.origin_y())
            && close(actual.width(), expected.width())
            && close(actual.height(), expected.height()),
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn aspect_fit_letterboxes_tall_frame_horizontally() {
    // A 1:2 phone frame in a 400x400 panel is 200x400, centered.
    let fitted = aspect_fit(rect(0., 0., 400., 400.), vec2f(1179., 2358.)).unwrap();
    assert_rect_eq(fitted, rect(100., 0., 200., 400.));
}

#[test]
fn aspect_fit_letterboxes_wide_frame_vertically() {
    let fitted = aspect_fit(rect(10., 20., 300., 600.), vec2f(200., 100.)).unwrap();
    assert_rect_eq(fitted, rect(10., 245., 300., 150.));
}

#[test]
fn aspect_fit_rejects_empty_sizes() {
    assert!(aspect_fit(rect(0., 0., 0., 100.), vec2f(10., 10.)).is_none());
    assert!(aspect_fit(rect(0., 0., 100., 100.), vec2f(0., 10.)).is_none());
}

#[test]
fn normalize_maps_into_unit_square() {
    let image = rect(100., 0., 200., 400.);
    assert_eq!(normalize(vec2f(100., 0.), image), Some(vec2f(0., 0.)));
    assert_eq!(normalize(vec2f(300., 400.), image), Some(vec2f(1., 1.)));
    assert_eq!(normalize(vec2f(200., 100.), image), Some(vec2f(0.5, 0.25)));
}

#[test]
fn normalize_rejects_letterbox() {
    let image = rect(100., 0., 200., 400.);
    assert_eq!(normalize(vec2f(50., 200.), image), None);
    assert_eq!(normalize(vec2f(350., 200.), image), None);
    assert_eq!(normalize(vec2f(200., 401.), image), None);
}

#[test]
fn normalize_clamped_pins_to_edges() {
    let image = rect(100., 0., 200., 400.);
    assert_eq!(
        normalize_clamped(vec2f(50., 500.), image),
        Some(vec2f(0., 1.))
    );
    assert_eq!(
        normalize_clamped(vec2f(50., 500.), rect(0., 0., 0., 0.)),
        None
    );
}

#[test]
fn short_still_press_is_tap() {
    let start = Instant::now();
    let mut tracker = GestureTracker::default();
    tracker.press(vec2f(10., 10.), vec2f(0.5, 0.4), start);
    tracker.drag(
        vec2f(12., 11.),
        vec2f(0.51, 0.41),
        start + Duration::from_millis(50),
    );
    let event = tracker.release(
        vec2f(12., 12.),
        vec2f(0.51, 0.41),
        start + Duration::from_millis(120),
    );
    assert_eq!(event, Some(InputEvent::Tap { x: 0.5, y: 0.4 }));
    assert!(!tracker.is_active());
}

#[test]
fn movement_beyond_threshold_is_drag() {
    let start = Instant::now();
    let mut tracker = GestureTracker::default();
    tracker.press(vec2f(10., 10.), vec2f(0.1, 0.1), start);
    tracker.drag(
        vec2f(10., 60.),
        vec2f(0.1, 0.3),
        start + Duration::from_millis(200),
    );
    let event = tracker
        .release(
            vec2f(10., 110.),
            vec2f(0.1, 0.5),
            start + Duration::from_millis(400),
        )
        .unwrap();
    let InputEvent::Drag {
        points,
        duration_ms,
        flick,
    } = event
    else {
        panic!("expected a drag, got {event:?}");
    };
    assert_eq!(points, vec![[0.1, 0.1], [0.1, 0.3], [0.1, 0.5]]);
    assert_eq!(duration_ms, 400);
    assert!(!flick);
}

#[test]
fn small_movement_held_too_long_is_drag() {
    let start = Instant::now();
    let mut tracker = GestureTracker::default();
    tracker.press(vec2f(10., 10.), vec2f(0.2, 0.2), start);
    let event = tracker.release(
        vec2f(11., 10.),
        vec2f(0.2, 0.2),
        start + Duration::from_millis(600),
    );
    assert!(matches!(
        event,
        Some(InputEvent::Drag { ref points, duration_ms: 600, flick: false }) if points.len() == 2
    ));
}

#[test]
fn movement_that_returns_to_start_is_still_drag() {
    let start = Instant::now();
    let mut tracker = GestureTracker::default();
    tracker.press(vec2f(10., 10.), vec2f(0.2, 0.2), start);
    tracker.drag(
        vec2f(30., 10.),
        vec2f(0.3, 0.2),
        start + Duration::from_millis(50),
    );
    let event = tracker.release(
        vec2f(10., 10.),
        vec2f(0.2, 0.2),
        start + Duration::from_millis(100),
    );
    assert!(matches!(event, Some(InputEvent::Drag { .. })));
}

#[test]
fn fast_release_is_flick_with_trailing_path() {
    let start = Instant::now();
    let mut tracker = GestureTracker::default();
    tracker.press(vec2f(0., 0.), vec2f(0.5, 0.9), start);
    // A slow wander first, then a fast 60 px move within the last 60 ms.
    tracker.drag(
        vec2f(0., 10.),
        vec2f(0.5, 0.88),
        start + Duration::from_millis(300),
    );
    tracker.drag(
        vec2f(0., 30.),
        vec2f(0.5, 0.8),
        start + Duration::from_millis(330),
    );
    tracker.drag(
        vec2f(0., 50.),
        vec2f(0.5, 0.7),
        start + Duration::from_millis(350),
    );
    let event = tracker
        .release(
            vec2f(0., 70.),
            vec2f(0.5, 0.6),
            start + Duration::from_millis(370),
        )
        .unwrap();
    let InputEvent::Drag { points, flick, .. } = event else {
        panic!("expected a drag");
    };
    assert!(flick);
    assert_eq!(points.first(), Some(&[0.5, 0.88]));
    assert_eq!(points.last(), Some(&[0.5, 0.6]));
}

#[test]
fn long_drags_are_downsampled() {
    let start = Instant::now();
    let mut tracker = GestureTracker::default();
    tracker.press(vec2f(0., 0.), vec2f(0., 0.), start);
    for i in 1..500 {
        let t = start + Duration::from_millis(i * 10);
        tracker.drag(vec2f(i as f32 * 3., 0.), vec2f(i as f32 / 500., 0.), t);
    }
    let event = tracker
        .release(
            vec2f(1500., 0.),
            vec2f(1., 0.),
            start + Duration::from_secs(20),
        )
        .unwrap();
    let InputEvent::Drag {
        points,
        duration_ms,
        ..
    } = event
    else {
        panic!("expected a drag");
    };
    assert_eq!(points.len(), MAX_DRAG_POINTS);
    assert_eq!(points.first(), Some(&[0., 0.]));
    assert_eq!(points.last(), Some(&[1., 0.]));
    assert_eq!(duration_ms, MAX_DRAG_DURATION_MS);
}

#[test]
fn release_without_press_is_ignored() {
    let mut tracker = GestureTracker::default();
    assert_eq!(
        tracker.release(vec2f(0., 0.), vec2f(0., 0.), Instant::now()),
        None
    );
}

#[test]
fn scroll_batches_and_flips_vertical_axis() {
    let image = rect(0., 0., 200., 400.);
    let mut batch = ScrollBatch::default();
    // Content moving down (positive Warp delta) means the finger moved down: dy < 0.
    assert!(batch.add(vec2f(0.5, 0.5), vec2f(0., 40.), true, image));
    assert!(!batch.add(vec2f(0.9, 0.9), vec2f(20., 40.), true, image));
    assert_eq!(
        batch.flush(),
        Some(InputEvent::Scroll {
            x: 0.5,
            y: 0.5,
            dx: 0.1,
            dy: -0.2,
        })
    );
    assert_eq!(batch.flush(), None);
}

#[test]
fn scroll_converts_wheel_lines_and_clamps() {
    let image = rect(0., 0., 100., 100.);
    let mut batch = ScrollBatch::default();
    batch.add(vec2f(0.5, 0.5), vec2f(0., -1.), false, image);
    assert_eq!(
        batch.flush(),
        Some(InputEvent::Scroll {
            x: 0.5,
            y: 0.5,
            dx: 0.,
            dy: 0.4,
        })
    );
    batch.add(vec2f(0.5, 0.5), vec2f(0., -1000.), true, image);
    assert!(matches!(batch.flush(), Some(InputEvent::Scroll { dy, .. }) if dy == 2.));
}

#[test]
fn zero_scroll_is_dropped() {
    let image = rect(0., 0., 100., 100.);
    let mut batch = ScrollBatch::default();
    batch.add(vec2f(0.5, 0.5), vec2f(0., 0.), true, image);
    assert_eq!(batch.flush(), None);
}

#[test]
fn special_keys_map_to_type_text_characters() {
    let key = |key: &str| Keystroke {
        key: key.to_string(),
        ..Default::default()
    };
    assert_eq!(special_key_text(&key("enter")), Some("\n"));
    assert_eq!(special_key_text(&key("backspace")), Some("\u{8}"));
    assert_eq!(special_key_text(&key("delete")), Some("\u{7F}"));
    assert_eq!(special_key_text(&key("tab")), Some("\t"));
    assert_eq!(special_key_text(&key("a")), None);
    let cmd_enter = Keystroke {
        cmd: true,
        ..key("enter")
    };
    assert_eq!(special_key_text(&cmd_enter), None);
}
