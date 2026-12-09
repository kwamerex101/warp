//! Pure input mapping for the iMirror panel: aspect-fit geometry, tap/drag classification and
//! scroll batching. Everything here works in panel-local logical pixels and produces
//! [`InputEvent`]s with coordinates normalized to the mirrored frame.

use std::time::Duration;

use instant::Instant;

use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::{Vector2F, vec2f};
use warpui::keymap::Keystroke;

use super::client::InputEvent;

/// A press that moves less than this (in logical pixels) and is released within
/// [`TAP_MAX_DURATION`] is a tap.
pub const TAP_MAX_MOVEMENT: f32 = 4.;
pub const TAP_MAX_DURATION: Duration = Duration::from_millis(300);

/// Wheel and trackpad deltas are accumulated for this long before being sent as one scroll.
pub const SCROLL_BATCH_INTERVAL: Duration = Duration::from_millis(60);

/// Pixels per line for non-precise (legacy mouse wheel) deltas, matching `Scrollable`.
const PIXELS_PER_WHEEL_LINE: f32 = 40.;

/// Samples closer than this to the previous one are dropped so a slow drag doesn't flood the path.
const DRAG_SAMPLE_MIN_DISTANCE: f32 = 2.;

/// Upper bound on the points sent for one drag; the server accepts up to 1024.
const MAX_DRAG_POINTS: usize = 64;

/// Flick detection mirrors iMirror's own preview: the trailing 80 ms of travel must span at least
/// three samples, cover more than 25 px and move faster than 800 px/s.
const FLICK_WINDOW: Duration = Duration::from_millis(80);
const FLICK_MIN_SAMPLES: usize = 3;
const FLICK_MIN_DISTANCE: f32 = 25.;
const FLICK_MIN_SPEED: f32 = 800.;

/// The server rejects `durationMs` outside this range.
const MIN_DRAG_DURATION_MS: u32 = 1;
const MAX_DRAG_DURATION_MS: u32 = 10_000;

/// The server rejects scroll deltas whose magnitude exceeds this fraction of the frame.
const MAX_SCROLL_FRACTION: f32 = 2.;

/// Returns the rect `content` occupies when aspect-fit and centered within `container`, or `None`
/// if either has no area.
pub fn aspect_fit(container: RectF, content: Vector2F) -> Option<RectF> {
    let container_size = container.size();
    if content.x() <= 0.
        || content.y() <= 0.
        || container_size.x() <= 0.
        || container_size.y() <= 0.
    {
        return None;
    }
    let scale = (container_size.x() / content.x()).min(container_size.y() / content.y());
    let size = content * scale;
    let origin = container.origin() + (container_size - size) * 0.5;
    Some(RectF::new(origin, size))
}

/// Maps `point` into 0..1 coordinates within `image`, or `None` if it falls in the letterbox.
pub fn normalize(point: Vector2F, image: RectF) -> Option<Vector2F> {
    let normalized = normalize_unclamped(point, image)?;
    let in_range = |v: f32| (0.0..=1.0).contains(&v);
    (in_range(normalized.x()) && in_range(normalized.y())).then_some(normalized)
}

/// Maps `point` into `image`, clamping to its edges. Used for drag samples that leave the frame.
pub fn normalize_clamped(point: Vector2F, image: RectF) -> Option<Vector2F> {
    let normalized = normalize_unclamped(point, image)?;
    Some(vec2f(
        normalized.x().clamp(0., 1.),
        normalized.y().clamp(0., 1.),
    ))
}

fn normalize_unclamped(point: Vector2F, image: RectF) -> Option<Vector2F> {
    let size = image.size();
    if size.x() <= 0. || size.y() <= 0. {
        return None;
    }
    let relative = point - image.origin();
    Some(vec2f(relative.x() / size.x(), relative.y() / size.y()))
}

/// Text to send for keys that don't produce typed characters, using the characters XCUITest's
/// `typeText` understands (the same mapping as iMirror's own preview).
pub fn special_key_text(keystroke: &Keystroke) -> Option<&'static str> {
    if keystroke.cmd || keystroke.ctrl || keystroke.alt || keystroke.meta {
        return None;
    }
    match keystroke.key.as_str() {
        "backspace" => Some("\u{8}"),
        "delete" => Some("\u{7F}"),
        "enter" | "numpadenter" => Some("\n"),
        "tab" => Some("\t"),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    /// Panel-local logical position, used for movement and velocity.
    position: Vector2F,
    /// Position normalized to the frame, which is what gets sent.
    normalized: Vector2F,
    at: Instant,
}

/// Classifies a press/drag/release sequence into a tap or a drag.
#[derive(Debug, Default)]
pub struct GestureTracker {
    samples: Vec<Sample>,
    max_distance: f32,
}

impl GestureTracker {
    pub fn is_active(&self) -> bool {
        !self.samples.is_empty()
    }

    pub fn press(&mut self, position: Vector2F, normalized: Vector2F, at: Instant) {
        self.samples.clear();
        self.max_distance = 0.;
        self.samples.push(Sample {
            position,
            normalized,
            at,
        });
    }

