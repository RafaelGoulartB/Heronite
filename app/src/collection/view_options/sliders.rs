//! The menu's sliders: applied at each step, saved when let go.

use crate::ui::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{INTERFACE_BLUR_RANGE, INTERFACE_BLUR_STEP, INTERFACE_OPACITY_RANGE, LIST_ROW_HEIGHT_RANGE};
use heronite_data::settings::PartialBackground;
use heronite_data::ui_state::GRID_COVER_W;

use super::Held;
use crate::collection::CollectionView;
use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LookField {
    /// The grid's cover width (`ui-state.json`).
    GridCover,
    ListRowHeight,
    /// The Collection art's opacity (`appearance.json`).
    Opacity,
    /// The rest of the background is `local_library/settings.json`.
    Dimming,
    Blur,
    Saturation,
    Scrim,
    /// The glass panels' opacity and blur (`appearance.json`).
    PanelOpacity,
    PanelBlur,
}

impl LookField {
    /// Min, max and step: the ranges of Settings → Appearance.
    fn range(self) -> (f32, f32, f32) {
        match self {
            Self::GridCover => (GRID_COVER_W.0, GRID_COVER_W.1, 2.),
            Self::ListRowHeight => (LIST_ROW_HEIGHT_RANGE.0, LIST_ROW_HEIGHT_RANGE.1, 1.),
            Self::Opacity => (0., 100., 1.),
            Self::Dimming => (0., 90., 1.),
            Self::Blur => (0., 40., 1.),
            Self::Saturation | Self::Scrim => (0., 150., 1.),
            Self::PanelOpacity => (INTERFACE_OPACITY_RANGE.0, INTERFACE_OPACITY_RANGE.1, 1.),
            Self::PanelBlur => (INTERFACE_BLUR_RANGE.0, INTERFACE_BLUR_RANGE.1, INTERFACE_BLUR_STEP),
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::GridCover | Self::ListRowHeight | Self::Blur | Self::PanelBlur => " px",
            _ => "%",
        }
    }

    /// The menu itself is what shows a panel's look: it stays whole then.
    fn seen_behind(self) -> bool {
        !matches!(self, Self::PanelOpacity | Self::PanelBlur)
    }

    /// What letting go at `v` saves in `local_library/settings.json`: only
    /// this field, since another process may have changed the others meanwhile.
    pub(super) fn background_patch(self, v: f32) -> Option<PartialBackground> {
        let (v, none) = (Some(v as f64), PartialBackground::default());
        match self {
            Self::Dimming => Some(PartialBackground { dimming: v, ..none }),
            Self::Blur => Some(PartialBackground { blur: v, ..none }),
            Self::Saturation => Some(PartialBackground { saturation: v, ..none }),
            Self::Scrim => Some(PartialBackground { scrim: v, ..none }),
            Self::GridCover | Self::ListRowHeight | Self::Opacity | Self::PanelOpacity | Self::PanelBlur => None,
        }
    }

    /// A step needs the background drawn again, not only composed again.
    fn redraws_stage(self) -> bool {
        matches!(self, Self::Dimming | Self::Blur | Self::Saturation)
    }
}

pub(super) struct LookSlider {
    field: LookField,
    state: Entity<SliderState>,
    seen: f32,
}

impl CollectionView {
    /// Keep the live preview independent of earlier writes coming back from the file watcher.
    pub(in crate::collection) fn list_row_height(&self) -> f32 {
        self.view_look.list_height_drag.unwrap_or_else(|| theme::appearance().list_row_height())
    }

    /// A slider that changes how the background is drawn is being dragged.
    pub(in crate::collection) fn stage_look_in_hand(&self) -> bool {
        matches!(self.view_look.held, Some(Held::Slider(f)) if f.redraws_stage())
    }

    /// A slider of the background or "Hold to compare" is held: reading the
    /// settings again would replace what it shows.
    pub(in crate::collection) fn background_in_hand(&self) -> bool {
        match self.view_look.held {
            Some(Held::Slider(f)) => f.background_patch(0.).is_some(),
            Some(Held::Compare) => true,
            Some(Held::Sections) | None => false,
        }
    }

