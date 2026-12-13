//! Mapping between panel points and page CSS pixels.

use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::{Vector2F, vec2f};

use super::cdp::FrameMeta;

/// Maps a point in panel coordinates to page CSS pixels using the frame as drawn in
/// `image_rect`. Returns `None` outside the image or when the frame has no size.
pub fn map_point(panel_point: Vector2F, image_rect: RectF, meta: &FrameMeta) -> Option<Vector2F> {
    let size = image_rect.size();
    if size.x() <= 0. || size.y() <= 0. || meta.device_width <= 0. || meta.device_height <= 0. {
        return None;
    }
    let relative = panel_point - image_rect.origin();
    let (rx, ry) = (relative.x() / size.x(), relative.y() / size.y());
    if !(0. ..=1.).contains(&rx) || !(0. ..=1.).contains(&ry) {
        return None;
    }
    let scale = if meta.page_scale_factor > 0. {
        meta.page_scale_factor
    } else {
        1.
    };
    let x = rx * meta.device_width / scale;
    let y = ry * meta.device_height / scale - meta.offset_top;
    (y >= 0.).then(|| vec2f(x, y))
}

#[cfg(test)]
#[path = "geometry_tests.rs"]
mod tests;
