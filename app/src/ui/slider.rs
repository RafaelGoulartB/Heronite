// Adapted from `gpui-component` 0.7.1 (`src/slider.rs`), Copyright 2024 - 2026 Longbridge
// <https://longbridge.com>, licensed under the Apache License, Version 2.0 (see
// `licenses/Apache-2.0.txt`). Modified for Heronite to use `gpui-base` theme tokens directly
// without depending on `gpui-component`.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::slider::{Slider as BaseSlider, SliderIndicator, SliderThumb, SliderTrack};
pub use gpui_kit::base::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::base::{spring, Spring, Theme};
use gpui_kit::prelude::*;
use gpui_kit::*;

const THUMB_RING_WIDTH: Pixels = px(3.);
const THUMB_RING_OPACITY: f32 = 0.5;

#[derive(Default)]
struct ThumbInteraction {
    hovered: bool,
    pressed: bool,
}

impl ThumbInteraction {
    fn is_active(&self) -> bool {
        self.hovered || self.pressed
    }
}

struct ThumbRing {
    interaction: Entity<ThumbInteraction>,
    width: Pixels,
    color: Hsla,
}

impl ThumbRing {
    fn new(id: EntityId, start: bool, color: Hsla, window: &mut Window, cx: &mut App) -> Self {
        let channel = if start { "start" } else { "end" };
        let interaction =
            window.use_keyed_state(ElementId::NamedChild(Arc::new(("slider-thumb-ring", id).into()), channel.into()), cx, |_, _| {
                ThumbInteraction::default()
            });
        let progress = spring(
            (("slider-thumb-ring", id), channel),
            if interaction.read(cx).is_active() { 1. } else { 0. },
            Spring::new(Duration::from_millis(180)),
            window,
            cx,
        );
        Self { interaction, width: THUMB_RING_WIDTH * progress, color: color.alpha(THUMB_RING_OPACITY * progress) }
    }

    fn press_listener<E>(&self, pressed: bool) -> impl Fn(&E, &mut Window, &mut App) + use<E> {
        let interaction = self.interaction.clone();
        move |_, _, cx| {
            interaction.update(cx, |interaction, cx| {
                if interaction.pressed != pressed {
                    interaction.pressed = pressed;
                    cx.notify();
                }
            });
        }
    }
}

/// Styled slider backed by `gpui_kit::base::slider::Slider`.
#[derive(IntoElement)]
pub struct Slider {
    state: Entity<SliderState>,
    style: StyleRefinement,
}

impl Slider {
    pub fn new(state: &Entity<SliderState>) -> Self {
        Self { state: state.clone(), style: StyleRefinement::default() }
    }
}

impl Styled for Slider {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.read(cx);
        let is_range = state.value().is_range();
        let percentage = state.percentage();
        let bar_start = relative(percentage.start);
        let bar_end = relative(1. - percentage.end);

        let colors = Theme::global(cx).tokens.colors;
        let bar_color = self.style.background.clone().and_then(|bg| bg.color()).unwrap_or_else(|| colors.primary.into());
        let thumb_bg: Background = self.style.text.color.map(Into::into).unwrap_or_else(|| colors.primary.into());
        let ring_color = colors.ring;

        let entity_id = self.state.entity_id();
        let start_ring = is_range.then(|| ThumbRing::new(entity_id, true, ring_color, window, cx));
        let end_ring = ThumbRing::new(entity_id, false, ring_color, window, cx);

        let thumb = |position: DefiniteLength, start: bool, ring: ThumbRing| {
            SliderThumb::new(&self.state)
                .axis(Axis::Horizontal)
                .start(start)
                .absolute()
                .top(px(-5.))
                .left(position)
                .ml(-px(8.))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .rounded_full()
                .bg(bar_color.opacity(0.5))
                .size_4()
                .p(px(1.))
                .on_hover({
                    let interaction = ring.interaction.clone();
                    move |entered, _, cx| {
                        let entered = *entered;
                        interaction.update(cx, |interaction, cx| {
                            if interaction.hovered != entered {
                                interaction.hovered = entered;
                                cx.notify();
                            }
                        });
                    }
                })
                .capture_any_mouse_down(ring.press_listener(true))
                .capture_any_mouse_up(ring.press_listener(false))
                .on_mouse_up_out(MouseButton::Left, ring.press_listener(false))
                .child(
                    div()
                        .flex_none()
                        .absolute()
                        .top(-ring.width)
                        .left(-ring.width)
                        .right(-ring.width)
                        .bottom(-ring.width)
                        .rounded_full()
                        .border(ring.width)
                        .border_color(ring.color),
                )
                .child(div().flex_shrink_0().size_full().rounded_full().bg(thumb_bg))
        };

        let mut base = BaseSlider::new(&self.state).axis(Axis::Horizontal).flex().flex_1().items_center().justify_center().w_full();
        base.style().refine(&self.style);
        base.bg(transparent_black()).text_color(colors.foreground).child(
            SliderTrack::new(&self.state).axis(Axis::Horizontal).flex().items_center().h_6().w_full().flex_shrink_0().child(
                SliderIndicator::new(&self.state)
                    .relative()
                    .w_full()
                    .h_1p5()
                    .bg(bar_color.opacity(0.2))
                    .active(|this| this.bg(bar_color.opacity(0.4)))
                    .rounded_full()
                    .child(div().absolute().h_full().left(bar_start).right(bar_end).bg(bar_color).rounded_full())
                    .when_some(start_ring, |this, ring| this.child(thumb(relative(percentage.start), true, ring)))
                    .child(thumb(relative(percentage.end), false, end_ring)),
            ),
        )
    }
}
