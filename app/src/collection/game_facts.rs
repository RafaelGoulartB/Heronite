use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::*;
use heronite_data::anticheat::{self, AntiCheatInfo};
use heronite_data::models::LocalGameSession;
use heronite_data::protondb::ProtonDbTier;
use heronite_data::timeline::{build_timeline, TimelineDay};
use heronite_data::{ratings, settings, CollectionGame, GroupBy, SortMode};
use heronite_emulation::ludusavi::{last_backup, LudusaviGame};
use heronite_metadata::{protondb, sources, Endpoints, Http};

use super::open_links::{game_folders, FolderKind};
use super::CollectionView;
use heronite_i18n::tr;

/// Days of the timeline shown before "Show more".
pub(super) const TIMELINE_DAYS: usize = 4;

/// The last Ludusavi backup of the focused game.
#[derive(Clone)]
pub(super) enum Backup {
    Off,
    /// On, but nothing backed up for this game yet.
    Never,
    At(SystemTime),
}

#[derive(Clone, Default)]
pub(super) struct Linux {
    pub native: bool,
    /// Steam id of a game rated by ProtonDB (its page opens on click).
    pub steam_app_id: Option<String>,
    /// ProtonDB tier, lowercase (`gold`, `borked`...).
    pub tier: Option<String>,
    pub anticheat: Option<AntiCheatInfo>,
}

impl Facts {
    /// The game the facts belong to.
    pub fn key(&self) -> Option<&SharedString> {
        self.key.as_ref()
    }

    pub fn is_for(&self, key: &SharedString) -> bool {
        self.key.as_ref() == Some(key)
    }

    pub fn forget(&mut self) {
        self.key = None;
    }
}

impl Linux {
    pub fn is_empty(&self) -> bool {
        !self.native && self.tier.is_none() && self.anticheat.is_none()
    }
}

#[derive(Default)]
pub(super) struct Facts {
    /// Game the facts below belong to (or are loading for).
    key: Option<SharedString>,
    pub backup: Option<Backup>,
    pub linux: Option<Linux>,
    pub dlc: Option<super::dlc::Dlc>,
    /// Folders that exist here (install, or emulator + ROM), for Details.
    pub folders: Vec<(FolderKind, PathBuf)>,
    pub folder_size: Option<(FolderKind, String)>,
    /// Bumped when the focus moves, which stops a running measure.
    pub size_generation: super::folder_size::SizeGeneration,
    /// The user's ratings by game key; `None` until `ratings.json` was read.
    ratings: Option<HashMap<String, u8>>,
    /// The newest read of them, and whether it is still running.
    ratings_load: u64,
    ratings_loading: bool,
    /// Given here and not in the file yet (`None`: cleared).
    unsaved_ratings: HashMap<String, Option<u8>>,
    ratings_saving: bool,
    /// The "Age rating" row is pointed at: its hide button shows.
    pub age_hovered: bool,
    /// The section whose title shows its chevron, and the title menu open.
    pub titles: super::focus::TitleState,
    pub status_open: bool,
    /// The other ways to install, under the Install button.
    pub install_menu_open: bool,
    pub launch_options: Vec<heronite_epic::launch_options::LaunchOption>,
    pub launch_current: Option<heronite_epic::launch_options::LaunchOption>,
    pub launch_menu_open: bool,
    /// Days of the timeline shown.
    pub timeline_days: usize,
    /// What "Related games" shows; back to the first group for each game.
    pub related: super::focus::RelatedUi,
    /// Chip rows of Details showing every value, by label.
    pub details_open: Vec<SharedString>,
    /// Day of the Timeline's activity bars under the pointer.
    pub timeline_hover: Option<chrono::NaiveDate>,
    /// Timeline of the focused game and what it was built from.
    timeline: Option<(String, Arc<Vec<TimelineDay>>)>,
}

impl Facts {
    /// Every rating, once loaded.
    pub fn ratings(&self) -> Option<&HashMap<String, u8>> {
        self.ratings.as_ref()
    }

    pub fn rating(&self, key: &str) -> Option<u8> {
        self.ratings.as_ref().and_then(|r| r.get(key).copied())
    }
}

