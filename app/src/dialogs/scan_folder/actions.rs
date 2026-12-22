use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::game_actions::{self, Action, ActionKind};
use heronite_data::sideload::{self, SideloadPlatform, SideloadSpec};
use heronite_data::{game_config, scan_hidden, DataPaths, Library};
use heronite_i18n::tr;
use serde_json::Value;

use super::scan::{self, FoundGame, Kind, KnownGames};
use super::{text_of, ScanFolderDialog};
use crate::dialogs::add_game::{clean_title, default_wine, install_folder, suggested_prefix};
use crate::dialogs::settings_panel::logic::{wine_of, wine_to_value};
use crate::dialogs::DialogEvent;

impl ScanFolderDialog {
    pub(super) fn clear_results(&mut self) {
        self.scan = None;
        self.reset_rows();
        self.scanned.clear();
        self.renaming = None;
        self.programs_open = None;
        self.error.clear();
    }

    /// Searches the folder in the field, up to [`scan::MAX_ENTRIES`].
    pub(super) fn scan(&mut self, cx: &mut Context<Self>) {
        self.start_scan(Some(scan::MAX_ENTRIES), cx);
    }

    /// Searches the whole folder, however big.
    pub(super) fn scan_all(&mut self, cx: &mut Context<Self>) {
        self.start_scan(None, cx);
    }

    /// Any scan running stops: this one replaces it.
    fn start_scan(&mut self, max_entries: Option<usize>, cx: &mut Context<Self>) {
        let dir = text_of(&self.directory, cx);
        self.stop_scan();
        self.clear_results();
        if dir.is_empty() || self.importing {
            cx.notify();
            return;
        }
        if !Path::new(&dir).is_dir() {
            self.error = tr!("This folder does not exist.").into();
            cx.notify();
            return;
        }
        let generation = self.generation;
        self.scanning = true;
        let (lib, paths, stop) = (self.ctx.lib.clone(), self.ctx.data_paths.clone(), self.stop.clone());
        let root = dir.clone();
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { find_games(Path::new(&root), &lib, &paths, max_entries, &stop) }).await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.scanning = false;
                this.scanned = dir;
                this.scan = Some(found);
                this.reset_rows();
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Ends the scan running, if any, and drops what it finds.
    pub(super) fn stop_scan(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::new(AtomicBool::new(false));
        self.generation += 1;
        self.scanning = false;
    }

    /// Screenshots: the hidden window does not repaint late results.
    pub(super) fn scan_now(&mut self, dir: &str, max_entries: Option<usize>) {
        self.pending_dir = Some(dir.to_string());
        self.scanned = dir.to_string();
        self.scan = Some(find_games(Path::new(dir), &self.ctx.lib, &self.ctx.data_paths, max_entries, &AtomicBool::new(false)));
        self.reset_rows();
    }

    pub(super) fn select_all(&mut self, on: bool) {
        if let Some(scan) = self.scan.as_mut() {
            for g in scan.games.iter_mut().filter(|g| g.known != scan::Known::Path && !g.hidden) {
                g.import = on;
            }
        }
    }

