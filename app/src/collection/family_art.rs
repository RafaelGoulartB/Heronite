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
        let (variant, suffix) = super::whole_cover::variant(whole);
        let id: SharedString = format!("{id}{suffix}").into();
        let chain = |chains: &crate::images::ArtChains| chains.family(family, key, cover_key);
        let art_chains = &self.art;
        let still = self.images.get_or_request(&id, || chain(art_chains), pw, ph, variant, priority);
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
