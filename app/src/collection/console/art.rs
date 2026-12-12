//! Art console mode uses beyond covers and the wide art: game logos.
//! Built only while console mode is on.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::console_art::{logo_sources, LogoSource};
use heronite_data::CollectionGame;
use heronite_images::Variant;

use super::super::CollectionView;
use crate::console::{kit, look};
use crate::images::LogoSources;

/// Small logos in tiles and lists keep their plain artwork.
enum Slot {
    Badge,
    Title { display_width: f32 },
}

/// Request priority of a logo: above the covers around it, below the hero art.
const LOGO_PRIORITY: i32 = 150;
/// Covers the visible titles and nearby tiles without retaining every game ever visited.
const MAX_LOGO_CHAINS: usize = 256;

/// A game's logo chain and the library entry (`G`) it was built from.
struct Entry<G> {
    game: Arc<G>,
    sources: LogoSources,
}

/// Logo sources found per game (filled lazily, dropped with console mode).
pub(crate) struct LogoCache<G = CollectionGame> {
    games: HashMap<SharedString, Entry<G>>,
    inserted: VecDeque<SharedString>,
    /// The home folder (looked up once); `Some(None)` = there is none.
    home: Option<Option<PathBuf>>,
}

impl<G> Default for LogoCache<G> {
    fn default() -> Self {
        Self { games: HashMap::new(), inserted: VecDeque::new(), home: None }
    }
}

impl<G> LogoCache<G> {
    /// The chain of `key`: built on the first request and again when the
    /// library replaced the game (its art may have changed). `sources` lists
    /// the game's places given the home folder. Dropping a chain never evicts
    /// a texture. A changed source list invalidates this game's live requests.
    fn chain(&mut self, key: &SharedString, game: &Arc<G>, sources: impl FnOnce(Option<&Path>) -> Vec<LogoSource>) -> (LogoSources, bool) {
        if let Some(entry) = self.games.get(key).filter(|entry| Arc::ptr_eq(&entry.game, game)) {
            return (entry.sources.clone(), false);
        }
        let home = self.home.get_or_insert_with(dirs::home_dir).as_deref();
        let sources = LogoSources::new(&sources(home));
        let previous = self.games.insert(key.clone(), Entry { game: game.clone(), sources: sources.clone() });
        let changed = match previous {
            Some(entry) => entry.sources.chain != sources.chain,
            None => {
                self.inserted.push_back(key.clone());
                if self.inserted.len() > MAX_LOGO_CHAINS {
                    let evicted = self.inserted.pop_front().expect("over capacity");
                    self.games.remove(&evicted);
                }
                false
            }
        };
        (sources, changed)
    }
}

impl CollectionView {
    /// The game's logo fitted inside `w`×`h` design px (transparent around
    /// it, never cropped nor enlarged); `None` while it loads or when the
    /// game has none (callers then show the name as text). The image keeps
    /// the logo's aspect ratio, so it is usually smaller than the box: draw
    /// it with `ObjectFit::Contain` in a box of that size, or let the `img`
    /// take its own size. `on_art`: it sits over a picture with its own dark
    /// gradient, so it keeps its light colours; else, on a light console
    /// theme, its white parts are inked dark (they would vanish).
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
        let (sources, stale) = self.console.logos.chain(key, &game, |home| logo_sources(paths, shots.as_deref(), home, &game));
        if stale {
            self.images.invalidate(&[format!("l:{key}:")]);
        }
        let chain = &sources.chain;
        if chain.is_empty() {
            return None;
        }
        let px = kit::scale() * window.scale_factor();
        let (pw, ph) = ((w * px).round().max(1.) as u32, (h * px).round().max(1.) as u32);
        let ink = (!on_art && kit::light()).then_some(look::INK_RGB);
        let id = sources.texture_id(key, pw, ph, ink);
        let variant = Variant::Fit { ink };
        let logo = self.images.get_or_request(&id, || chain.to_vec(), pw, ph, variant, LOGO_PRIORITY);
        if logo.is_none() && self.images.is_failed(&id) {
            if matches!(slot, Slot::Title { .. }) {
                self.images.clear_physical_game(key);
            }
            return None;
        }
        // The resolved texture includes the user's chosen logo and theme ink.
        // Prefer the last compatible composite during revalidation; otherwise
        // show the plain logo while the physical art is pending.
        let composite = match slot {
            Slot::Badge => None,
            Slot::Title { display_width } => self.physical_media(&game).and_then(|(lookup, candidates)| {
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
            }),
        };
        composite.or(logo).map(ImageSource::Render)
    }
}