fn set_or_remove(ratings: &mut HashMap<String, u8>, key: &str, rating: Option<u8>) {
    match rating {
        Some(r) => ratings.insert(key.to_owned(), r),
        None => ratings.remove(key),
    };
}

impl CollectionView {
    pub(super) fn sync_facts(&mut self, cx: &mut Context<Self>) {
        if self.facts.ratings.is_none() && self.facts.ratings_load == 0 {
            self.reload_ratings(cx);
        }

        self.sync_section_titles(cx);
        let target = self.selected.clone();
        if self.facts.key == target {
            return;
        }
        self.facts.key = target.clone();
        self.facts.backup = None;
        self.facts.linux = None;
        self.facts.dlc = None;
        self.facts.folders.clear();
        self.facts.folder_size = None;
        self.facts.size_generation.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.rating.leave();
        // `HERONITE_DEBUG_FOCUS_STATUS=1` opens the status selector (screenshots).
        self.facts.status_open = crate::env::value("HERONITE_DEBUG_FOCUS_STATUS").is_some();
        // `HERONITE_DEBUG_INSTALL_MENU=1`: the other ways to install.
        self.facts.install_menu_open = crate::env::value("HERONITE_DEBUG_INSTALL_MENU").is_some();
        // `HERONITE_DEBUG_LAUNCH_MENU=1`: the ways to start, under Play.
        self.facts.launch_menu_open = crate::env::value("HERONITE_DEBUG_LAUNCH_MENU").is_some();
        self.facts.launch_options.clear();
        self.facts.launch_current = None;
        self.facts.timeline_days = TIMELINE_DAYS;
        // `HERONITE_DEBUG_RELATED=<group>` opens "Related games" on that
        // group (0 = the first; screenshots).
        self.facts.related = super::focus::RelatedUi {
            tab: crate::env::value("HERONITE_DEBUG_RELATED").and_then(|v| v.parse().ok()).unwrap_or(0),
            ..Default::default()
        };
        self.facts.timeline_hover = None;
        self.facts.details_open.clear();
        // The sections are built again for the new game: no leave event comes.
        self.facts.titles = Default::default();
        let (Some(lib), Some(key)) = (self.lib.clone(), target) else { return };
        let Some(game) = lib.get(&key).cloned() else { return };
        self.load_dlc(key.clone(), true, cx);
        self.load_facts(key, game, cx);
    }