    pub fn drag(&mut self, position: Vector2F, normalized: Vector2F, at: Instant) {
        let (Some(first), Some(last)) = (self.samples.first(), self.samples.last()) else {
            return;
        };
        self.max_distance = self.max_distance.max((position - first.position).length());
        if (position - last.position).length() < DRAG_SAMPLE_MIN_DISTANCE {
            return;
        }
        self.samples.push(Sample {
            position,
            normalized,
            at,
        });
    }

    /// Ends the gesture and returns the input it represents, if a gesture was active.
    pub fn release(
        &mut self,
        position: Vector2F,
        normalized: Vector2F,
        at: Instant,
    ) -> Option<InputEvent> {
        let mut samples = std::mem::take(&mut self.samples);
        let first = *samples.first()?;
        let max_distance = self.max_distance.max((position - first.position).length());
        self.max_distance = 0.;

        if max_distance < TAP_MAX_MOVEMENT && at.duration_since(first.at) < TAP_MAX_DURATION {
            return Some(InputEvent::Tap {
                x: first.normalized.x(),
                y: first.normalized.y(),
            });
        }

        samples.push(Sample {
            position,
            normalized,
            at,
        });
        let flick = is_flick(&samples);
        let path = if flick {
            trailing_window(&samples)
        } else {
            &samples[..]
        };
        let duration_ms = path
            .last()
            .map(|last| last.at.duration_since(path[0].at).as_millis())
            .unwrap_or_default()
            .clamp(MIN_DRAG_DURATION_MS as u128, MAX_DRAG_DURATION_MS as u128)
            as u32;
        Some(InputEvent::Drag {
            points: downsample(path, MAX_DRAG_POINTS)
                .map(|sample| [sample.normalized.x(), sample.normalized.y()])
                .collect(),
            duration_ms,
            flick,
        })
    }

    pub fn cancel(&mut self) {
        self.samples.clear();
        self.max_distance = 0.;
    }
}

/// The samples within [`FLICK_WINDOW`] of the last one. Always at least two samples when the
/// input has two or more.
fn trailing_window(samples: &[Sample]) -> &[Sample] {
    let Some(last) = samples.last() else {
        return samples;
    };
    let mut start = samples.len() - 1;
    while start > 0 && last.at.duration_since(samples[start - 1].at) < FLICK_WINDOW {
        start -= 1;
    }
    &samples[start.min(samples.len().saturating_sub(2))..]
}

fn is_flick(samples: &[Sample]) -> bool {
    let window = trailing_window(samples);
    let (Some(first), Some(last)) = (window.first(), window.last()) else {
        return false;
    };
    if window.len() < FLICK_MIN_SAMPLES {
        return false;
    }
    let distance = (last.position - first.position).length();
    let seconds = last
        .at
        .duration_since(first.at)
        .as_secs_f32()
        .max(1. / 240.);
    distance > FLICK_MIN_DISTANCE && distance / seconds > FLICK_MIN_SPEED
}

/// Evenly picks at most `max` samples, always keeping the first and last.
fn downsample(samples: &[Sample], max: usize) -> impl Iterator<Item = &Sample> {
    let len = samples.len();
    let count = len.min(max.max(2));
    (0..count).map(move |i| {
        let index = if count <= 1 {
            0
        } else {
            i * (len - 1) / (count - 1)
        };
        &samples[index]
    })
}

/// Accumulates wheel/trackpad deltas into one scroll per [`SCROLL_BATCH_INTERVAL`].
#[derive(Debug, Default)]
pub struct ScrollBatch {
    pending: Option<PendingScroll>,
}

#[derive(Debug)]
struct PendingScroll {
    anchor: Vector2F,
    delta: Vector2F,
}

impl ScrollBatch {
    /// Adds a raw scroll `delta` (Warp's content displacement, +y down) anchored at the
    /// normalized `anchor`, over a frame drawn in `image`. Returns `true` when this starts a new
    /// batch, meaning the caller should schedule [`Self::flush`].
    pub fn add(&mut self, anchor: Vector2F, delta: Vector2F, precise: bool, image: RectF) -> bool {
        let size = image.size();
        if size.x() <= 0. || size.y() <= 0. {
            return false;
        }
        let pixels = if precise {
            delta
        } else {
            delta * PIXELS_PER_WHEEL_LINE
        };
        // The server's dy > 0 means the finger moves up. With natural scrolling the content
        // follows the finger, so finger travel is Warp's content displacement with y flipped.
        let fraction = vec2f(pixels.x() / size.x(), -pixels.y() / size.y());
        match &mut self.pending {
            Some(pending) => {
                pending.delta += fraction;
                false
            }
            None => {
                self.pending = Some(PendingScroll {
                    anchor,
                    delta: fraction,
                });
                true
            }
        }
    }

    pub fn flush(&mut self) -> Option<InputEvent> {
        let PendingScroll { anchor, delta } = self.pending.take()?;
        if delta.x() == 0. && delta.y() == 0. {
            return None;
        }
        Some(InputEvent::Scroll {
            x: anchor.x(),
            y: anchor.y(),
            dx: delta.x().clamp(-MAX_SCROLL_FRACTION, MAX_SCROLL_FRACTION),
            dy: delta.y().clamp(-MAX_SCROLL_FRACTION, MAX_SCROLL_FRACTION),
        })
    }

    pub fn clear(&mut self) {
        self.pending = None;
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
