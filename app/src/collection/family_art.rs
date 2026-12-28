use gpui_kit::*;
use heronite_data::art::{self, CoverOrigin};
use heronite_data::cover_family::CoverFamily;

use super::CollectionView;

/// A view's picture of a family.
pub(super) struct FamilyPick {
    pub src: Option<ImageSource>,
    pub origin: CoverOrigin,
    /// Every picture of the chain failed to load.
    pub failed: bool,
}

impl CollectionView {
    /// The picture of `family` for the game `key` at `pw`×`ph` physical px.
    pub(super) fn family_art(
        &mut self,
        key: &SharedString,
        cover_key: &SharedString,
        family: CoverFamily,
        (pw, ph): (u32, u32),
        priority: i32,
        background: &str,
        whole: bool,
    ) -> FamilyPick {
        let has_own = self.art.has_family_own(family, cover_key);
        let has_stage = family == CoverFamily::Wide && self.art.has_stage(key);
        let origin = art::family_origin(family, has_own, has_stage);
        let id = match (origin, family) {
            (CoverOrigin::Own, CoverFamily::Square) => format!("q:{cover_key}:{pw}x{ph}"),
            (CoverOrigin::Own, CoverFamily::Wide) => format!("w:{cover_key}:{pw}x{ph}"),
            (CoverOrigin::Background, _) => format!("{background}:{key}:{pw}x{ph}"),
            _ => format!("c:{cover_key}:{pw}x{ph}"),
        };
        self.family_image(id, origin, (pw, ph), priority, whole, None, |chains| chains.family(family, key, cover_key))
    }

    /// The normal card cover, at its own aspect, even on a Landscape theme.
    /// Only try dedicated family fronts if the normal chain is exhausted.
    /// A wide family's usual fallback can be the background, so never share
    /// that chain or its texture with this last resort.
    pub(super) fn compact_front(&mut self, key: &SharedString, side: u32, priority: i32) -> FamilyPick {
        let id = format!("c:{key}:{side}x{side}");
        let size = (side, side);
        let front = self.family_image(id, CoverOrigin::Own, size, priority, true, Some(key), |art| art.cover(key));
        if !front.failed {
            return front;
        }
        let id = format!("c:{key}:{side}x{side}:families");
        let fallback = self.family_image(id, CoverOrigin::Own, size, priority, true, Some(key), |art| {
            let mut fronts = art.family_own(CoverFamily::Square, key);
            for picture in art.family_own(CoverFamily::Wide, key) {
                if !fronts.contains(&picture) {
                    fronts.push(picture);
                }
            }
            fronts
        });
        if fallback.failed {
            self.images.fronts.missing(key);
        }
        fallback
    }

    fn family_image(
        &mut self,
        id: String,
        origin: CoverOrigin,
        (pw, ph): (u32, u32),
        priority: i32,
        whole: bool,
        measure: Option<&SharedString>,
        chain: impl Fn(&crate::images::ArtChains) -> Vec<heronite_images::ImageRef>,
    ) -> FamilyPick {
        let (variant, suffix) = super::whole_cover::variant(whole);
        let id: SharedString = format!("{id}{suffix}").into();
        let art_chains = &self.art;
        let still = self.images.request(&id, || chain(art_chains), pw, ph, variant, priority, measure);
        let src = match still {
            // A background standing in for a cover stays still.
            still if origin == CoverOrigin::Background => still,
            still => self.live_cover(&id, still, chain),
        }
        .map(ImageSource::Render);
        let failed = src.is_none() && self.images.is_failed(&id);
        FamilyPick { src, origin, failed }
    }
}
