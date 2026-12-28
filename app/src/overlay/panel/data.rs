use std::path::PathBuf;

use gpui_kit::*;
use heronite_data::journal::{self, GameJournal};
use heronite_data::models::{CompletionStatus, LocalMetaFile};
use heronite_data::{json_store, status, DataPaths};
use heronite_media::{list_screenshots, GameQuery, Screenshot, ThumbnailCache};
use heronite_overlay::audio::{self, AudioState};
use heronite_overlay::controller::{self, Battery};
use heronite_overlay::input::Controller;
use heronite_overlay::mangohud::WatchedHud;

use super::frame_gen::{FrameGen, Saving};
use super::OverlayPanel;
use crate::runtime::SessionInfo;

const SHOTS: usize = 12;

#[derive(Default)]
pub struct Data {
    pub total_minutes: Option<u64>,
    pub statuses: Vec<CompletionStatus>,
    /// The game's status id (resolved: never empty once loaded).
    pub status_id: Option<String>,
    pub shots: Vec<Screenshot>,
    /// Preview file of each capture, once made (`None` while it is made).
    pub thumbs: std::collections::HashMap<PathBuf, Option<PathBuf>>,
    pub thumb_cache: Option<ThumbnailCache>,
    /// `None` until read; `Some(None)` = no audio control.
    pub audio: Option<Option<AudioState>>,
    /// The controllers with a profile for this game: their identifier, the game's and whether it is paused.
    #[cfg(target_os = "linux")]
    pub profiles: std::collections::HashMap<usize, (String, String, bool)>,
    pub controllers: Vec<(Controller, Option<Battery>)>,
    /// The game's journal key and journal (`None` while read, or without the session's runner).
    pub journal: Option<(String, GameJournal)>,
    /// The game has a window and another one has the focus (`false` where the desktop cannot say: see `heronite_overlay::game_window`).
    pub game_away: bool,
    /// MangoHud's HUD in a game whose MangoHud config is the user's own (a Steam game's, say): shown and hidden through that file.
    pub watched_hud: Option<WatchedHud>,
    /// MAKO in the game (`None`: not found).
    pub frame_gen: Option<FrameGen>,
    pub frame_gen_saving: Saving,
}

struct Loaded {
    total_minutes: u64,
    statuses: Vec<CompletionStatus>,
    status_id: String,
    shots: Vec<Screenshot>,
    thumb_cache: ThumbnailCache,
    journal: Option<(String, GameJournal)>,
}

fn load(paths: &DataPaths, app_name: &str, info: Option<&SessionInfo>) -> Loaded {
    let total_minutes = heronite_data::playtime::get_playtime_minutes(paths, app_name);
    let statuses = status::load_statuses(paths).unwrap_or_else(|_| status::default_statuses());
    let meta = json_store::read::<LocalMetaFile>(&paths.local_meta()).unwrap_or_default();
    let stored = meta.games.get(app_name).and_then(|m| m.completion_status_id.clone());
    let status_id = status::display_status(stored.as_deref(), &statuses)
        .map(|s| s.id.clone())
        .unwrap_or_else(|| status::resolve_status_id(stored.as_deref(), &statuses));
    let settings = heronite_data::settings::load(paths).ok();
    let (folder, limit) =
        settings.map(|s| (s.screenshots.folder.clone(), s.screenshots.cache_limit_mb.get())).unwrap_or_else(|| (String::new(), 50.));
    let shots = match info {
        Some(info) if !folder.is_empty() => {
            let query = GameQuery { title: info.title.clone(), steam_app_id: info.steam_app_id.clone(), aliases: info.aliases.clone() };
            let mut items = list_screenshots(std::path::Path::new(&folder), &query).items;
            items.reverse();
            items.truncate(SHOTS);
            items
        }
        _ => Vec::new(),
    };
    let journal = info.map(|i| {
        let key = journal::collection_key(&i.runner, app_name);
        let j = journal::load(paths, &key);
        (key, j)
    });
    Loaded {
        total_minutes,
        statuses,
        status_id,
        shots,
        thumb_cache: ThumbnailCache::new(paths.screenshot_thumbnails_dir(), limit),
        journal,
    }
}