    fn load_facts(&mut self, key: SharedString, game: Arc<CollectionGame>, cx: &mut Context<Self>) {
        self.load_launch_options(key.clone(), game.clone(), cx);
        let paths = self.data_paths.clone();
        let cache = self.app_paths.cache.join("protondb");
        // A console game a store lists is not a PC one either: no ProtonDB.
        let emulated = game.launch_kind.as_deref() == Some("emulator") || super::organize::is_listed_system(&game);
        let emulator_id = LudusaviGame::emulator_of(game.meta.as_deref());
        let rom_path = LudusaviGame::rom_path_of(game.meta.as_deref());
        // The game's own Steam id, else the one the metadata found.
        let known_steam =
            [game.steam_app_id.as_deref(), game.metadata_steam_id()].into_iter().flatten().find(|s| !s.is_empty()).map(str::to_owned);
        let native = known_steam.is_none()
            && !emulated
            && (game.game.is_linux_native == Some(true)
                || game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("linux")));
        // Other stores: ProtonDB only knows Steam ids, so look it up by title.
        let by_title = known_steam.is_none() && !native && !emulated;
        // Off in Settings → Metadata: neither asked nor shown from the cache.
        let protondb_on = self.lib.as_ref().is_none_or(|lib| sources::is_on(&lib.settings.metadata, sources::ids::PROTONDB));
        let library_on = self.protondb_library_on();
        let measured = game.clone();
        cx.spawn(async move |this, cx| {
            let (local, net) = cx
                .background_spawn(async move {
                    let enabled = heronite_platform::supported(heronite_platform::Feature::SaveBackups)
                        && settings::load(&paths).map(|s| s.ludusavi.auto_backup_for(&game.runner, &game.app_name)).unwrap_or(false);
                    let backup = if !enabled {
                        Backup::Off
                    } else {
                        match last_backup(&paths, &game.title, known_steam.as_deref(), emulator_id.as_deref(), rom_path.as_deref()) {
                            Some(b) => Backup::At(b.at),
                            None => Backup::Never,
                        }
                    };
                    let folders = game_folders(&paths, &game);
                    let looked_up = (protondb_on && by_title).then(|| protondb::cached_steam_id_for_title(&cache, &game.title)).flatten();
                    let steam = known_steam.or_else(|| looked_up.clone().flatten());
                    let (tier, fresh) = steam
                        .as_deref()
                        .filter(|_| protondb_on)
                        .and_then(|id| {
                            if library_on {
                                if let Some((tier, fresh)) = protondb::cached_library_entry(&paths, id) {
                                    // A fresh 404 also rules out another request.
                                    return Some((tier.map(|t| t.as_str().to_owned()), fresh));
                                }
                            }
                            protondb::cached_tier(&cache, id).map(|(tier, fresh)| (Some(tier), fresh))
                        })
                        .unwrap_or_default();
                    // How the game runs on Linux (ProtonDB, anti-cheat): only
                    // said on Linux.
                    let linux = (!emulated && cfg!(target_os = "linux")).then(|| Linux {
                        native,
                        steam_app_id: steam.clone(),
                        tier,
                        anticheat: anticheat::lookup(&paths, steam.as_deref(), &game.title),
                    });
                    // Next, on the network: the title search, then a missing or stale tier.
                    let wanted = linux.is_some() && protondb_on;
                    let search = (wanted && by_title && looked_up.is_none()).then(|| game.title.clone());
                    let fetch = steam.filter(|_| wanted && !fresh);
                    ((backup, folders, linux), (paths, cache, search, fetch))
                })
                .await;
            let (backup, folders, linux) = local;
            let current = this
                .update(cx, |this, cx| {
                    if this.facts.key.as_ref() != Some(&key) {
                        return false;
                    }
                    this.facts.backup = Some(backup);
                    this.facts.folders = folders;
                    this.facts.linux = linux;
                    this.load_folder_size(key.clone(), measured, cx);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            let (paths, cache, search, fetch) = net;
            if !current || (search.is_none() && fetch.is_none()) {
                return;
            }
            let (id, tier, recorded) = cx
                .background_spawn(async move {
                    let http = Http::new(Endpoints::default());
                    let id = fetch.or_else(|| search.and_then(|title| protondb::steam_id_for_title(&cache, &http, &title)));
                    // A title search may have just revealed an id already rated by the library.
                    if library_on {
                        if let Some((tier, true)) = id.as_deref().and_then(|id| protondb::cached_library_entry(&paths, id)) {
                            return (id, tier.map(|t| t.as_str().to_owned()), false);
                        }
                    }
                    let tier = id.as_deref().and_then(|id| protondb::tier(&cache, &http, id));
                    // A network failure may return a stale tier. Never renew it in the library cache.
                    let rating = id.as_deref().zip(tier.as_deref().and_then(ProtonDbTier::parse));
                    let recorded = rating.is_some_and(|(id, tier)| {
                        if !library_on || !protondb::cached_tier(&cache, id).is_some_and(|(_, fresh)| fresh) {
                            return false;
                        }
                        protondb::record_tier(&paths, id, Some(tier));
                        true
                    });
                    (id, tier, recorded)
                })
                .await;
            this.update(cx, |this, cx| {
                if recorded {
                    this.reload_protondb(cx);
                }
                if this.facts.key.as_ref() == Some(&key) {
                    if let Some(l) = this.facts.linux.as_mut() {
                        l.steam_app_id = id;
                        l.tier = tier;
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads the ratings again: a sync, an import or an extension may have
    /// written them. A rating given meanwhile wins over the file.
    pub(super) fn reload_ratings(&mut self, cx: &mut Context<Self>) {
        self.facts.ratings_load += 1;
        self.facts.ratings_loading = true;
        let load = self.facts.ratings_load;
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let mut ratings = cx.background_spawn(async move { ratings::load(&paths) }).await;
            this.update(cx, |this, cx| {
                // A later load reads what this one may have missed.
                if this.facts.ratings_load != load {
                    return;
                }
                this.facts.ratings_loading = false;
                for (key, rating) in &this.facts.unsaved_ratings {
                    set_or_remove(&mut ratings, key, *rating);
                }
                let changed = this.facts.ratings.as_ref() != Some(&ratings);
                this.facts.ratings = Some(ratings);
                if changed {
                    this.ratings_changed();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The list again, when ratings order it, split it or decide a smart category.
    fn ratings_changed(&mut self) {
        let in_rules = self.smart_groups.groups.iter().any(|g| g.rule.uses(heronite_data::smart_groups::Field::Rating));
        if self.ui.sort == SortMode::Rating
            || self.ui.column_sort == Some(heronite_data::table::Column::NoRating)
            || self.ui.group_by == GroupBy::Rating
            || in_rules
        {
            self.refresh_groups();
        }
    }

    /// Rates a game (every copy of it while they are grouped); `None` clears its rating.
    pub(super) fn set_rating(&mut self, key: &str, rating: Option<u8>, cx: &mut Context<Self>) {
        let mut keys: Vec<String> = self.with_copies(key).iter().map(|g| g.key.clone()).collect();
        if keys.is_empty() {
            keys.push(key.to_string());
        }
        self.set_ratings(keys.into_iter().map(|k| (k, rating)).collect(), cx);
    }

    pub(super) fn set_ratings(&mut self, given: Vec<(String, Option<u8>)>, cx: &mut Context<Self>) {
        let map = self.facts.ratings.get_or_insert_with(HashMap::new);
        for (key, rating) in given {
            set_or_remove(map, &key, rating);
            self.facts.unsaved_ratings.insert(key, rating);
        }
        self.ratings_changed();
        self.save_ratings(cx);
        cx.notify();
    }

    /// Writes the ratings given, one write at a time so the last one given stays.
    fn save_ratings(&mut self, cx: &mut Context<Self>) {
        if self.facts.ratings_saving || self.facts.unsaved_ratings.is_empty() {
            return;
        }
        self.facts.ratings_saving = true;
        let batch = self.facts.unsaved_ratings.clone();
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let (res, batch) = cx
                .background_spawn(async move {
                    let res = ratings::set(&paths, batch.iter().map(|(k, r)| (k.as_str(), *r)));
                    (res, batch)
                })
                .await;
            this.update(cx, |this, cx| {
                this.facts.ratings_saving = false;
                this.facts.unsaved_ratings.retain(|key, rating| batch.get(key) != Some(rating));
                if let Err(err) = res {
                    this.show_toast(tr!("Could not save the rating: {err}", err = format!("{err:#}")), true, cx);
                }
                // The file may have been read before this write.
                if this.facts.ratings_loading {
                    this.reload_ratings(cx);
                }
                this.save_ratings(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn timeline_days(&mut self, key: &SharedString) -> Option<Arc<Vec<TimelineDay>>> {
        let lib = self.lib.clone()?;
        let game = lib.get(key)?;
        let sessions: &[LocalGameSession] = game.sessions.as_deref().map(Vec::as_slice).unwrap_or(&[]);
        let shots = if self.shots.game.as_ref() == Some(key) { self.shots.items.as_slice() } else { &[] };
        let sig = format!(
            "{key}:{}:{}:{}:{}",
            sessions.len(),
            sessions.first().map(|s| s.started_at.as_str()).unwrap_or(""),
            self.shots.epoch,
            shots.len()
        );
        if let Some((have, days)) = &self.facts.timeline {
            if *have == sig {
                return Some(days.clone());
            }
        }
        let taken: Vec<Option<f64>> = shots.iter().map(|s| s.taken_at).collect();
        let days = Arc::new(build_timeline(sessions, &taken, &chrono::Local));
        self.facts.timeline = Some((sig, days.clone()));
        Some(days)
    }
}
