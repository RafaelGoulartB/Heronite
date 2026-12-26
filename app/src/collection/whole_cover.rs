use gpui_kit::*;
use heronite_data::cover_family::CoverFamily;
use heronite_images::Variant;
use heronite_metadata::picture_size::family_of;

use crate::theme;

/// Appended to a cover texture's id when it holds the whole picture.
pub(super) const ID_SUFFIX: &str = ":whole";

/// "Whole cover" is picked in Settings → Appearance.
pub(super) fn on() -> bool {
    theme::appearance().whole_covers()
}

/// The texture variant and id suffix of a cover drawn whole (`whole`) or cropped.
pub(super) fn variant(whole: bool) -> (Variant, &'static str) {
    if whole {
        (Variant::Fit { ink: None }, ID_SUFFIX)
    } else {
        (Variant::Cover, "")
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shelf {
    w: f32,
    h: f32,
    /// Tall, square, wide; `None` while the row has no loaded picture of it.
    heights: [Option<f32>; 3],
}

impl Shelf {
    /// The shelf of a row of covers of `w`×`h` places.
    pub fn of<'a>(pictures: impl IntoIterator<Item = Option<&'a ImageSource>>, w: f32, h: f32) -> Self {
        Self::of_sizes(pictures.into_iter().filter_map(size_of), w, h)
    }

    fn of_sizes(sizes: impl IntoIterator<Item = (u32, u32)>, w: f32, h: f32) -> Self {
        let mut heights = [None; 3];
        for (iw, ih) in sizes {
            let slot: &mut Option<f32> = &mut heights[family_ix(iw, ih)];
            let fit = fit_height((iw, ih), w, h);
            *slot = Some(slot.map_or(fit, |s: f32| s.min(fit)));
        }
        Self { w, h, heights }
    }

    pub fn cover_box(&self, src: Option<&ImageSource>) -> (f32, f32) {
        size_of(src).map_or((self.w, self.h), |size| self.box_of(size))
    }

    fn box_of(&self, (iw, ih): (u32, u32)) -> (f32, f32) {
        let shape = iw as f32 / ih as f32;
        let height = self.heights[family_ix(iw, ih)].unwrap_or_else(|| fit_height((iw, ih), self.w, self.h));
        // The shelf's height lets the row's widest picture fit; a picture
        // missing from it (not loaded when the shelf was made) still fits.
        if shape * height <= self.w + 0.01 {
            (shape * height, height)
        } else {
            (self.w, self.w / shape)
        }
    }
}

/// The box of `src` alone in a place of `w`×`h`: as large as it fits.
pub(super) fn whole_box(src: Option<&ImageSource>, w: f32, h: f32) -> (f32, f32) {
    Shelf::of([src], w, h).cover_box(src)
}

/// A decoded picture's size, px.
pub(super) fn size_of(src: Option<&ImageSource>) -> Option<(u32, u32)> {
    match src {
        Some(ImageSource::Render(img)) => {
            let s = img.size(0);
            (s.width.0 > 0 && s.height.0 > 0).then_some((s.width.0 as u32, s.height.0 as u32))
        }
        _ => None,
    }
}

fn family_ix(iw: u32, ih: u32) -> usize {
    match family_of(iw, ih) {
        CoverFamily::Tall => 0,
        CoverFamily::Square => 1,
        CoverFamily::Wide => 2,
    }
}

/// The height of a picture of `iw`×`ih` px as large as it fits in `w`×`h`.
fn fit_height((iw, ih): (u32, u32), w: f32, h: f32) -> f32 {
    h.min(w * ih as f32 / iw as f32)
}
