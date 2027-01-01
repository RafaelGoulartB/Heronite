use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::SharedString;
use heronite_images::ImageRef;
use indexmap::IndexMap;

/// Read only a header on the loader thread. A warm thumbnail need not have
/// an original left on disk. Never fetch a second picture to measure it.
pub(super) fn original(source: &ImageRef, cache: &Path) -> Option<(u32, u32)> {
    let path = match source {
        ImageRef::Url(url) => heronite_images::cache_path(cache, url),
        _ => source.local_path()?,
    };
    heronite_metadata::picture_size::file_size(&path).filter(|&(w, h)| w > 0 && h > 0 && heronite_images::fits_source_pixels(w, h))
}

/// A decoder may rotate a picture. Check the header against the displayed
/// frame in either orientation, allowing one pixel for thumbnail rounding.
/// A mismatched header (e.g. a file replaced during the load) cannot win.
pub(super) fn displayed_size(original: Option<(u32, u32)>, fitted: (u32, u32)) -> (u32, u32) {
    let Some((w, h)) = original else { return fitted };
    let side = fitted.0.max(fitted.1);
    [(w, h), (h, w)]
        .into_iter()
        .find(|&(w, h)| {
            let (x, y) = heronite_images::geometry::fit_size(w, h, side, side);
            x.abs_diff(fitted.0) <= 1 && y.abs_diff(fitted.1) <= 1
        })
        .unwrap_or(fitted)
}

struct Front {
    texture: SharedString,
    source: Option<u64>,
    size: (u32, u32),
}

/// Geometry outlives the GPU texture. The texture id ties it to explicit
/// invalidations, while a resize still finds the proportions by game.
pub(crate) struct Fronts {
    pub(super) cache: Arc<PathBuf>,
    sizes: IndexMap<SharedString, Front>,
    pub revision: u64,
}

const LIMIT: usize = 32_768;

impl Fronts {
    pub(super) fn new(cache: PathBuf) -> Self {
        Self { cache: Arc::new(cache), sizes: IndexMap::new(), revision: 0 }
    }

    pub fn size(&self, game: &SharedString) -> Option<(u32, u32)> {
        self.sizes.get(game).map(|front| front.size)
    }

    /// A thumbnail can stand in for the same source, never another cover.
    pub(super) fn measured(&self, game: &SharedString, source: Option<u64>) -> Option<(u32, u32)> {
        self.sizes.get(game).filter(|front| front.source == source).map(|front| front.size)
    }

    /// Keep a known footprint while the primary retries at a new scale.
    /// Only drop it once all possible fronts have failed.
    pub fn missing(&mut self, game: &SharedString) {
        if self.sizes.swap_remove(game).is_some() {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(super) fn record(&mut self, game: SharedString, texture: SharedString, source: Option<u64>, size: (u32, u32)) {
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        if self.sizes.insert(game, Front { texture, source, size }).is_none_or(|old| old.size != size) {
            self.revision = self.revision.wrapping_add(1);
        }
        if self.sizes.len() > LIMIT {
            self.sizes.shift_remove_index(0);
        }
    }

    pub(super) fn invalidate(&mut self, hit: impl Fn(&SharedString) -> bool) {
        let len = self.sizes.len();
        self.sizes.retain(|_, front| !hit(&front.texture));
        if self.sizes.len() != len {
            self.revision = self.revision.wrapping_add(1);
        }
    }
}

#[test]
fn the_decoded_orientation_and_the_correct_source_determine_the_footprint() {
    let header = Some((500, 700));
    assert_eq!(displayed_size(header, (39, 55)), (500, 700));
    assert_eq!(displayed_size(header, (55, 39)), (700, 500));
    assert_eq!(displayed_size(header, (55, 55)), (55, 55));
    assert_eq!(displayed_size(None, (55, 39)), (55, 39));
}

#[test]
fn original_dimensions_have_a_bound_even_across_many_libraries() {
    let mut fronts = Fronts::new(PathBuf::new());
    for i in 0..=LIMIT {
        fronts.record(i.to_string().into(), format!("c:{i}:40x40:whole").into(), Some(1), (280, 200));
    }
    assert_eq!(fronts.sizes.len(), LIMIT);
    assert_eq!(fronts.size(&"0".into()), None);
    let newest = LIMIT.to_string().into();
    assert_eq!(fronts.measured(&newest, Some(1)), Some((280, 200)));
    assert_eq!(fronts.measured(&newest, Some(2)), None);
}