impl OverlayPanel {
    /// Starts every read; each lands in `data` and redraws.
    pub(super) fn load_all(&mut self, paths: DataPaths, cx: &mut Context<Self>) {
        self.load_audio(cx);
        self.load_batteries(cx);
        self.load_game_window(cx);
        self.load_watched_hud(cx);
        self.load_frame_gen(cx);
        // Play time, status and captures are the game's.
        let Some(game) = &self.game else { return };
        let app_name = game.game.app_name.clone();
        let info = game.info.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx.background_spawn(async move { load(&paths, &app_name, info.as_ref()) }).await;
            this.update(cx, |this, cx| {
                let d = &mut this.data;
                d.total_minutes = Some(loaded.total_minutes);
                d.statuses = loaded.statuses;
                d.status_id = Some(loaded.status_id);
                d.shots = loaded.shots;
                d.thumb_cache = Some(loaded.thumb_cache);
                d.journal = loaded.journal;
                this.load_thumbs(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the audio state again (after a change, or when the panel opens).
    pub(super) fn load_audio(&mut self, cx: &mut Context<Self>) {
        let pid = self.game.as_ref().and_then(|g| g.game.pid);
        let steam = self.steam_app_id();
        self.audio_epoch += 1;
        let epoch = self.audio_epoch;
        let writes = self.audio_writes.clone();
        cx.spawn(async move |this, cx| {
            if let Some(writes) = writes {
                writes.await;
            }
            let state = cx.background_spawn(async move { audio::read(pid, steam.as_deref()) }).await;
            this.update(cx, |this, cx| {
                if this.audio_epoch != epoch {
                    return;
                }
                this.data.audio = Some(state);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// MangoHud's HUD of a game Heronite did not set MangoHud up for (its own limiter file has it otherwise).
    fn load_watched_hud(&mut self, cx: &mut Context<Self>) {
        let Some(game) = self.game.as_ref().filter(|g| g.fps.is_none()) else { return };
        let Some(pid) = game.game.pid else { return };
        // A Steam game runs apart from the pid Steam names (see `find`).
        let steam_app_id = self.steam_app_id();
        cx.spawn(async move |this, cx| {
            let hud = cx.background_spawn(async move { heronite_overlay::mangohud::find(pid, steam_app_id.as_deref()) }).await;
            this.update(cx, |this, cx| {
                this.data.watched_hud = hud;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether the game lost the focus to another window ("Back to game").
    fn load_game_window(&mut self, cx: &mut Context<Self>) {
        // `HERONITE_DEBUG_OVERLAY_AWAY=1` shows the row for the debug game.
        if crate::env::flag("HERONITE_DEBUG_OVERLAY_AWAY") {
            self.data.game_away = true;
            return;
        }
        let Some(pid) = self.game.as_ref().and_then(|g| g.game.pid) else { return };
        cx.spawn(async move |this, cx| {
            let away = cx.background_spawn(async move { heronite_overlay::game_window::away(pid) }).await;
            this.update(cx, |this, cx| {
                this.data.game_away = away;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads every controller's battery, side by side (a receiver whose controller sleeps takes a couple of seconds to give up).
    pub(super) fn load_batteries(&mut self, cx: &mut Context<Self>) {
        let asked = self.controllers.clone();
        #[cfg(target_os = "linux")]
        let app = heronite_data::AppPaths::for_data(&self.paths);
        #[cfg(target_os = "linux")]
        let game = self.game.as_ref().and_then(|g| g.info.as_ref()).map(|i| format!("{}_{}", i.runner, i.app_name));
        let reads: Vec<_> = asked
            .iter()
            .cloned()
            .map(|c| {
                cx.background_spawn(async move {
                    let b = controller::battery(&c.id);
                    (c, b)
                })
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let read = futures::future::join_all(reads).await;
            #[cfg(target_os = "linux")]
            let (read, profiles) = cx
                .background_spawn(async move {
                    let mut list = read;
                    let mut profiles = std::collections::HashMap::new();
                    if let Ok(Some(service)) = heronite_input::inspect() {
                        let prefs = heronite_input::Settings::read(&app).unwrap_or_default();
                        for dev in &service.devices {
                            // Identical virtual names are not enough to attribute a battery or disconnect button.
                            if service.devices.iter().filter(|d| d.virtual_name == dev.virtual_name).count() != 1 {
                                continue;
                            }
                            let matches: Vec<_> =
                                list.iter().enumerate().filter(|(_, (c, _))| dev.matches_output(&c.name)).map(|(i, _)| i).collect();
                            let [i] = matches.as_slice() else { continue };
                            let (c, battery) = &mut list[*i];
                            if let Some(node) = dev.source.clone() {
                                *battery = controller::battery(&heronite_overlay::input::ControllerId::Evdev(node)).or(*battery);
                            }
                            c.bluetooth = dev.bluetooth.clone();
                            c.name = format!("{} → {}", prefs.name(dev), heronite_input::label(&dev.output));
                            if let Some(key) = &game {
                                if prefs.devices.get(&dev.id).is_some_and(|p| p.profiles.contains_key(key)) {
                                    profiles.insert(*i, (dev.id.clone(), key.clone(), heronite_input::paused(&dev.id, key)));
                                }
                            }
                        }
                    }
                    (list, profiles)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.controllers == asked {
                    this.data.controllers = read;
                    #[cfg(target_os = "linux")]
                    {
                        this.data.profiles = profiles;
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Makes the previews of the listed captures, newest first, then of the captures the journal's notes are about, one at a time.
    fn load_thumbs(&mut self, cx: &mut Context<Self>) {
        let Some(cache) = self.data.thumb_cache.clone() else { return };
        let mut paths: Vec<PathBuf> = self.data.shots.iter().map(|s| s.path.clone()).collect();
        if let Some((_, j)) = &self.data.journal {
            paths.extend(j.entries.iter().rev().filter_map(|e| e.shot.as_deref()).map(|s| self.shot_source(s)));
        }
        let mut seen = std::collections::HashSet::new();
        paths.retain(|p| !self.data.thumbs.contains_key(p) && seen.insert(p.clone()));
        for p in &paths {
            self.data.thumbs.insert(p.clone(), None);
        }
        cx.spawn(async move |this, cx| {
            for source in paths {
                let (c, src) = (cache.clone(), source.clone());
                let thumb = cx.background_spawn(async move { c.thumbnail_path(&src).ok() }).await;
                let alive = this
                    .update(cx, |this, cx| {
                        this.data.thumbs.insert(source, thumb);
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    /// The file of a capture a note names: the listed one with that name (a compressed `.png` is now a `.webp`), else the path as written.
    pub(super) fn shot_source(&self, stored: &str) -> PathBuf {
        self.data.shots.iter().find(|s| journal::is_shot(stored, &s.path)).map(|s| s.path.clone()).unwrap_or_else(|| PathBuf::from(stored))
    }

    pub(super) fn thumb(&self, path: &std::path::Path) -> Option<PathBuf> {
        self.data.thumbs.get(path).cloned().flatten()
    }
}
