//! Data of the focus panel's left column that the Library does not hold: the
//! the user's personal score and launcher rating (`local_library/ratings.json`), the last Ludusavi save
//! backup, the Linux facts (ProtonDB tier, anti-cheat) and the folders of
//! the Details panel with their size (`folder_size`). Everything is read
//! off the UI thread when the focused game changes; ProtonDB is fetched (and
//! cached for a week) only when the cache is missing or stale.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::*;
use heronite_data::anticheat::{self, AntiCheatInfo};
use heronite_data::models::LocalGameSession;
use heronite_data::timeline::{build_timeline, TimelineDay};
use heronite_data::{ratings, settings, CollectionGame};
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
    /// Ludusavi is off (the row is hidden).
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
    fn note_score_edit(&mut self, keys: &[String]) {
        self.score_revision += 1;
        for key in keys {
            self.score_edits.insert(key.clone(), self.score_revision);
        }
    }

    /// The game the facts belong to.
    pub fn key(&self) -> Option<&SharedString> {
        self.key.as_ref()
    }

    /// Reads the facts of the focused game again on the next render (after a
    /// setting they come from changed).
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
    /// Folders that exist here (install, or emulator + ROM), for Details.
    pub folders: Vec<(FolderKind, PathBuf)>,
    /// Size measured here (`folder_size`) and the folder row it goes under,
    /// for a game whose store gives none.
    pub folder_size: Option<(FolderKind, String)>,
    /// Bumped when the focus moves, which stops a running measure.
    pub size_generation: super::folder_size::SizeGeneration,
    /// Stars by game key; `None` until `ratings.json` was read.
    ratings: Option<HashMap<String, u8>>,
    /// Personal 10-point scores and the day each was set.
    my_scores: Option<HashMap<String, ratings::MyScore>>,
    scores_loaded: bool,
    scores_loading: bool,
    score_load_generation: u64,
    score_revision: u64,
    score_edits: HashMap<String, u64>,
    /// Score under the pointer (preview of a new personal score).
    pub rating_hover: Option<u8>,
    /// The chosen source tabs stay selected while moving between games.
    pub critic_review_source: Option<String>,
    pub player_review_source: Option<String>,
    /// The "Age rating" row is pointed at: its hide button shows.
    pub age_hovered: bool,
    /// The section whose title shows its chevron, and the title menu open.
    pub titles: super::focus::TitleState,
    pub status_open: bool,
    /// The other ways to install, under the Install button.
    pub install_menu_open: bool,
    /// An Epic game's other ways to start, the one Play uses, and their menu
    /// under the Play button's arrow.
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

    pub fn my_score(&self, key: &str) -> Option<ratings::MyScore> {
        self.my_scores.as_ref().and_then(|scores| scores.get(key).copied())
    }

    pub fn my_scores(&self) -> Option<&HashMap<String, ratings::MyScore>> {
        self.my_scores.as_ref()
    }
}

impl CollectionView {
    /// Personal scores can affect ordering, score bands, and smart groups.
    fn refresh_personal_score_groups(&mut self) {
        if self.ui.sort == heronite_data::SortMode::Rating
            || matches!(self.ui.group_by, heronite_data::GroupBy::MyScore | heronite_data::GroupBy::Category)
            || !self.ui.smart_groups.is_empty()
        {
            self.refresh_groups();
        }
    }

    /// Runs on every render: loads the ratings once and the facts of a newly
    /// focused game.
    pub(super) fn sync_facts(&mut self, cx: &mut Context<Self>) {
        if !self.facts.scores_loaded && !self.facts.scores_loading {
            self.reload_scores(cx);
        }

        let target = self.selected.clone();
        if self.facts.key == target {
            return;
        }
        self.facts.key = target.clone();
        self.facts.backup = None;
        self.facts.linux = None;
        self.facts.folders.clear();
        self.facts.folder_size = None;
        self.facts.size_generation.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.facts.rating_hover = None;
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
        self.load_facts(key, game, cx);
    }

