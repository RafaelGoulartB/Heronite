use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::theme;

/// Width of the mouse target of a draggable scrollbar (the visible thumb is 3px wide, like Heronite's `::-webkit-scrollbar`).
const SCROLLBAR_HIT_W: f32 = 10.;

/// Thumb height and its distance from the track top, in px.
fn thumb_geometry(offset: f32, max: f32, viewport: f32) -> Option<(f32, f32)> {
    if max <= 0.5 || viewport <= 0. {
        return None;
    }
    let thumb = (viewport * viewport / (viewport + max)).max(24.).min(viewport);
    let top = (offset / max).clamp(0., 1.) * (viewport - thumb);
    Some((thumb, top))
}

/// Scroll distance (0..=max) for a thumb whose top edge is at `thumb_top`.
fn scroll_for_thumb_top(thumb_top: f32, thumb: f32, max: f32, viewport: f32) -> f32 {
    let room = viewport - thumb;
    if room <= 0. {
        return 0.;
    }
    (thumb_top / room).clamp(0., 1.) * max
}

/// Marker for the active drag of a scrollbar (`id` tells scrollbars apart).
struct ScrollbarDrag {
    id: &'static str,
}

thread_local! {
    static GRABS: std::cell::RefCell<std::collections::HashMap<&'static str, std::rc::Rc<std::cell::Cell<f32>>>> =
        Default::default();
}

fn grab_cell(id: &'static str) -> std::rc::Rc<std::cell::Cell<f32>> {
    GRABS.with(|g| g.borrow_mut().entry(id).or_default().clone())
}

/// The view shown while dragging: nothing.
pub struct NoDragView;

impl Render for NoDragView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Vertical scrollbar whose thumb can be grabbed and dragged; a click on the track jumps there.
pub fn scrollbar_draggable(
    id: &'static str,
    offset: Pixels,
    max: Pixels,
    viewport: Pixels,
    scroll_to: impl Fn(f32, &mut Window, &mut App) + 'static,
    dragging: Option<std::rc::Rc<dyn Fn(bool)>>,
) -> Option<Stateful<Div>> {
    scrollbar(id, Axis::Vertical, offset, max, viewport, scroll_to, dragging)
}

