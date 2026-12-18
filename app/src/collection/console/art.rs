use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::console_art::{logo_sources, LogoSource};
use heronite_data::CollectionGame;
use heronite_images::{ImageRef, Variant};

use super::super::CollectionView;
use crate::console::{kit, look};
use crate::images::logo_chain as to_chain;

/// Small logos in tiles and lists keep their plain artwork.
enum Slot {
    Badge,
    Title { display_width: f32 },
}

/// Request priority of a logo: above the covers around it, below the hero art.
const LOGO_PRIORITY: i32 = 150;

/// A game's logo chain and the library entry (`G`) it was built from.
struct Entry<G> {
    game: Arc<G>,
    chain: Vec<ImageRef>,
}

/// Logo sources found per game (filled lazily, dropped with console mode).
pub(crate) struct LogoCache<G = CollectionGame> {
    games: HashMap<SharedString, Entry<G>>,
    /// The home folder (looked up once); `Some(None)` = there is none.
    home: Option<Option<PathBuf>>,
}

impl<G> Default for LogoCache<G> {
    fn default() -> Self {
        Self { games: HashMap::new(), home: None }
    }
}

impl<G> LogoCache<G> {
    fn chain(&mut self, key: &SharedString, game: &Arc<G>, sources: impl FnOnce(Option<&Path>) -> Vec<LogoSource>) -> (&Entry<G>, bool) {
        if self.games.get(key).is_some_and(|e| Arc::ptr_eq(&e.game, game)) {
            return (&self.games[key], false);
        }
        let home = self.home.get_or_insert_with(dirs::home_dir).as_deref();
        let chain = to_chain(&sources(home));
        let old = self.games.insert(key.clone(), Entry { game: game.clone(), chain });
        let entry = &self.games[key];
        (entry, old.is_some_and(|o| o.chain != entry.chain))
    }
}

fn logo_id(key: &SharedString, pw: u32, ph: u32, ink: bool) -> SharedString {
    format!("l:{key}:{pw}x{ph}{}", if ink { ":ink" } else { "" }).into()
}

impl CollectionView {
    pub(super) fn console_logo(&mut self, key: &SharedString, w: f32, h: f32, on_art: bool, window: &Window) -> Option<ImageSource> {
        self.logo_for_slot(key, (w, h), on_art, Slot::Badge, window)
    }

    /// The prominent title on a game page, hero or full-screen game display.
    pub(super) fn console_title_logo(&mut self, key: &SharedString, w: f32, h: f32, on_art: bool, window: &Window) -> Option<ImageSource> {
        self.logo_for_slot(key, (w, h), on_art, Slot::Title { display_width: w }, window)
    }

    /// Some screens draw an existing fixed-size logo inside a narrower column.
    /// Fit the composite to that column while retaining the ordinary logo request.
    pub(super) fn console_title_logo_within(
        &mut self,
        key: &SharedString,
        size: (f32, f32),
        display_width: f32,
        on_art: bool,
        window: &Window,
    ) -> Option<ImageSource> {
        self.logo_for_slot(key, size, on_art, Slot::Title { display_width }, window)
    }

    fn logo_for_slot(&mut self, key: &SharedString, (w, h): (f32, f32), on_art: bool, slot: Slot, window: &Window) -> Option<ImageSource> {
        let game = self.lib.as_ref()?.get(key)?.clone();
        let shots = self.lib.as_ref().and_then(|l| Some(&l.settings.screenshots.folder).filter(|f| !f.is_empty())).map(PathBuf::from);
        let paths = &self.data_paths;
        let (entry, stale) = self.console.logos.chain(key, &game, |home| logo_sources(paths, shots.as_deref(), home, &game));
        if stale {
            self.images.invalidate(&[format!("l:{key}:")]);
        }
        let chain = &entry.chain;
        if chain.is_empty() {
            return None;
        }
        let px = kit::scale() * window.scale_factor();
        let (pw, ph) = ((w * px).round().max(1.) as u32, (h * px).round().max(1.) as u32);
        let ink = !on_art && kit::light();
        let id = logo_id(key, pw, ph, ink);
        let variant = Variant::Fit { ink: ink.then_some(look::INK_RGB) };
        let logo = self.images.get_or_request(&id, || chain.to_vec(), pw, ph, variant, LOGO_PRIORITY);
        let Slot::Title { display_width } = slot else { return logo.map(ImageSource::Render) };
        if !self.console.media.enabled() {
            return logo.map(ImageSource::Render);
        }
        if logo.is_none() && self.images.is_failed(&id) {
            self.images.clear_physical_game(key);
            return None;
        }
        // The resolved texture includes the user's chosen logo and theme ink.
        // Prefer the last compatible composite during revalidation; otherwise
        // show the plain logo while the physical art is pending.
        let composite = self
            .console
            .media
            .physical_media(&game, &self.game_extras, &self.lib.as_ref()?.settings.metadata, &mut self.images)
            .and_then(|(lookup, candidates)| {
                let display_width = (display_width * px).round().max(1.) as u32;
                let (media, allow_downloads) = candidates.as_ref().map_or((None, false), |(media, online)| (Some(media.as_ref()), *online));
                self.images.physical_logo(
                    key,
                    &lookup,
                    logo.as_ref(),
                    chain,
                    media,
                    ((pw, ph), (display_width.min(pw), ph)),
                    variant,
                    allow_downloads,
                )
            });
        composite.or(logo).map(ImageSource::Render)
    }
}
