//! The element that hosts the page frame and turns mouse, scroll and keyboard events into
//! [`BrowserPanelAction`]s with surface-local positions.

use pathfinder_geometry::vector::Vector2F;
use warpui::elements::{Point, ZIndex};
use warpui::event::DispatchedEvent;
use warpui::{
    AfterLayoutContext, AppContext, Element, Event, EventContext, LayoutContext, PaintContext,
    SizeConstraint,
};

use super::keys::{KeyInput, map_keystroke};
use super::panel::BrowserPanelAction;
use crate::workspace::view::imirror::SurfaceHandle;

pub struct BrowserSurface {
    child: Box<dyn Element>,
    surface: SurfaceHandle,
    is_focused: bool,
    size: Option<Vector2F>,
    origin: Option<Point>,
    child_max_z_index: Option<ZIndex>,
}

impl BrowserSurface {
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

impl Element for BrowserSurface {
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
        self.surface
            .borrow_mut()
            .record_paint(self.size, ctx.scene.scale_factor());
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
            Event::LeftMouseDown {
                position,
                click_count,
                ..
            } => {
                if !self.contains(*position, ctx) {
                    return false;
                }
                self.surface.borrow_mut().begin_press();
                ctx.dispatch_typed_action(BrowserPanelAction::PointerDown {
                    position: self.local(*position),
                    click_count: *click_count,
                });
                true
            }
            Event::LeftMouseDragged { position, .. } => {
                if !self.surface.borrow().is_pressed() {
                    return false;
                }
                ctx.dispatch_typed_action(BrowserPanelAction::PointerMoved {
                    position: self.local(*position),
                });
                true
            }
            Event::LeftMouseUp { position, .. } => {
                if !self.surface.borrow_mut().end_press() {
                    return false;
                }
                ctx.dispatch_typed_action(BrowserPanelAction::PointerUp {
                    position: self.local(*position),
                });
                true
            }
            Event::MouseMoved { position, .. } => {
                if self.surface.borrow().is_pressed() || !self.contains(*position, ctx) {
                    return false;
                }
                ctx.dispatch_typed_action(BrowserPanelAction::PointerMoved {
                    position: self.local(*position),
                });
                false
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
                ctx.dispatch_typed_action(BrowserPanelAction::Wheel {
                    position: self.local(*position),
                    delta: *delta,
                    precise: *precise,
                });
                true
            }
            Event::TypedCharacters { chars } if self.is_focused && !chars.is_empty() => {
                ctx.dispatch_typed_action(BrowserPanelAction::Text(chars.clone()));
                true
            }
            Event::KeyDown {
                keystroke,
                is_composing: false,
                ..
            } if self.is_focused => {
                if map_keystroke(keystroke) == KeyInput::PassToApp {
                    return false;
                }
                ctx.dispatch_typed_action(BrowserPanelAction::Key(keystroke.clone()));
                true
            }
            _ => false,
        }
    }
}