/// Horizontal counterpart, over the bottom of the containing track.
pub fn horizontal_scrollbar(
    id: &'static str,
    offset: Pixels,
    max: Pixels,
    viewport: Pixels,
    scroll_to: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> Option<Stateful<Div>> {
    scrollbar(id, Axis::Horizontal, offset, max, viewport, scroll_to, None)
}

fn scrollbar(
    id: &'static str,
    axis: Axis,
    offset: Pixels,
    max: Pixels,
    viewport: Pixels,
    scroll_to: impl Fn(f32, &mut Window, &mut App) + 'static,
    dragging: Option<std::rc::Rc<dyn Fn(bool)>>,
) -> Option<Stateful<Div>> {
    use std::cell::Cell;
    use std::rc::Rc;

    let (offset, max_px, viewport_px) = (f32::from(-offset), f32::from(max), f32::from(viewport));
    let (thumb, top) = thumb_geometry(offset, max_px, viewport_px)?;

    let along = move |p: Point<Pixels>| {
        f32::from(match axis {
            Axis::Vertical => p.y,
            Axis::Horizontal => p.x,
        })
    };
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::new(Cell::new(Bounds::default()));
    // Pointer-to-thumb-top distance while dragging.
    let grab = grab_cell(id);
    let scroll_to = Rc::new(scroll_to);

    let on_down = {
        let (bounds, grab, scroll_to, dragging) = (bounds.clone(), grab.clone(), scroll_to.clone(), dragging.clone());
        move |ev: &MouseDownEvent, window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            let y = along(ev.position - bounds.get().origin);
            let on_thumb = y >= top && y <= top + thumb;
            grab.set(if on_thumb { y - top } else { thumb / 2. });
            if let Some(d) = &dragging {
                d(true);
            }
            if !on_thumb {
                scroll_to(scroll_for_thumb_top(y - thumb / 2., thumb, max_px, viewport_px), window, cx);
            }
        }
    };
    let on_up = {
        let dragging = dragging.clone();
        move |_: &MouseUpEvent, _: &mut Window, _: &mut App| {
            if let Some(d) = &dragging {
                d(false);
            }
        }
    };
    let on_move = {
        let (bounds, grab, scroll_to, own) = (bounds.clone(), grab.clone(), scroll_to.clone(), id);
        move |ev: &DragMoveEvent<ScrollbarDrag>, window: &mut Window, cx: &mut App| {
            if ev.drag(cx).id != own {
                return;
            }
            let y = along(ev.event.position - bounds.get().origin) - grab.get();
            scroll_to(scroll_for_thumb_top(y, thumb, max_px, viewport_px), window, cx);
        }
    };

    Some(
        div()
            .id(id)
            .absolute()
            .bottom_0()
            .right_0()
            .map(|d| match axis {
                Axis::Vertical => d.top_0().w(px(SCROLLBAR_HIT_W)),
                Axis::Horizontal => d.left_0().h(px(SCROLLBAR_HIT_W)),
            })
            .block_mouse_except_scroll()
            .on_mouse_down(MouseButton::Left, on_down)
            .on_mouse_up(MouseButton::Left, on_up.clone())
            .on_mouse_up_out(MouseButton::Left, on_up)
            .on_drag(ScrollbarDrag { id }, |_, _, _, cx| cx.new(|_| NoDragView))
            .on_drag_move::<ScrollbarDrag>(on_move)
            .child(
                canvas(
                    {
                        let bounds = bounds.clone();
                        move |b, _, _| bounds.set(b)
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(div().absolute().rounded_full().map(|d| match axis {
                Axis::Vertical => d.top(px(top)).right(px(1.)).w(px(3.)).h(px(thumb)).bg(theme::ink_a(0.16)),
                Axis::Horizontal => d.left(px(top)).bottom(px(3.)).w(px(thumb)).h(px(5.)).bg(theme::ink_a(0.25)),
            })),
    )
}

#[derive(Default)]
struct Scrolls(std::collections::HashMap<SharedString, ScrollHandle>);

impl Global for Scrolls {}

/// The `inset` of a scrollbar beside the edge of a sheet or a drawer, clear of its rounded corners.
pub const SHEET_BAR_INSET: f32 = 20.;

/// The scroll kept under `key`, for areas whose view has no field for it.
pub fn scroll_of(key: impl Into<SharedString>, cx: &mut App) -> ScrollHandle {
    cx.default_global::<Scrolls>().0.entry(key.into()).or_default().clone()
}

/// `area` (which holds the element scrolled by `scroll`) with its scrollbar
/// `right` px from its edge, when the content is taller than it. `inset`
/// shortens the bar at both ends, to keep it inside rounded corners.
pub fn with_scrollbar(area: Div, id: &'static str, scroll: &ScrollHandle, right: f32, inset: f32) -> Div {
    let (offset, max, height) = (scroll.offset().y, scroll.max_offset().y, scroll.bounds().size.height);
    // The sizes are known only after the layout: draw once more when they changed.
    let laid_out = scroll.clone();
    let watch = canvas(
        move |_, window, _| {
            if laid_out.max_offset().y != max || laid_out.bounds().size.height != height {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0();
    let to = scroll.clone();
    let bar = scrollbar_draggable(
        id,
        offset,
        max,
        height - px(2. * inset),
        move |distance, window, _| {
            to.set_offset(point(px(0.), px(-distance)));
            window.refresh();
        },
        None,
    );
    area.relative().child(watch).children(bar.map(|b| b.right(px(right)).top(px(inset)).bottom(px(inset))))
}
