use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::vec2f;

use super::*;

fn meta(width: f32, height: f32) -> FrameMeta {
    FrameMeta {
        device_width: width,
        device_height: height,
        offset_top: 0.,
        page_scale_factor: 1.,
    }
}

#[test]
fn maps_center_point_with_scale() {
    // A 400x300 CSS viewport drawn into a 200x150 rect at (10, 20).
    let rect = RectF::new(vec2f(10., 20.), vec2f(200., 150.));
    let mapped = map_point(vec2f(110., 95.), rect, &meta(400., 300.)).unwrap();
    assert_eq!((mapped.x(), mapped.y()), (200., 150.));
}

#[test]
fn offset_top_is_subtracted() {
    let rect = RectF::new(vec2f(0., 0.), vec2f(100., 100.));
    let frame = FrameMeta {
        offset_top: 10.,
        ..meta(100., 100.)
    };
    assert_eq!(map_point(vec2f(50., 5.), rect, &frame), None);
    let mapped = map_point(vec2f(50., 50.), rect, &frame).unwrap();
    assert_eq!((mapped.x(), mapped.y()), (50., 40.));
}

#[test]
fn outside_image_is_none() {
    let rect = RectF::new(vec2f(10., 20.), vec2f(200., 150.));
    let frame = meta(400., 300.);
    assert_eq!(map_point(vec2f(5., 50.), rect, &frame), None);
    assert_eq!(map_point(vec2f(50., 171.), rect, &frame), None);
    assert_eq!(map_point(vec2f(211., 50.), rect, &frame), None);
}

#[test]
fn empty_image_or_frame_is_none() {
    let rect = RectF::new(vec2f(0., 0.), vec2f(0., 100.));
    assert_eq!(map_point(vec2f(0., 0.), rect, &meta(100., 100.)), None);
    let rect = RectF::new(vec2f(0., 0.), vec2f(100., 100.));
    assert_eq!(map_point(vec2f(1., 1.), rect, &meta(0., 0.)), None);
}