    /// Hides game `i` from this and later searches (all its programs), or
    /// shows it again.
    pub(super) fn set_hidden(&mut self, i: usize, hide: bool, cx: &mut Context<Self>) {
        let Some(g) = self.scan.as_mut().and_then(|s| s.games.get_mut(i)) else { return };
        g.hidden = hide;
        g.import = !hide && g.known == scan::Known::No;
        let programs = g.program_paths();
        self.show_hidden &= self.hidden() > 0;
        self.programs_open = None;
        if self.renaming == Some(i) {
            self.renaming = None;
        }
        let paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { scan_hidden::set(&paths, &programs, hide) }).await;
            if let Err(err) = res {
                log::warn!("scan folder: could not save the hidden programs: {err:#}");
                this.update(cx, |this, cx| {
                    this.error = tr!("Could not save the setting: {error}", error = format!("{err:#}"));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn start_rename(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.scan.as_ref().and_then(|s| s.games.get(i)).map(|g| g.title.clone()) else { return };
        self.renaming = Some(i);
        self.programs_open = None;
        self.rename.update(cx, |s, cx| {
            s.set_value(title, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Keeps the title typed (an empty one keeps the old title).
    pub(super) fn finish_rename(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.renaming.take() else { return };
        let title = text_of(&self.rename, cx).trim().to_string();
        if let Some(g) = self.scan.as_mut().and_then(|s| s.games.get_mut(i)).filter(|_| !title.is_empty()) {
            g.title = title;
        }
        cx.notify();
    }

    pub(super) fn import(&mut self, cx: &mut Context<Self>) {
        if self.importing || self.scanning {
            return;
        }
        self.finish_rename(cx);
        let games: Vec<FoundGame> =
            self.scan.as_ref().map(|s| s.games.iter().filter(|g| g.import && !g.hidden).cloned().collect()).unwrap_or_default();
        if games.is_empty() {
            return;
        }
        let (paths, own_prefixes) = (self.ctx.data_paths.clone(), self.own_prefixes);
        self.importing = true;
        self.error.clear();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { add_games(&paths, &games, own_prefixes) }).await;
            this.update(cx, |this, cx| {
                this.importing = false;
                match res {
                    Ok(()) => {
                        // Their covers come from the network afterwards.
                        crate::dialogs::metadata_wizard::hub(cx).update(cx, |h, cx| h.fill_local_covers(cx));
                        cx.emit(DialogEvent::ChangedAndClose);
                    }
                    Err(err) => this.error = tr!("Could not add the games: {error}", error = format!("{err:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

fn find_games(root: &Path, lib: &Library, paths: &DataPaths, max_entries: Option<usize>, stop: &AtomicBool) -> scan::Scan {
    let mut found = scan::scan(root, !cfg!(windows), max_entries, stop);
    let whole = whole_library(lib, paths);
    scan::mark_known(&mut found.games, &known_games(whole.as_ref().unwrap_or(lib), &game_actions::load(paths)));
    scan::mark_hidden(&mut found.games, &scan_hidden::load(paths));
    scan::sort_unadded_first(&mut found.games);
    found
}

/// The Collection with its hidden games, as it is on disk now: `None` when
/// `lib` is that already. The Collection on screen leaves the hidden games
/// out (unless they are shown), and may not have read a change yet.
fn whole_library(lib: &Library, paths: &DataPaths) -> Option<Library> {
    if !lib.hidden_left_out() && !lib.changed_on_disk() {
        return None;
    }
    Library::load_with(paths, true).inspect_err(|err| log::warn!("scan folder: could not read the Collection: {err:#}")).ok()
}

/// What the Collection has: each game's program, folder and title, and the
/// programs its actions start (a mod manager or a settings tool next to it).
fn known_games(lib: &Library, actions: &HashMap<String, Vec<Action>>) -> KnownGames {
    let mut known = KnownGames::default();
    for g in &lib.games {
        let install = &g.game.install;
        let remapped = g.meta.as_ref().and_then(|m| m.remapped_executable.as_deref());
        let programs = actions.get(&g.key).into_iter().flatten().filter(|a| matches!(a.kind, ActionKind::Program | ActionKind::Open));
        let executables: Vec<&str> =
            [install.executable.as_deref(), remapped].into_iter().flatten().chain(programs.map(|a| a.target.as_str())).collect();
        let folders: Vec<&str> = [install.install_path.as_deref(), g.game.folder_name.as_deref()].into_iter().flatten().collect();
        known.add(&executables, &folders, &g.title);
    }
    known
}

fn spec_for(g: &FoundGame) -> SideloadSpec {
    let program = g.program();
    let executable = program.path.to_string_lossy().into_owned();
    let platform = match program.kind {
        Kind::Windows => SideloadPlatform::Windows,
        Kind::Linux => SideloadPlatform::Linux,
    };
    SideloadSpec {
        app_name: sideload::generate_app_name(),
        title: clean_title(g.title.trim()),
        install_folder: if platform == SideloadPlatform::Linux { install_folder(&executable).unwrap_or_default() } else { String::new() },
        executable,
        platform,
        art_cover: String::new(),
        art_square: String::new(),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: None,
        install: false,
        command: String::new(),
    }
}

/// Adds the games: one write of the library, then the Wine settings of the
/// Windows ones (the Wine version "Add game" would pick, and a prefix of
/// their own when `own_prefixes`) and their shortcuts.
fn add_games(paths: &DataPaths, games: &[FoundGame], own_prefixes: bool) -> anyhow::Result<()> {
    let specs: Vec<SideloadSpec> = games.iter().map(spec_for).collect();
    sideload::save_games(paths, &specs)?;
    let home = crate::env::home().unwrap_or_else(|| "/".into());
    let windows: Vec<&SideloadSpec> = specs.iter().filter(|s| s.platform == SideloadPlatform::Windows).collect();
    if !windows.is_empty() && heronite_platform::supported(heronite_platform::Feature::Wine) {
        let global = game_config::load_global(paths, &home);
        let current = global.get("wineVersion").is_some().then(|| wine_of(&global));
        let wine = default_wine(current.as_ref(), &heronite_wine::list_installations(paths)).map(|w| wine_to_value(&w));
        let prefix_dir = global.get("defaultWinePrefixDir").and_then(Value::as_str).unwrap_or("");
        for s in windows {
            // No prefix of its own: the default (shared) one.
            let prefix = if own_prefixes { suggested_prefix(prefix_dir, &s.title, &s.app_name) } else { String::new() };
            sideload::init_game_config(paths, &home, &s.app_name, &prefix, wine.clone(), "")?;
        }
    }
    for s in &specs {
        let outcome = crate::system::shortcuts::on_game_added(paths, "sideload", &s.app_name);
        for m in outcome.messages.iter().filter(|m| m.error) {
            log::warn!("shortcuts for {}: {}", s.title, m.text);
        }
    }
    log::info!("added {} game(s) found in a folder", specs.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;
    use scan::Known;

    fn marks(found: &scan::Scan) -> Vec<(&str, Known, bool, bool)> {
        found.games.iter().map(|g| (g.title.as_str(), g.known, g.hidden, g.import)).collect()
    }

    #[test]
    fn action_programs_count_as_in_the_collection_and_hidden_programs_stay_hidden() {
        let (data, games) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let paths = DataPaths::at(data.path());
        let root = games.path();
        for rel in ["Hades/Hades.exe", "Mods/Vortex/Vortex.exe", "Other/Other.exe"] {
            std::fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
            std::fs::write(root.join(rel), b"MZ").unwrap();
        }
        let find = |lib: &Library| find_games(root, lib, &paths, None, &AtomicBool::new(false));
        let lib = Library::load(&paths).unwrap();
        let found = find(&lib);
        assert!(found.games.iter().all(|g| g.known == Known::No && g.import), "{:?}", marks(&found));

        let game = found.games.iter().find(|g| g.title == "Hades").unwrap();
        sideload::save_games(&paths, &[spec_for(game)]).unwrap();
        let lib = Library::load(&paths).unwrap();
        let key = lib.games.iter().find(|g| g.title == "Hades").unwrap().key.clone();
        let vortex = root.join("Mods/Vortex/Vortex.exe").to_string_lossy().into_owned();
        let action = Action { id: "1".into(), name: "Vortex".into(), kind: ActionKind::Program, target: vortex, ..Default::default() };
        game_actions::save(&paths, &key, &[action]).unwrap();
        assert_eq!(
            marks(&find(&lib)),
            [("Other", Known::No, false, true), ("Hades", Known::Path, false, false), ("Vortex", Known::Path, false, false)]
        );

        scan_hidden::set(&paths, &[root.join("Other/Other.exe").to_string_lossy().into_owned()], true).unwrap();
        assert_eq!(
            marks(&find(&lib)),
            [("Hades", Known::Path, false, false), ("Vortex", Known::Path, false, false), ("Other", Known::No, true, false)]
        );
    }

    #[test]
    fn games_hidden_in_the_collection_and_added_since_it_loaded_count_as_in_it() {
        let (data, games) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let paths = DataPaths::at(data.path());
        let root = games.path();
        for rel in ["Hades/Hades.exe", "Mods/Vortex/Vortex.exe", "Other/Other.exe", "Celeste/Celeste.exe"] {
            std::fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
            std::fs::write(root.join(rel), b"MZ").unwrap();
        }
        let find = |lib: &Library| find_games(root, lib, &paths, None, &AtomicBool::new(false));
        let found = find(&Library::load(&paths).unwrap());
        let spec = |title: &str| spec_for(found.games.iter().find(|g| g.title == title).unwrap());
        let hades = spec("Hades");
        sideload::save_games(&paths, std::slice::from_ref(&hades)).unwrap();
        let lib = Library::load(&paths).unwrap();
        sideload::save_games(&paths, &[spec("Celeste")]).unwrap();
        let vortex = root.join("Mods/Vortex/Vortex.exe").to_string_lossy().into_owned();
        let action = Action { id: "1".into(), name: "Vortex".into(), kind: ActionKind::Program, target: vortex, ..Default::default() };
        game_actions::save(&paths, &format!("sideload_{}", hades.app_name), &[action]).unwrap();
        let expected = [
            ("Other", Known::No, false, true),
            ("Celeste", Known::Path, false, false),
            ("Hades", Known::Path, false, false),
            ("Vortex", Known::Path, false, false),
        ];
        assert_eq!(marks(&find(&lib)), expected);

        heronite_data::config_games::hide_game(&paths, &hades.app_name, &hades.title).unwrap();
        // As the Collection shows it: without its hidden games.
        let lib = Library::load(&paths).unwrap();
        assert!(lib.hidden_left_out() && lib.games.iter().all(|g| g.title != "Hades"));
        assert_eq!(marks(&find(&lib)), expected);
    }
}