    fn load_facts(&mut self, key: SharedString, game: Arc<CollectionGame>, cx: &mut Context<Self>) {
        self.load_launch_options(key.clone(), game.clone(), cx);
        let paths = self.data_paths.clone();
        let cache = self.app_paths.cache.join("protondb");
        let emulated = game.launch_kind.as_deref() == Some("emulator");
        let emulator_id = LudusaviGame::emulator_of(game.meta.as_deref());
        let rom_path = LudusaviGame::rom_path_of(game.meta.as_deref());
        // The game's own Steam id, else the one the metadata found.
        let known_steam = [game.steam_app_id.as_deref(), game.metadata.as_ref().and_then(|m| m.steam_app_id.as_deref())]
            .into_iter()
            .flatten()
            .find(|s| !s.is_empty())
            .map(str::to_owned);
        // Steam games are rated by ProtonDB (Heronite flags its `steam-uri`
        // entries as native because the Steam client is); the rest are native
        // when their install is a Linux build. Emulated games get no Linux row.
        let native = known_steam.is_none()
            && !emulated
            && (game.game.is_linux_native == Some(true)
                || game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("linux")));
        // Other stores: ProtonDB only knows Steam ids, so look it up by title.
        let by_title = known_steam.is_none() && !native && !emulated;
        // Off in Settings → Metadata: neither asked nor shown from the cache.
        let protondb_on = self.lib.as_ref().is_none_or(|lib| sources::is_on(&lib.settings.metadata, sources::ids::PROTONDB));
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
                    let cached = steam.as_deref().filter(|_| protondb_on).and_then(|id| protondb::cached_tier(&cache, id));
                    // How the game runs on Linux (ProtonDB, anti-cheat): only
                    // said on Linux.
                    let linux = (!emulated && cfg!(target_os = "linux")).then(|| Linux {
                        native,
                        steam_app_id: steam.clone(),
                        tier: cached.as_ref().map(|(t, _)| t.clone()),
                        anticheat: anticheat::lookup(&paths, steam.as_deref(), &game.title),
                    });
                    // Next, on the network: the title search, then a missing or stale tier.
                    let wanted = linux.is_some() && protondb_on;
                    let search = (wanted && by_title && looked_up.is_none()).then(|| game.title.clone());
                    let fetch = steam.filter(|_| wanted && !cached.as_ref().is_some_and(|(_, fresh)| *fresh));
                    ((backup, folders, linux), (cache, search, fetch))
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
            let (cache, search, fetch) = net;
            if !current || (search.is_none() && fetch.is_none()) {
                return;
            }
            let (id, tier) = cx
                .background_spawn(async move {
                    let http = Http::new(Endpoints::default());
                    let id = fetch.or_else(|| search.and_then(|title| protondb::steam_id_for_title(&cache, &http, &title)));
                    let tier = id.as_deref().and_then(|id| protondb::tier(&cache, &http, id));
                    (id, tier)
                })
                .await;
            this.update(cx, |this, cx| {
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

    /// Reads both score maps after a sync. A newer load supersedes an older
    /// one, and edits made while the read was in flight remain visible.
    pub(super) fn reload_scores(&mut self, cx: &mut Context<Self>) {
        self.facts.scores_loading = true;
        self.facts.score_load_generation += 1;
        let generation = self.facts.score_load_generation;
        let revision = if self.facts.scores_loaded { self.facts.score_revision } else { 0 };
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let (mut stars, mut scores) =
                cx.background_spawn(async move { (ratings::load(&paths), ratings::load_my_scores(&paths)) }).await;
            this.update(cx, |this, cx| {
                let facts = &mut this.facts;
                if facts.score_load_generation != generation {
                    return;
                }
                for (key, _) in facts.score_edits.iter().filter(|(_, rev)| **rev > revision) {
                    match facts.ratings.as_ref().and_then(|map| map.get(key)).copied() {
                        Some(value) => {
                            stars.insert(key.clone(), value);
                        }
                        None => {
                            stars.remove(key);
                        }
                    }
                    match facts.my_scores.as_ref().and_then(|map| map.get(key)).copied() {
                        Some(value) => {
                            scores.insert(key.clone(), value);
                        }
                        None => {
                            scores.remove(key);
                        }
                    }
                }
                facts.ratings = Some(stars);
                facts.my_scores = Some(scores);
                facts.scores_loaded = true;
                facts.scores_loading = false;
                facts.score_edits.clear();
                this.refresh_personal_score_groups();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Adds the ratings written since they were loaded: another launcher's
    /// import rates only games that had none, so a rating here stays. Before
    /// the first load there is nothing to do: it reads them all.
    pub(super) fn load_new_ratings(&mut self, cx: &mut Context<Self>) {
        if self.facts.ratings.is_none() {
            return;
        }
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let map = cx.background_spawn(async move { ratings::load(&paths) }).await;
            this.update(cx, |this, cx| {
                let Some(have) = this.facts.ratings.as_mut() else { return };
                let before = have.len();
                for (k, v) in map {
                    have.entry(k).or_insert(v);
                }
                if have.len() != before {
                    this.refresh_personal_score_groups();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Sets the focused game's personal 10-point score and records today's
    /// local date. The exact score also updates the compatible star sort.
    pub(super) fn set_my_score(&mut self, key: &str, score: u8, cx: &mut Context<Self>) {
        let score = ratings::MyScore { score: score.clamp(1, 10), scored_at: chrono::Local::now().date_naive() };
        let mut keys: Vec<String> = self.with_copies(key).iter().map(|g| g.key.clone()).collect();
        if keys.is_empty() {
            keys.push(key.to_string());
        }
        self.facts.note_score_edit(&keys);
        let scores = self.facts.my_scores.get_or_insert_with(HashMap::new);
        let stars = score.score.div_ceil(2);
        let old_ratings = self.facts.ratings.get_or_insert_with(HashMap::new);
        for k in &keys {
            scores.insert(k.clone(), score);
            old_ratings.insert(k.clone(), stars);
        }
        self.refresh_personal_score_groups();
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { keys.iter().try_for_each(|k| ratings::set_my_score(&paths, k, score)) }).await;
            if let Err(err) = res {
                this.update(cx, |this, cx| this.show_toast(tr!("Could not save the rating: {err}", err = format!("{err:#}")), true, cx))
                    .ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// Clears the focused game's personal score and compatible star value.
    pub(super) fn clear_my_score(&mut self, key: &str, cx: &mut Context<Self>) {
        let mut keys: Vec<String> = self.with_copies(key).iter().map(|g| g.key.clone()).collect();
        if keys.is_empty() {
            keys.push(key.to_string());
        }
        self.facts.note_score_edit(&keys);
        let scores = self.facts.my_scores.get_or_insert_with(HashMap::new);
        let old_ratings = self.facts.ratings.get_or_insert_with(HashMap::new);
        for k in &keys {
            scores.remove(k);
            old_ratings.remove(k);
        }
        self.facts.rating_hover = None;
        self.refresh_personal_score_groups();
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { keys.iter().try_for_each(|k| ratings::clear_my_score(&paths, k)) }).await;
            if let Err(err) = res {
                this.update(cx, |this, cx| this.show_toast(tr!("Could not save the rating: {err}", err = format!("{err:#}")), true, cx))
                    .ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// Clicking the selected value clears it; clicking another value sets it.
    pub(super) fn toggle_my_score(&mut self, key: &str, score: u8, cx: &mut Context<Self>) {
        let current = self.facts.my_score(key).map(|record| record.score).or_else(|| self.facts.rating(key).map(|stars| stars * 2));
        if current == Some(score) {
            self.clear_my_score(key, cx);
        } else {
            self.set_my_score(key, score, cx);
        }
    }

    /// Days of play and screenshots of `key`, newest first (cached until the
    /// sessions or the listed screenshots change).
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