#[cfg(test)]
mod tests {
    use super::{LogoCache, LogoSources};
    use crate::images::{logo_chain as to_chain, ImageStore};
    use futures::StreamExt;
    use gpui_kit::SharedString;
    use heronite_data::console_art::LogoSource;
    use heronite_images::ImageRef;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    /// Stands in for a library game: its logo sources are what the test says.
    fn sources(logo: &str) -> impl FnOnce(Option<&Path>) -> Vec<LogoSource> + '_ {
        move |home| {
            let mut s = vec![LogoSource::Url("https://x/mine.png".into()), LogoSource::Url(logo.into())];
            s.extend(home.map(|h| LogoSource::SteamCache(h.join("steam/570"))));
            s
        }
    }

    fn cache(home: Option<&str>) -> LogoCache<()> {
        LogoCache { home: Some(home.map(PathBuf::from)), ..Default::default() }
    }

    #[test]
    fn steam_cache_is_searched_by_the_loader() {
        let chain = to_chain(&[
            LogoSource::Url("https://x/a.png".into()),
            LogoSource::File("/tmp/b.png".into()),
            LogoSource::SteamCache("/s/appcache/librarycache/1".into()),
        ]);
        assert_eq!(
            chain,
            vec![
                ImageRef::Url("https://x/a.png".into()),
                ImageRef::File("/tmp/b.png".into()),
                ImageRef::Find { dir: "/s/appcache/librarycache/1".into(), name: "logo.png".into() },
            ]
        );
    }

    #[test]
    fn chain_is_built_once_and_rebuilt_when_the_game_changes() {
        let key: SharedString = "epic_Abc".into();
        let mut cache = cache(Some("/home/u"));

        let g = Arc::new(());
        let (cached, stale) = cache.chain(&key, &g, sources("https://x/store.png"));
        assert!(!stale, "the first build is not a change");
        assert_eq!(cached.chain[0], ImageRef::Url("https://x/mine.png".into()));
        assert_eq!(cached.chain[1], ImageRef::Url("https://x/store.png".into()));
        assert!(matches!(cached.chain[2], ImageRef::Find { .. }));

        // The same entry: reused, the sources are not even asked.
        let (cached, stale) = cache.chain(&key, &g, |_| panic!("built again"));
        assert_eq!((cached.chain.len(), stale), (3, false));

        // The library replaced the game with identical art: rebuilt, textures stay.
        assert!(!cache.chain(&key, &Arc::new(()), sources("https://x/store.png")).1);

        // New art: the textures made from the old chain are stale.
        let (cached, stale) = cache.chain(&key, &Arc::new(()), sources("https://x/other.png"));
        assert!(stale);
        assert_eq!(cached.chain[1], ImageRef::Url("https://x/other.png".into()));
    }

    #[test]
    fn browsing_a_large_library_bounds_cached_games_without_evicting_textures() {
        let mut cache = cache(None);
        let game = Arc::new(());
        for n in 0..50_000 {
            let key = SharedString::from(n.to_string());
            let (_, stale) = cache.chain(&key, &game, sources("https://x/logo.png"));
            assert!(!stale);
        }
        assert_eq!(cache.games.len(), super::MAX_LOGO_CHAINS);
        assert_eq!(cache.inserted.len(), super::MAX_LOGO_CHAINS);
    }

    #[test]
    fn a_game_without_logo_sources_has_an_empty_chain() {
        let key: SharedString = "epic_Abc".into();
        let mut cache = cache(None);
        assert!(cache.chain(&key, &Arc::new(()), |_| Vec::new()).0.chain.is_empty());
    }

    #[test]
    fn logo_ids_follow_the_size() {
        let key: SharedString = "epic_Abc".into();
        let sources = LogoSources::new(&[LogoSource::Url("https://x/1.png".into())]);
        let plain = sources.texture_id(&key, 400, 120, None);
        assert!(plain.starts_with("l:epic_Abc:") && plain.ends_with(":400x120"));
        assert_ne!(plain, sources.texture_id(&key, 800, 240, None));
    }

    #[test]
    fn logo_ids_follow_sources_and_ink() {
        let key: SharedString = "epic_Abc".into();
        let a = LogoSources::new(&[LogoSource::Url("https://x/1.png".into())]);
        let b = LogoSources::new(&[LogoSource::Url("https://x/2.png".into())]);
        let plain = a.texture_id(&key, 400, 120, None);
        let ink = a.texture_id(&key, 400, 120, Some([21, 25, 31]));
        assert_ne!(plain, b.texture_id(&key, 400, 120, None));
        assert_ne!(plain, ink);
        assert_ne!(ink, a.texture_id(&key, 400, 120, Some([40, 50, 60])));
    }

    #[test]
    fn plain_logos_stay_ready_after_257_different_games() {
        let dir = tempfile::tempdir().unwrap();
        let paths = heronite_data::DataPaths::at(dir.path());
        let (mut images, mut rx) = ImageStore::new(paths.images_cache_dir(), &heronite_data::AppPaths::for_data(&paths));
        let file = dir.path().join("small.png");
        image::RgbImage::new(8, 8).save(&file).unwrap();
        let game = Arc::new(());
        let mut cache = cache(None);
        let variant = heronite_images::Variant::Fit { ink: None };
        for n in 0..=super::MAX_LOGO_CHAINS {
            let key = SharedString::from(n.to_string());
            let (s, changed) = cache.chain(&key, &game, |_| vec![LogoSource::File(file.clone())]);
            assert!(!changed);
            let id = s.texture_id(&key, 8, 8, None);
            assert!(images.get_or_request(&id, || s.chain.to_vec(), 8, 8, variant, 1).is_none());
            images.on_loaded(futures::executor::block_on(rx.next()).unwrap());
        }
        let key = SharedString::from("0");
        assert!(!cache.games.contains_key(&key));
        let (s, changed) = cache.chain(&key, &game, |_| vec![LogoSource::File(file.clone())]);
        assert!(!changed);
        assert!(images.get_or_request(&s.texture_id(&key, 8, 8, None), || panic!("queued an extra load"), 8, 8, variant, 1).is_some());

        // The second game's old texture is also still resident. If its manual
        // logo changed while the chain was evicted, it must load the new one.
        let key = SharedString::from("1");
        assert!(!cache.games.contains_key(&key));
        let manual = dir.path().join("manual.png");
        image::RgbImage::new(6, 6).save(&manual).unwrap();
        let (s, _) = cache.chain(&key, &game, |_| vec![LogoSource::File(manual)]);
        assert!(images.get_or_request(&s.texture_id(&key, 8, 8, None), || s.chain.to_vec(), 8, 8, variant, 1).is_none());
        images.on_loaded(futures::executor::block_on(rx.next()).unwrap());
    }
}
