use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::hltb::WikiCache;
use heronite_data::protondb::ProtonDbRatings;
use heronite_data::settings::EffectiveSettings;
use heronite_data::{DataPaths, GroupBy, Library, SortMode};
use heronite_i18n::tr;

use super::{stage, CollectionView};
use crate::images::ArtChains;

/// Everything loaded from disk off the UI thread.
struct Loaded {
    lib: Library,
    wiki: WikiCache,
    categories: heronite_data::categories::Categories,
    smart_groups: heronite_data::smart_groups::SmartGroups,
    extras: heronite_data::organize::GameExtras,
    actions: HashMap<String, Vec<heronite_data::game_actions::Action>>,
    ask_on_play: std::collections::HashSet<String>,
    play_setups: HashMap<String, heronite_data::game_actions::PlaySetup>,
}

fn load_all(data_paths: &DataPaths, cache: &std::path::Path, include_hidden: bool) -> anyhow::Result<Loaded> {
    let t = Instant::now();
    let mut lib = Library::load_with(data_paths, include_hidden)?;
    let wiki = WikiCache::load(data_paths);
    let categories = heronite_data::categories::Categories::load(data_paths);
    let smart_groups = heronite_data::smart_groups::SmartGroups::load(data_paths);
    let extras = super::organize::game_extras(&lib, data_paths, cache);
    // An edited emulator profile can override the system recorded at import.
    lib.copies.versions.retain(|keys| {
        let system = |key: &String| extras.system_ids.get(key).zip(extras.systems.get(key));
        let Some(first) = keys.first().and_then(system) else { return false };
        keys.iter().all(|k| system(k) == Some(first))
    });
    let actions = heronite_data::game_actions::load(data_paths);
    let ask_on_play = heronite_data::game_actions::load_ask_on_play(data_paths);
    let play_setups = heronite_data::game_actions::load_play(data_paths);
    log::info!("library: {} games loaded in {:?}", lib.games.len(), t.elapsed());
    Ok(Loaded { lib, wiki, categories, smart_groups, extras, actions, ask_on_play, play_setups })
}

struct Preload {
    root: std::path::PathBuf,
    include_hidden: bool,
    task: Task<anyhow::Result<Loaded>>,
}

thread_local! {
    static PRELOAD: std::cell::RefCell<Option<Preload>> = const { std::cell::RefCell::new(None) };
}

pub fn preload_library(cx: &App) {
    let data_paths = DataPaths::detect();
    let app_paths = heronite_data::AppPaths::for_data(&data_paths);
    let saved = heronite_data::ui_state::UiState::load(&app_paths).show_hidden;
    let include_hidden = crate::services::hidden_lock::shown(saved, &app_paths);
    let (paths, cache) = (data_paths.clone(), app_paths.cache);
    let task = cx.background_spawn(async move {
        if let Err(e) = heronite_steam::library::migrate_store_copies(&paths) {
            log::warn!("restoring Steam copies from the library cache: {e:#}");
        }
        load_all(&paths, &cache, include_hidden)
    });
    PRELOAD.with(|p| *p.borrow_mut() = Some(Preload { root: data_paths.root, include_hidden, task }));
}

pub fn discard_preload() {
    PRELOAD.with(|p| p.borrow_mut().take());
}

/// The preload, when it was made for these paths and this filter.
fn take_preload(data_paths: &DataPaths, include_hidden: bool) -> Option<Task<anyhow::Result<Loaded>>> {
    let p = PRELOAD.with(|p| p.borrow_mut().take())?;
    (p.root == data_paths.root && p.include_hidden == include_hidden).then_some(p.task)
}