    /// A slider between its name and its value.
    pub(super) fn slider_row(&mut self, field: LookField, label: &'static str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.look_slider(field, window, cx);
        let shown = match state.read(cx).value() {
            SliderValue::Single(v) => v,
            _ => self.look_value(field),
        };
        let row = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(28.))
            .text_size(px(14.5))
            .text_color(theme::text_primary())
            .child(div().w(px(128.)).flex_none().truncate().child(label))
            .child(div().flex_1().min_w_0().child(Slider::new(&state).bg(theme::accent()).text_color(theme::accent())))
            .child(div().w(px(46.)).flex_none().text_right().text_size(px(12.5)).text_color(theme::text_muted()).child(format!(
                "{}{}",
                shown.round(),
                field.unit()
            )));
        self.look_row(format!("look-{field:?}"), Some(Held::Slider(field)), row)
    }

    /// The value `field` has in use now.
    fn look_value(&self, field: LookField) -> f32 {
        let a = theme::appearance();
        match field {
            LookField::GridCover => self.ui.grid_cover_w,
            LookField::ListRowHeight => self.list_row_height(),
            LookField::Opacity => a.collection_opacity,
            LookField::Dimming => self.scrim.dim * 100.,
            LookField::Blur => self.blur_px,
            LookField::Saturation => self.saturation * 100.,
            LookField::Scrim => self.scrim.scrim * 100.,
            LookField::PanelOpacity => a.interface_opacity,
            LookField::PanelBlur => a.interface_blur,
        }
    }

    fn look_slider(&mut self, field: LookField, window: &mut Window, cx: &mut Context<Self>) -> Entity<SliderState> {
        let value = self.look_value(field);
        if let Some(s) = self.view_look.sliders.iter_mut().find(|s| s.field == field) {
            if (s.seen - value).abs() > 0.01 {
                s.seen = value;
                s.state.update(cx, |st, cx| st.set_value(value, window, cx));
            }
            return s.state.clone();
        }
        let (min, max, step) = field.range();
        // `max` first: `min` is clamped against the default max of 100.
        let state = cx.new(|_| SliderState::new().max(max).min(min).step(step).default_value(value));
        cx.subscribe(&state, move |this, _, ev: &SliderEvent, cx| {
            let (value, release) = match ev {
                SliderEvent::Change(v) => (v, false),
                SliderEvent::Release(v) => (v, true),
            };
            let SliderValue::Single(v) = *value else { return };
            this.slide_look(field, v, release, cx);
        })
        .detach();
        self.view_look.sliders.push(LookSlider { field, state: state.clone(), seen: value });
        state
    }

    fn slide_look(&mut self, field: LookField, v: f32, release: bool, cx: &mut Context<Self>) {
        self.view_look.held = (!release && field.seen_behind()).then_some(Held::Slider(field));
        match field {
            LookField::GridCover => self.ui.grid_cover_w = v,
            LookField::ListRowHeight => {
                self.view_look.list_height_drag = (!release).then_some(v);
                if release {
                    self.set_look(|a| a.list_row_height = Some(v), cx);
                }
            }
            LookField::Dimming => {
                self.scrim.dim = v / 100.;
                self.rolloff = heronite_images::backdrop_rolloff(self.scrim.dim);
            }
            LookField::Scrim => self.scrim.scrim = v / 100.,
            LookField::Blur => self.blur_px = v,
            LookField::Saturation => self.saturation = v / 100.,
            LookField::Opacity => self.apply_look(|a| a.collection_opacity = v, release, cx),
            LookField::PanelOpacity => self.apply_look(|a| a.interface_opacity = v, release, cx),
            LookField::PanelBlur => self.apply_look(|a| a.interface_blur = v, release, cx),
        }
        let now = self.look_value(field);
        if let Some(s) = self.view_look.sliders.iter_mut().find(|s| s.field == field) {
            s.seen = now;
        }
        if release {
            if field == LookField::GridCover {
                self.save_ui();
            }
            if let Some(patch) = field.background_patch(v) {
                self.save_background_patch(patch, cx);
            }
        }
        cx.notify();
    }
}
