//! Reading a store library is independent of signing in and running its games.

mod remove;

use std::collections::{BTreeSet, HashMap, HashSet};

use gpui_kit::*;
use heronite_data::clients::Client;
use heronite_data::store_libraries::{self, Source};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_shortcuts::menu::Roots;

use super::downloads::{Store, LAUNCHER_IMPORT};
use super::session;
#[cfg(target_os = "linux")]
pub(super) use remove::remove_shortcuts;
pub(super) use remove::remove_sideload;
pub use remove::Removal;

#[derive(Default)]
pub struct State {
    pub saving: bool,
    pub removing: bool,
    pub result: Option<Result<Removal, String>>,
}

pub struct Libraries {
    paths: DataPaths,
    disabled: BTreeSet<String>,
    states: HashMap<Source, State>,
}

pub struct GamesRemoved;
impl EventEmitter<GamesRemoved> for Libraries {}

struct LibrariesGlobal(Entity<Libraries>);
impl Global for LibrariesGlobal {}

pub fn get(cx: &mut App) -> Entity<Libraries> {
    if let Some(g) = cx.try_global::<LibrariesGlobal>() {
        return g.0.clone();
    }
    let paths = DataPaths::detect();
    let disabled = store_libraries::disabled(&paths);
    let libraries = cx.new(|_| Libraries { paths, disabled, states: HashMap::new() });
    cx.set_global(LibrariesGlobal(libraries.clone()));
    libraries
}

pub fn enabled(source: Source, cx: &App) -> bool {
    let Some(g) = cx.try_global::<LibrariesGlobal>() else { return true };
    let libraries = g.0.read(cx);
    !libraries.disabled.contains(source.id()) && !libraries.state(source).saving
}

/// A removal cannot race a library writer, including a login that refreshes the store.
pub fn reading(source: Source, cx: &App) -> bool {
    match source {
        Source::Client(c) => super::clients_started(cx).is_some_and(|s| {
            let s = s.read(cx);
            s.state(c).syncing || s.state(c).busy() || (c == Client::Ea && s.ea.busy())
        }),
        Source::Xbox => super::xbox_library_started(cx).is_some_and(|s| {
            let s = s.read(cx);
            s.busy() || s.account.syncing
        }),
        _ => super::downloads_started(cx).is_some_and(|s| {
            let s = s.read(cx);
            if let Some(store) = Store::from_runner(source.runner()) {
                let st = s.store(store);
                st.refreshing
                    || st.logging_in
                    || (store == Store::Amazon && s.amazon_app_importing())
                    || (store == Store::Gog && s.gog_galaxy_importing())
                    || (store == Store::Itch && s.itch_scanning())
            } else {
                s.refreshing || s.logging_in || s.logging_out || s.busy_of(LAUNCHER_IMPORT).is_some()
            }
        }),
    }
}

impl Libraries {
    pub fn state(&self, source: Source) -> &State {
        const IDLE: State = State { saving: false, removing: false, result: None };
        self.states.get(&source).unwrap_or(&IDLE)
    }

    pub fn set_enabled(&mut self, source: Source, on: bool, cx: &mut Context<Self>) {
        self.change(source, on, None, cx);
    }

    pub fn remove_games(&mut self, source: Source, confirmed: usize, cx: &mut Context<Self>) {
        if !reading(source, cx) {
            self.change(source, false, Some(confirmed), cx);
        }
    }

    fn change(&mut self, source: Source, on: bool, confirmed: Option<usize>, cx: &mut Context<Self>) {
        let st = self.states.entry(source).or_default();
        if st.saving || st.removing {
            return;
        }
        *st = State { saving: true, removing: confirmed.is_some(), result: None };
        cx.notify();
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let save = paths.clone();
            let saved = cx.background_spawn(async move { source.set_enabled(&save, on) }).await;
            let proceed = this.update(cx, |this, cx| {
                let st = this.states.entry(source).or_default();
                st.saving = false;
                cx.notify();
                if let Err(e) = saved {
                    st.removing = false;
                    st.result = Some(Err(format!("{e:#}")));
                    return None;
                }
                if on {
                    this.disabled.remove(source.id());
                } else {
                    this.disabled.insert(source.id().into());
                }
                if confirmed.is_none() {
                    cx.defer(move |cx| refresh(source, on, cx));
                }
                confirmed
            });
            let Ok(Some(confirmed)) = proceed else { return };

            // Save the opt-out before touching any game. Check live sessions
            // and the download queue as late as possible, after listing entries.
            let list = paths.clone();
            let entries = cx.background_spawn(async move { source.added(&list) }).await;
            let result = match entries {
                Err(err) => Err(format!("{err:#}")),
                // A console sheet can stay open while a background sync adds games.
                Ok(entries) if entries.len() > confirmed => {
                    Err(tr!("The library changed. Check the game count and try again.").to_string())
                }
                Ok(entries) => {
                    let busy = cx.update(|cx| busy_games(&entries, cx));
                    match busy {
                        Some(busy) => {
                            cx.background_spawn(async move { remove::run(&paths, &Roots::detect(), source, entries, &busy) }).await
                        }
                        None => Err(tr!("Could not tell which games are running.").to_string()),
                    }
                }
            };
            this.update(cx, |this, cx| {
                let st = this.states.entry(source).or_default();
                st.removing = false;
                st.result = Some(result);
                cx.emit(GamesRemoved);
                cx.defer(move |cx| refresh(source, false, cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn busy_games(entries: &HashSet<String>, cx: &App) -> Option<HashSet<String>> {
    session::get(cx)?;
    let downloads = super::downloads_started(cx);
    let active = downloads
        .as_ref()
        .map(|d| {
            let d = d.read(cx);
            let mut names = d.active_app_names();
            names.extend(d.playing_app_names());
            names
        })
        .unwrap_or_default();
    Some(entries.iter().filter(|app| session::is_running(cx, app) || active.contains(*app)).cloned().collect())
}

/// Refresh the cached counts after removal, or read the library again when enabled.
fn refresh(source: Source, on: bool, cx: &mut App) {
    match source {
        Source::Client(c) => super::clients(cx).update(cx, |s, cx| s.reading_changed(c, on, cx)),
        Source::Xbox => super::xbox_library(cx).update(cx, |s, cx| s.reading_changed(on, cx)),
        _ => super::downloads(cx).update(cx, |s, cx| {
            if let Some(store) = Store::from_runner(source.runner()) {
                if on {
                    if store == Store::Itch {
                        s.itch_scan_folder(true, cx);
                    }
                    s.store_refresh(store, true, false, cx);
                } else {
                    s.store_reload_local(store, cx);
                }
            } else if !on {
                s.epic_reload_local(cx);
            } else if s.account().logged_in {
                s.refresh_library(cx);
            }
        }),
    }
}