impl CollectionView {
    pub(super) fn spawn_load(&self, cx: &mut Context<Self>) {
        let data_paths = self.data_paths.clone();
        let cache = self.app_paths.cache.clone();
        let include_hidden = self.ui.show_hidden;
        let preloaded = if self.lib.is_none() { take_preload(&data_paths, include_hidden) } else { None };
        cx.spawn(async move |this, cx| {
            let loaded = match preloaded {
                Some(task) => task.await,
                None => cx.background_spawn(async move { load_all(&data_paths, &cache, include_hidden) }).await,
            };
            this.update(cx, |this, cx| {
                this.refreshing = false;
                match loaded {
                    Ok(l) => {
                        this.welcome.load_error = None;
                        this.apply_loaded(l, cx);
                        this.nav_library_loaded(cx);
                        if std::mem::take(&mut this.reload_again) {
                            this.reload(cx);
                        }
                    }
                    Err(err) => {
                        log::error!("loading library: {err:#}");
                        if this.lib.is_some() {
                            this.show_toast(tr!("Could not reload the library: {err}", err = format!("{err:#}")), true, cx);
                        } else {
                            this.welcome.load_error = Some(format!("{err:#}"));
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.forget_meta_counts(cx);
        self.reload_ratings(cx);
        if self.refreshing {
            // The running load may have read the files before this change.
            self.reload_again = true;
            return;
        }
        self.refreshing = true;
        self.images.clear_failed();
        self.spawn_load(cx);
        cx.notify();
    }

    pub(super) fn protondb_library_on(&self) -> bool {
        self.lib.as_ref().is_some_and(|lib| heronite_data::source_prefs::protondb_library_on(&lib.settings.metadata))
    }

    pub(super) fn reload_protondb(&mut self, cx: &mut Context<Self>) {
        let ratings = ProtonDbRatings::load(&self.data_paths, self.protondb_library_on());
        if self.game_extras.protondb != ratings {
            Arc::make_mut(&mut self.game_extras).protondb = ratings;
            self.refresh_groups();
            cx.notify();
        }
    }

    /// Drop inactive controls from the current view, leaving saved presets intact.
    pub(super) fn prune_protondb_view(&mut self) -> bool {
        if self.protondb_library_on() {
            return false;
        }
        let mut changed = !self.ui.protondb.is_empty();
        self.ui.protondb.clear();
        if self.ui.sort == SortMode::ProtonDb {
            self.ui.sort = SortMode::Title;
            changed = true;
        }
        if self.ui.group_by == GroupBy::ProtonDb {
            self.ui.group_by = GroupBy::Status;
            changed = true;
        }
        changed
    }

    fn use_background(&mut self, bg: &heronite_data::models::BackgroundSettings) {
        self.scrim = stage::Scrim { dim: bg.dimming.get() as f32 / 100., scrim: bg.scrim.get() as f32 / 100. };
        self.blur_px = bg.blur.get() as f32;
        self.saturation = bg.saturation.get() as f32 / 100.;
        self.rolloff = heronite_images::backdrop_rolloff(self.scrim.dim);
        self.stage_enabled = bg.enabled;
    }

    /// Settings saved another look of the background.
    pub(super) fn background_changed(&mut self, saved: &EffectiveSettings) {
        self.use_background(&saved.background);
        self.settings_saved(Ok(saved.clone()));
        // The running load may have read the settings before this change.
        self.reload_again |= self.refreshing;
    }

    fn apply_loaded(&mut self, l: Loaded, cx: &mut Context<Self>) {
        let first = self.lib.is_none();
        let s = &l.lib.settings;
        self.use_background(&s.background);
        self.grey_uninstalled = s.grey_uninstalled_games && !s.all_tiles_in_color;
        self.set_card_shape(s.cover_aspect);
        // Textures are keyed by game, not by image: a game whose art changed
        // (custom cover/background, metadata) must load it again. The chains
        // are computed on demand, so the old library cannot tell what a
        // texture was loaded from (a reset custom cover's file is already
        // gone): each texture compares at its next request instead.
        let lib = Arc::new(l.lib);
        self.images.recheck_sources();
        self.art = ArtChains::new(lib.clone());
        self.wiki = Arc::new(l.wiki);
        self.categories = l.categories;
        self.smart_groups = l.smart_groups;
        // A store can correct the selected game's system without changing
        // its key. Drop cached PC facts such as "Native" on Linux.
        if let Some(key) = self.facts.key() {
            let key: &str = key;
            if self.game_extras.system_ids.get(key) != l.extras.system_ids.get(key) {
                self.facts.forget();
            }
        }
        self.game_extras = Arc::new(l.extras);
        self.user_actions = l.actions;
        self.ask_on_play = l.ask_on_play;
        self.play_setups = l.play_setups;
        if !crate::console::active() {
            self.console.clear_sources();
        }
        if let Some(before) = self.lib.clone() {
            self.forget_removed_fields(&before.custom_fields, &lib.custom_fields);
        }
        self.prune_category_filter();
        self.prune_smart_group_filter();
        if self.groups_need_updates() {
            self.update_apps = crate::services::downloads(cx).read(cx).update_apps();
        }
        if !first {
            self.refresh_launch_options(cx);
        }
        // The first games of a new setup (Steam import) get a selection too.
        let before = self.lib.as_ref().map_or(0, |lib| lib.games.len());
        let was_empty = before == 0;
        // Sunshine's list follows the installed games (when that is on).
        crate::services::sunshine::library_loaded(&lib, cx);
        self.lib = Some(lib);
        if self.prune_protondb_view() {
            self.save_ui();
        }
        self.settings_loaded();
        self.disk_seen = None;
        self.store_media_reloaded();
        self.ext_library_loaded(cx);
        self.relist_home_shots(cx);
        if first {
            let notice = crate::services::upkeep::take_restore_notice().or_else(crate::system::interface_gpu::take_notice);
            if let Some((text, error)) = notice {
                self.show_toast(text, error, cx);
            }
        }
        if let Some(lib) = self.lib.clone() {
            self.prune_status_filter(&lib);
            self.seed_default_views(&lib);
        }
        if self.lib.as_ref().is_some_and(|lib| lib.games.is_empty()) {
            self.start_welcome_watch(cx);
        }
        // New games (a Steam import, an added game, a ROM scan) get their
        // metadata now; the first load leaves it to the idle fill.
        if !first && self.lib.as_ref().is_some_and(|lib| lib.games.len() > before) {
            self.fill_metadata_now(cx);
        }
        self.refresh_groups();
        self.prune_selection(cx);
        // A menu on a game that is gone draws nothing but would keep the keys.
        let lib = self.lib.clone();
        if self
            .context_menu
            .as_ref()
            .is_some_and(|m| lib.as_ref().is_none_or(|l| l.get(&m.key).is_none()) || (m.batch && !self.sel.active()))
        {
            self.context_menu = None;
        }
        let debug_select = first.then(|| crate::env::value("HERONITE_DEBUG_SELECT")).flatten();
        // `HERONITE_DEBUG_SELECT` shows its game (captures need it in sight).
        let reveal = debug_select.is_some();
        // Settings → Appearance → "Open with the last game selected" off: the
        // Collection opens with none, on the Home's picture.
        let with_game = crate::theme::appearance().open_with_game || reveal;
        let focused = if first {
            debug_select.or_else(|| with_game.then(|| self.ui.focused_game.clone()).flatten())
        } else {
            self.selected.as_ref().map(|s| s.to_string())
        };
        // The remembered game, else (first start, a removed game) the first
        // card, so the panel on the right is never empty when there are games.
        let exists = |k: &String| self.lib.as_ref().is_some_and(|lib| lib.get(k).is_some());
        let focused = focused.filter(exists).or_else(|| {
            ((first && with_game) || (!first && was_empty))
                .then(|| self.groups.iter().flat_map(|g| g.cards.iter()).next().map(|c| c.key.to_string()))
                .flatten()
        });
        // The list opens at its top (#195): the remembered game stays
        // selected, and the first move from it scrolls it back into sight.
        if let Some(key) = focused {
            self.select(key.into(), false);
            if reveal {
                self.reveal_selected();
            }
        }
        if !crate::env::flag("HERONITE_DISABLE_IDLE_JOBS") {
            self.scan_install_health(false, cx);
        }
        if first {
            log::info!("library on screen after {:?}", self.started.elapsed());
            self.apply_debug_env(cx);
            self.maybe_open_onboarding(cx);
        } else if was_empty {
            self.maybe_open_onboarding(cx);
        }
        crate::trim_heap_later();
    }
}
