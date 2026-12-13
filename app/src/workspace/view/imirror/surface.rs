//! The element that hosts the mirrored frame and turns mouse, scroll and keyboard events into
//! [`IMirrorPanelAction`]s with panel-local positions.

use std::cell::RefCell;
use std::rc::Rc;

use pathfinder_geometry::rect::RectF;
use pathfinder_geometry::vector::Vector2F;
use warpui::elements::{Point, ZIndex};
use warpui::event::DispatchedEvent;
use warpui::{
    AfterLayoutContext, AppContext, Element, Event, EventContext, LayoutContext, PaintContext,
    SizeConstraint,
};

use super::input::special_key_text;
use super::panel::IMirrorPanelAction;

/// Geometry and press state shared between a panel view and the [`MirrorSurface`] it renders.
/// Created once per panel and cloned into each render, like a `MouseStateHandle`.
pub type SurfaceHandle = Rc<RefCell<SurfaceState>>;

#[derive(Debug, Default)]
pub struct SurfaceState {
    size: Option<Vector2F>,
    scale_factor: f32,
    /// Whether a press started on the surface, so drags and the release are tracked even after
    /// the pointer leaves it.
    pressed: bool,
}

impl SurfaceState {
    /// The surface's logical bounds, origin at its top-left corner.
    pub fn local_bounds(&self) -> Option<RectF> {
        self.size.map(|size| RectF::new(Vector2F::zero(), size))
    }

    /// The surface width in device pixels, as of the last paint.
    pub fn pixel_width(&self) -> Option<f32> {
        self.size.map(|size| size.x() * self.scale_factor)
    }

    pub(crate) fn record_paint(&mut self, size: Option<Vector2F>, scale_factor: f32) {
        self.size = size;
        self.scale_factor = scale_factor;
    }

    pub(crate) fn begin_press(&mut self) {
        self.pressed = true;
    }

    pub(crate) fn is_pressed(&self) -> bool {
        self.pressed
    }

    /// Ends a press, returning whether one was in progress.
    pub(crate) fn end_press(&mut self) -> bool {
        std::mem::take(&mut self.pressed)
    }
}

pub struct MirrorSurface {
    child: Box<dyn Element>,
    surface: SurfaceHandle,
    is_focused: bool,
    size: Option<Vector2F>,
    origin: Option<Point>,
    child_max_z_index: Option<ZIndex>,
}

impl MirrorSurface {
    pub fn new(child: Box<dyn Element>, surface: SurfaceHandle, is_focused: bool) -> Self {
        Self {
            child,
            surface,
            is_focused,
            size: None,
            origin: None,
            child_max_z_index: None,
        }
    }

    fn contains(&self, position: Vector2F, ctx: &EventContext) -> bool {
        let (Some(origin), Some(size), Some(z_index)) =
            (self.origin, self.size, self.child_max_z_index)
        else {
            return false;
        };
        !ctx.is_covered(Point::from_vec2f(position, z_index))
            && ctx
                .visible_rect(origin, size)
                .is_some_and(|rect| rect.contains_point(position))
    }

    fn local(&self, position: Vector2F) -> Vector2F {
        self.origin
            .map_or(position, |origin| position - origin.xy())
    }
}

impl Element for MirrorSurface {
    fn layout(
        &mut self,
        constraint: SizeConstraint,
        ctx: &mut LayoutContext,
        app: &AppContext,
    ) -> Vector2F {
        let pick = |max: f32, min: f32| if max.is_finite() { max } else { min };
        let size = Vector2F::new(
            pick(constraint.max.x(), constraint.min.x()),
            pick(constraint.max.y(), constraint.min.y()),
        );
        self.child.layout(SizeConstraint::strict(size), ctx, app);
        self.size = Some(size);
        size
    }

    fn after_layout(&mut self, ctx: &mut AfterLayoutContext, app: &AppContext) {
        self.child.after_layout(ctx, app);
    }

    fn paint(&mut self, origin: Vector2F, ctx: &mut PaintContext, app: &AppContext) {
        self.origin = Some(Point::from_vec2f(origin, ctx.scene.z_index()));
        {
            self.surface
                .borrow_mut()
                .record_paint(self.size, ctx.scene.scale_factor());
        }
        self.child.paint(origin, ctx, app);
        self.child_max_z_index = Some(ctx.scene.max_active_z_index());
    }

    fn size(&self) -> Option<Vector2F> {
        self.size
    }

    fn origin(&self) -> Option<Point> {
        self.origin
    }

    fn dispatch_event(
        &mut self,
        event: &DispatchedEvent,
        ctx: &mut EventContext,
        app: &AppContext,
    ) -> bool {
        if self.child.dispatch_event(event, ctx, app) {
            return true;
        }
        match event.raw_event() {
            Event::LeftMouseDown { position, .. } => {
                if !self.contains(*position, ctx) {
                    return false;
                }
                self.surface.borrow_mut().begin_press();
                ctx.dispatch_typed_action(IMirrorPanelAction::PointerDown {
                    position: self.local(*position),
                });
                true
            }
            Event::LeftMouseDragged { position, .. } => {
                if !self.surface.borrow().is_pressed() {
                    return false;
                }
                ctx.dispatch_typed_action(IMirrorPanelAction::PointerDragged {
                    position: self.local(*position),
                });
                true
            }
            Event::LeftMouseUp { position, .. } => {
                if !self.surface.borrow_mut().end_press() {
                    return false;
                }
                ctx.dispatch_typed_action(IMirrorPanelAction::PointerUp {
                    position: self.local(*position),
                });
                true
            }
            Event::ScrollWheel {
                position,
                delta,
                precise,
                ..
            } => {
                if !self.contains(*position, ctx) {
                    return false;
                }
                ctx.dispatch_typed_action(IMirrorPanelAction::Scroll {
                    position: self.local(*position),
                    delta: *delta,
                    precise: *precise,
                });
                true
            }
            Event::TypedCharacters { chars } if self.is_focused && !chars.is_empty() => {
                ctx.dispatch_typed_action(IMirrorPanelAction::Text(chars.clone()));
                true
            }
            Event::KeyDown { keystroke, .. } if self.is_focused => {
                let Some(text) = special_key_text(keystroke) else {
                    return false;
                };
                ctx.dispatch_typed_action(IMirrorPanelAction::Text(text.to_string()));
                true
            }
            _ => false,
        }
    }
}
