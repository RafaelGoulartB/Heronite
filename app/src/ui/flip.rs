//! Elements that slide to their new place when they are put in another order.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::theme;

const SLIDE: Duration = Duration::from_millis(220);

/// Where each [`Flip`] was laid out last (window coordinates), by its key:
/// its place, not where it is on its way there.
pub type Places = Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>;

/// `child`, sliding from the place it had when `epoch` changes. Its parent
/// lays it out as it would `child`; `key` is its element id.
pub fn flip(key: impl Into<SharedString>, epoch: u64, places: &Places, child: impl IntoElement) -> Flip {
    Flip { key: key.into(), epoch, places: places.clone(), child: child.into_any_element() }
}

pub struct Flip {
    key: SharedString,
    epoch: u64,
    places: Places,
    child: AnyElement,
}

/// An element's slide, kept between frames.
#[derive(Clone, Copy)]
struct Slide {
    epoch: u64,
    /// Its place in the last frame.
    origin: Point<Pixels>,
    /// How far from its place it started.
    from: Point<Pixels>,
    start: Instant,
}

impl Slide {
    fn offset(&self, now: Instant) -> Point<Pixels> {
        let t = now.duration_since(self.start).as_secs_f32() / SLIDE.as_secs_f32();
        if t >= 1. {
            return Point::default();
        }
        let left = 1. - ease_out_quint()(t);
        point(self.from.x * left, self.from.y * left)
    }

    /// The slide of an element now at `origin`: a new one starts where the
    /// element is seen, so a change in the middle of another does not jump.
    fn next(self, epoch: u64, origin: Point<Pixels>, now: Instant) -> Self {
        if self.epoch == epoch {
            return Self { origin, ..self };
        }
        Self { epoch, origin, from: self.origin + self.offset(now) - origin, start: now }
    }
}

impl IntoElement for Flip {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Flip {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name(self.key.clone()))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.places.borrow_mut().insert(self.key.clone(), bounds);
        let (epoch, now) = (self.epoch, Instant::now());
        let animated = theme::animations() && !cx.reduce_motion();
        let offset = match id {
            Some(id) => window.with_element_state(id, |last: Option<Slide>, window| {
                let still = Slide { epoch, origin: bounds.origin, from: Point::default(), start: now };
                let slide = last.filter(|_| animated).map_or(still, |s| s.next(epoch, bounds.origin, now));
                let offset = slide.offset(now);
                if offset != Point::default() {
                    window.request_animation_frame();
                }
                (offset, slide)
            }),
            None => Point::default(),
        };
        window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use gpui_kit::{point, px, Point};

    use super::{Slide, SLIDE};

    #[test]
    fn a_slide_starts_where_the_element_is_seen_and_ends_in_its_place() {
        let start = Instant::now();
        let at = |x: f32| point(px(x), px(0.));
        let still = Slide { epoch: 1, origin: at(100.), from: Point::default(), start };
        // Scrolled, not reordered: no slide.
        assert_eq!(still.next(1, at(80.), start).offset(start), at(0.));

        let moved = still.next(2, at(300.), start);
        assert_eq!(moved.offset(start), at(-200.));
        assert_eq!(moved.offset(start + SLIDE), at(0.));

        // Moved back halfway through: from where it is, not from its place.
        let half = start + SLIDE / 4;
        let seen = moved.origin + moved.offset(half);
        let back = moved.next(3, at(100.), half);
        assert_eq!(back.origin + back.offset(half), seen);
    }
}
