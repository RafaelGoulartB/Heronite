//! The other launchers' games (`heronite_import`): which launchers are on
//! this PC and how many games they have, turning the import of one on or
//! off, and keeping the ones turned on in sync (a few seconds after start,
//! then every quarter of an hour). Everything runs off the UI thread; the
//! Collection reloads on [`LauncherImportsEvent::Imported`]. Nothing comes
//! in before the user turns a launcher on.
//!
//! After each import it looks for the games then in the Collection twice
//! (`heronite_import::duplicates`: added here by hand, and brought in from
//! Lutris, Bottles, Faugus or Playnite), tells the Collection about the new ones
//! ([`LauncherImportsEvent::Duplicates`]) and settles each as the user picks
//! in Settings → Other launchers ([`Resolve`]).
//!
//! Debug: `HERONITE_DEBUG_RESOLVE=merge|replace|keep` settles the first pair
//! found that way (for screenshots).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::*;
use heronite_data::launchers::{ImportPrefs, LastImport, Launcher};
use heronite_data::{DataPaths, Library};
use heronite_import::duplicates::Duplicate;
use heronite_import::{Include, Report};

const FIRST_DELAY: Duration = Duration::from_secs(8);
const INTERVAL: Duration = Duration::from_secs(15 * 60);

/// A launcher found on this PC.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub launcher: Launcher,
    /// Games it has that can come in.
    pub games: usize,
    pub flatpak: bool,
    /// It holds its library open (Playnite while it runs): its games are
    /// read once it is closed.
    pub in_use: bool,
}

/// Whether the launchers found are offered outside Settings → Other
/// launchers too (the Collection's welcome, the first-start dialog), a
/// click there bringing their games in. On Windows the launchers' games come
/// in only from that section.
pub const OFFERED_ELSEWHERE: bool = !cfg!(windows);

/// Whether `launcher` is offered outside Settings → Other launchers
/// ([`OFFERED_ELSEWHERE`]). Heroic never is: its games come in only once it
/// is turned on in that section.
pub fn offered_elsewhere(launcher: Launcher) -> bool {
    OFFERED_ELSEWHERE && launcher != Launcher::Heroic
}

pub enum LauncherImportsEvent {
    Imported(Launcher, Report),
    /// Games found in the Collection twice, not told about before.
    Duplicates(Vec<Duplicate>),
    /// A pair was merged or the game added by hand removed.
    Resolved,
}

/// What to do with a game in the Collection twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolve {
    /// Keeps the launcher's entry and carries the other's play time,
    /// sessions, status, notes and journal over to it.
    Merge,
    /// Keeps the launcher's entry; the one added by hand goes with its data.
    Replace,
    /// Keeps the two, and never asks again.
    KeepBoth,
}

pub struct LauncherImports {
    paths: DataPaths,
    /// `None` until the first look.
    pub found: Option<Vec<Summary>>,
    pub prefs: ImportPrefs,
    /// Games of each launcher the Collection lists (for Heroic, its
    /// installed Epic, GOG and Amazon games too).
    pub in_collection: BTreeMap<Launcher, usize>,
    /// Collection entries that came from each launcher: the ones
    /// [`Self::remove`] takes out (never a store game).
    pub removable: BTreeMap<Launcher, usize>,
    /// Importing (or removing) right now.
    pub busy: BTreeSet<Launcher>,
    /// Launchers to import again once their import running now is done (it
    /// read the choices before they changed).
    again: BTreeSet<Launcher>,
    pub errors: BTreeMap<Launcher, String>,
    /// Games in the Collection twice (see [`Resolve`]).
    pub duplicates: Vec<Duplicate>,
    /// Pairs being merged or replaced right now ([`Duplicate::id`]).
    pub resolving: BTreeSet<String>,
    /// The last pair settled, or why it could not be.
    pub resolved: Option<(String, bool)>,
    /// Pairs the Collection was told about this run.
    announced: BTreeSet<String>,
    /// `HERONITE_DEBUG_RESOLVE` was acted on.
    debug_resolved: bool,
    /// What the next write of the file holds: imports finishing together
    /// write in any order, each one the latest state.
    saving: Arc<Mutex<ImportPrefs>>,
}

impl EventEmitter<LauncherImportsEvent> for LauncherImports {}

fn home() -> std::path::PathBuf {
    heronite_platform::dirs::home().unwrap_or_default()
}

impl LauncherImports {
    pub fn new(paths: DataPaths, cx: &mut Context<Self>) -> Self {
        let prefs = ImportPrefs::load(&paths);
        let saving = Arc::new(Mutex::new(prefs.clone()));
        let this = Self {
            paths,
            found: None,
            prefs,
            in_collection: BTreeMap::new(),
            removable: BTreeMap::new(),
            busy: BTreeSet::new(),
            again: BTreeSet::new(),
            errors: BTreeMap::new(),
            duplicates: Vec::new(),
            resolving: BTreeSet::new(),
            resolved: None,
            announced: BTreeSet::new(),
            debug_resolved: false,
            saving,
        };
        let idle = !crate::env::flag("HERONITE_DISABLE_IDLE_JOBS");
        let supported = heronite_platform::supported(heronite_platform::Feature::LauncherImports);
        cx.spawn(async move |this, cx| {
            // Where the launchers are offered only in their Settings section
            // (Playnite), their libraries are read once it shows: Playnite
            // starting with the PC cannot open its library while it is read.
            let start = |this: &mut Self, cx: &mut Context<Self>| if OFFERED_ELSEWHERE { this.look(cx) } else { this.count(cx) };
            if !supported || this.update(cx, start).is_err() || !idle {
                return;
            }
            cx.background_executor().timer(FIRST_DELAY).await;
            loop {
                let Ok(()) = this.update(cx, |this, cx| this.import_enabled(cx)) else {
                    return;
                };
                cx.background_executor().timer(INTERVAL).await;
            }
        })
        .detach();
        this
    }

    /// Looks for the launchers again (the Settings section shows).
    pub fn look(&mut self, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        let prefs = self.prefs.clone();
        cx.spawn(async move |this, cx| {
            let (found, counts) = cx
                .background_spawn(async move {
                    let found: Vec<Summary> = heronite_import::detect(&home(), &paths)
                        .iter()
                        .map(|f| Summary {
                            launcher: f.launcher,
                            games: f.count(include(&prefs, f.launcher)),
                            flatpak: f.flatpak,
                            in_use: f.in_use,
                        })
                        .collect();
                    (found, read_counts(&paths))
                })
                .await;
            this.update(cx, |this, cx| {
                this.found = Some(found);
                (this.in_collection, this.removable) = counts;
                this.find_duplicates(false, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Counts the games each launcher brought into the Collection, without
    /// reading the launchers.
    fn count(&mut self, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let counts = cx.background_spawn(async move { read_counts(&paths) }).await;
            this.update(cx, |this, cx| {
                (this.in_collection, this.removable) = counts;
                this.find_duplicates(false, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Looks for the games in the Collection twice; with `announce`, tells
    /// the Collection about the ones it was not told about yet.
    pub fn find_duplicates(&mut self, announce: bool, cx: &mut Context<Self>) {
        let (paths, kept) = (self.paths.clone(), self.prefs.kept_apart.clone());
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    let lib = Library::load_with(&paths, true)?;
                    anyhow::Ok(heronite_import::duplicates::find(&lib, &paths, &home().to_string_lossy(), &kept))
                })
                .await;
            this.update(cx, |this, cx| {
                let found = match found {
                    Ok(found) => found,
                    Err(e) => return log::warn!("Looking for games in the Collection twice: {e:#}"),
                };
                // Pairs settled while this ran stay settled.
                let found: Vec<Duplicate> =
                    found.into_iter().filter(|d| !this.prefs.kept_apart.contains(&d.id()) && !this.resolving.contains(&d.id())).collect();
                if announce {
                    let new: Vec<Duplicate> = found.iter().filter(|d| !this.announced.contains(&d.id())).cloned().collect();
                    if !new.is_empty() {
                        log::info!("{} game(s) in the Collection twice", new.len());
                        cx.emit(LauncherImportsEvent::Duplicates(new));
                    }
                    this.announced.extend(found.iter().map(Duplicate::id));
                }
                if this.duplicates != found {
                    this.duplicates = found;
                    cx.notify();
                }
                this.debug_resolve(cx);
            })
            .ok();
        })
        .detach();
    }

    fn debug_resolve(&mut self, cx: &mut Context<Self>) {
        let Some(how) = crate::env::value("HERONITE_DEBUG_RESOLVE") else { return };
        if std::mem::replace(&mut self.debug_resolved, true) {
            return;
        }
        let how = match how.as_str() {
            "replace" => Resolve::Replace,
            "keep" => Resolve::KeepBoth,
            _ => Resolve::Merge,
        };
        if let Some(dup) = self.duplicates.first().cloned() {
            self.resolve(dup, how, cx);
        }
    }

    /// Settles a game in the Collection twice. Merge and Replace never touch
    /// the game's files: the entry added by hand leaves the Collection.
    pub fn resolve(&mut self, dup: Duplicate, how: Resolve, cx: &mut Context<Self>) {
        let id = dup.id();
        if self.resolving.contains(&id) {
            return;
        }
        if how == Resolve::KeepBoth {
            self.prefs.kept_apart.insert(id.clone());
            self.duplicates.retain(|d| d.id() != id);
            self.resolved = None;
            self.save(cx);
            cx.notify();
            return;
        }
        self.resolving.insert(id.clone());
        let paths = self.paths.clone();
        let (mine, theirs) = (dup.mine.app_name.clone(), dup.theirs.app_name.clone());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    if how == Resolve::Merge {
                        heronite_data::carry_over::carry_over(&paths, &mine, &theirs)?;
                    }
                    crate::dialogs::remove_game::remove_from_collection(&paths, "sideload", &mine)?;
                    anyhow::Ok(())
                })
                .await;
            this.update(cx, |this, cx| {
                this.resolving.remove(&id);
                match res {
                    Ok(()) => {
                        // The entry added by hand is gone: so are its other pairs.
                        this.duplicates.retain(|d| d.mine.app_name != dup.mine.app_name);
                        let text = match how {
                            Resolve::Merge => {
                                heronite_i18n::tr!("{mine} was merged into {theirs}.", mine = dup.mine.title, theirs = dup.theirs.title)
                            }
                            _ => {
                                heronite_i18n::tr!("{mine} was removed; {theirs} stays.", mine = dup.mine.title, theirs = dup.theirs.title)
                            }
                        };
                        this.resolved = Some((text, false));
                        cx.emit(LauncherImportsEvent::Resolved);
                    }
                    Err(e) => {
                        log::warn!("Settling {} and {}: {e:#}", dup.mine.app_name, dup.theirs.app_name);
                        this.resolved = Some((format!("{e:#}"), true));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The launchers found that have games and are not imported yet, to
    /// offer outside Settings ([`offered_elsewhere`]).
    pub fn offers(&self) -> Vec<Summary> {
        self.found
            .iter()
            .flatten()
            .filter(|s| offered_elsewhere(s.launcher) && s.games > 0 && !self.prefs.enabled.contains(&s.launcher))
            .cloned()
            .collect()
    }

    pub fn summary(&self, launcher: Launcher) -> Option<&Summary> {
        self.found.iter().flatten().find(|s| s.launcher == launcher)
    }

    /// Turns the import of `launcher` on (and imports now) or off (its games
    /// stay; [`Self::remove`] takes them out).
    pub fn set_enabled(&mut self, launcher: Launcher, on: bool, cx: &mut Context<Self>) {
        if on {
            // Turned on again: the games taken out before come back.
            self.prefs.removed.remove(&launcher);
            self.prefs.enabled.insert(launcher);
        } else {
            self.prefs.enabled.remove(&launcher);
        }
        self.save(cx);
        if on {
            self.import(launcher, cx);
        }
        cx.notify();
    }

    /// Picks whether `launcher`'s games start here or through it
    /// ([`Launcher::can_start_here`]); while its import is on, they change
    /// over now.
    pub fn set_start_here(&mut self, launcher: Launcher, on: bool, cx: &mut Context<Self>) {
        if !launcher.can_start_here() {
            return;
        }
        if on {
            self.prefs.start_here.insert(launcher);
        } else {
            self.prefs.start_here.remove(&launcher);
        }
        self.save(cx);
        if self.prefs.enabled.contains(&launcher) {
            self.import(launcher, cx);
        }
        cx.notify();
    }

    /// Picks whether `launcher`'s games that are not installed come in too
    /// ([`Launcher::brings_more`]); while its import is on, they come in (or
    /// stay, as not installed) now.
    pub fn set_not_installed(&mut self, launcher: Launcher, on: bool, cx: &mut Context<Self>) {
        self.set_more(launcher, |p| &mut p.not_installed, on, cx);
    }

    /// Picks whether `launcher`'s games of the stores this app brings in
    /// itself come in too ([`Launcher::brings_more`]).
    pub fn set_store_games(&mut self, launcher: Launcher, on: bool, cx: &mut Context<Self>) {
        self.set_more(launcher, |p| &mut p.store_games, on, cx);
    }

    fn set_more(&mut self, launcher: Launcher, set: fn(&mut ImportPrefs) -> &mut BTreeSet<Launcher>, on: bool, cx: &mut Context<Self>) {
        if !launcher.brings_more() {
            return;
        }
        let picked = set(&mut self.prefs);
        if on {
            picked.insert(launcher);
        } else {
            picked.remove(&launcher);
        }
        self.save(cx);
        if self.prefs.enabled.contains(&launcher) {
            self.import(launcher, cx);
        } else {
            self.look(cx);
        }
        cx.notify();
    }

    fn save(&self, cx: &mut Context<Self>) {
        *self.saving.lock().unwrap() = self.prefs.clone();
        let (saving, paths) = (self.saving.clone(), self.paths.clone());
        cx.background_spawn(async move {
            let prefs = saving.lock().unwrap();
            if let Err(e) = prefs.save(&paths) {
                log::warn!("saving the launcher imports: {e:#}");
            }
        })
        .detach();
    }

    /// Brings in what is new in every launcher turned on (the timer, the
    /// Collection's refresh button).
    pub fn import_enabled(&mut self, cx: &mut Context<Self>) {
        for launcher in self.prefs.enabled.clone() {
            self.import(launcher, cx);
        }
    }

    /// Reads `launcher`'s library and brings its games in.
    pub fn import(&mut self, launcher: Launcher, cx: &mut Context<Self>) {
        if !self.busy.insert(launcher) {
            self.again.insert(launcher);
            return;
        }
        let paths = self.paths.clone();
        let removed = self.prefs.removed.get(&launcher).cloned().unwrap_or_default();
        let start_here = self.prefs.start_here.contains(&launcher);
        let include = include(&self.prefs, launcher);
        // Skip games currently installing, updating, moving, verifying or running.
        let active_apps: BTreeSet<String> = super::downloads_started(cx)
            .map(|d| {
                let d = d.read(cx);
                let mut set: BTreeSet<String> = d.active_app_names();
                set.extend(d.playing_app_names());
                set
            })
            .unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let found = heronite_import::detect(&home(), &paths).into_iter().find(|f| f.launcher == launcher);
                    let Some(found) = found else { return Err(heronite_i18n::tr!("Not found on this PC").to_string()) };
                    if found.in_use {
                        return Err(heronite_i18n::tr!("Close {launcher} to bring its games in.", launcher = launcher.name()));
                    }
                    let mut report =
                        heronite_import::sync(&paths, &home(), &found, &removed, start_here, include).map_err(|e| format!("{e:#}"))?;
                    // Reconcile Heroic store games that were uninstalled in Heroic.
                    let mut store_reconciled = false;
                    if let Some(heroic_lib) = &found.heroic {
                        let mounts = heronite_data::install_health::Mounts::current();
                        for (store, app) in heronite_import::heroic::gone_installs(&paths, heroic_lib, &mounts) {
                            if active_apps.contains(&app) {
                                continue;
                            }
                            let ok = match store {
                                heronite_import::heroic::Store::Gog => match heronite_gog::ops::forget(&paths, &app) {
                                    Ok(()) => true,
                                    Err(err) => {
                                        log::warn!("forgetting Heroic GOG game {app}: {err:#}");
                                        false
                                    }
                                },
                                heronite_import::heroic::Store::Amazon => match heronite_amazon::ops::forget(&paths, &app) {
                                    Ok(()) => true,
                                    Err(err) => {
                                        log::warn!("forgetting Heroic Amazon game {app}: {err:#}");
                                        false
                                    }
                                },
                                heronite_import::heroic::Store::Epic => {
                                    let r = heronite_epic::ops::forget(&paths, &app);
                                    if !r.ok {
                                        log::warn!("forgetting Heroic Epic game {app}: {}", r.message);
                                    }
                                    r.ok
                                }
                            };
                            if ok {
                                log::info!("Heroic uninstalled {} ({app}): marked as not installed", store.runner());
                                report.updated += 1;
                                store_reconciled = true;
                            }
                        }
                    }
                    // Heroic's store installs show on their store pages too.
                    let reload_stores = store_reconciled || (found.heroic.is_some() && (report.added > 0 || report.updated > 0));
                    Ok((report, found.count(include), counts_of(&paths, launcher), reload_stores))
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy.remove(&launcher);
                match res {
                    Ok((report, games, (in_collection, removable), reload_stores)) => {
                        this.errors.remove(&launcher);
                        let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                        this.prefs.last.insert(launcher, LastImport { at, games });
                        // The picks may have changed how many games come in.
                        if let Some(s) = this.found.iter_mut().flatten().find(|s| s.launcher == launcher) {
                            s.games = games;
                        }
                        this.in_collection.insert(launcher, in_collection);
                        this.removable.insert(launcher, removable);
                        this.save(cx);
                        if reload_stores {
                            if let Some(dl) = super::downloads_started(cx) {
                                dl.update(cx, |d, cx| d.reload_local(cx));
                            }
                        }
                        if report.added > 0 || report.updated > 0 {
                            cx.emit(LauncherImportsEvent::Imported(launcher, report));
                        }
                        this.find_duplicates(true, cx);
                    }
                    Err(e) => {
                        log::warn!("Importing from {}: {e}", launcher.name());
                        this.errors.insert(launcher, e);
                    }
                }
                if this.again.remove(&launcher) && this.prefs.enabled.contains(&launcher) {
                    this.import(launcher, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The user took a game of `launcher` out of the Collection: its import
    /// leaves it out from now on (until it is turned off and on again).
    pub fn note_removed(&mut self, launcher: Launcher, app_name: &str, cx: &mut Context<Self>) {
        if self.prefs.removed.entry(launcher).or_default().insert(app_name.to_string()) {
            self.save(cx);
        }
    }

    /// Settings → Library brought back `app_name`, a game of `launcher` the
    /// user took out: its import brings it in again, now.
    pub fn restore(&mut self, launcher: Launcher, app_name: &str, cx: &mut Context<Self>) {
        let Some(set) = self.prefs.removed.get_mut(&launcher) else { return };
        if !set.remove(app_name) {
            return;
        }
        if set.is_empty() {
            self.prefs.removed.remove(&launcher);
        }
        self.save(cx);
        if self.prefs.enabled.contains(&launcher) {
            self.import(launcher, cx);
        }
        cx.notify();
    }

    /// Takes `launcher`'s games out of the Collection.
    pub fn remove(&mut self, launcher: Launcher, cx: &mut Context<Self>) {
        if !self.busy.insert(launcher) {
            return;
        }
        // All of them go: none is left out when they come back.
        if self.prefs.removed.remove(&launcher).is_some() {
            self.save(cx);
        }
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let n = heronite_import::collection::remove(&paths, launcher)?;
                    anyhow::Ok((n, counts_of(&paths, launcher)))
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy.remove(&launcher);
                match res {
                    Ok((n, (in_collection, removable))) => {
                        // Heroic's store installs stay: they are not its to take out.
                        this.in_collection.insert(launcher, in_collection);
                        this.removable.insert(launcher, removable);
                        if n > 0 {
                            cx.emit(LauncherImportsEvent::Imported(launcher, Report::default()));
                        }
                        this.find_duplicates(false, cx);
                    }
                    Err(e) => {
                        this.errors.insert(launcher, format!("{e:#}"));
                    }
                }
                if this.again.remove(&launcher) && this.prefs.enabled.contains(&launcher) {
                    this.import(launcher, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

/// Which of `launcher`'s games come in, as the user picked.
fn include(prefs: &ImportPrefs, launcher: Launcher) -> Include {
    Include { not_installed: prefs.not_installed.contains(&launcher), store_games: prefs.store_games.contains(&launcher) }
}

/// The games of each launcher the Collection lists, and the ones of them
/// [`heronite_import::collection::remove`] can take out: Heroic's installed
/// store games are in the first only.
fn read_counts(paths: &DataPaths) -> (BTreeMap<Launcher, usize>, BTreeMap<Launcher, usize>) {
    let removable = heronite_import::collection::counts(paths);
    let mut in_collection = removable.clone();
    let heroic = removable.get(&Launcher::Heroic).copied().unwrap_or(0) + heronite_import::heroic::store_games_in_collection(paths);
    in_collection.insert(Launcher::Heroic, heroic);
    (in_collection, removable)
}

/// [`read_counts`] for one launcher: (listed, removable).
fn counts_of(paths: &DataPaths, launcher: Launcher) -> (usize, usize) {
    let (listed, removable) = read_counts(paths);
    let of = |counts: &BTreeMap<Launcher, usize>| counts.get(&launcher).copied().unwrap_or(0);
    (of(&listed), of(&removable))
}

#[cfg(test)]
mod tests {
    use super::{offered_elsewhere, Launcher, OFFERED_ELSEWHERE};

    #[test]
    fn heroic_is_turned_on_only_in_settings() {
        assert!(!offered_elsewhere(Launcher::Heroic));
        assert_eq!(offered_elsewhere(Launcher::Lutris), OFFERED_ELSEWHERE);
    }
}

// Linux's folders and paths.
#[cfg(all(test, unix))]
mod unix_tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use serde_json::json;

    use super::{read_counts, DataPaths, Launcher};

    fn w(p: &Path, v: serde_json::Value) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, v.to_string()).unwrap();
    }

    /// Heroic's installed store games count in the Collection, but only the
    /// game added by hand can be taken out: removing leaves the store game.
    #[test]
    fn heroics_store_installs_are_listed_but_not_removable() {
        let dir = tempfile::tempdir().unwrap();
        let (home, paths) = (dir.path().join("home"), DataPaths::at(dir.path().join("data")));
        let heroic = home.join(".config/heroic");
        let witcher = dir.path().join("games/Witcher 3");
        std::fs::create_dir_all(&witcher).unwrap();
        w(&heroic.join("config.json"), json!({}));
        w(
            &heroic.join("sideload_apps/library.json"),
            json!({"games": [{"runner": "sideload", "app_name": "doom1", "title": "Doom", "is_installed": true,
                "install": {"executable": "/games/Doom/doom.sh", "install_path": "/games/Doom", "platform": "linux"}}]}),
        );
        w(
            &heroic.join("gog_store/installed.json"),
            json!({"installed": [{"appName": "w3", "install_path": witcher, "platform": "windows"}]}),
        );
        w(
            &heroic.join("store_cache/gog_library.json"),
            json!({"games": [{"runner": "gog", "app_name": "w3", "title": "The Witcher 3", "install": {}}]}),
        );

        let found = heronite_import::detect(&home, &paths).into_iter().find(|f| f.launcher == Launcher::Heroic).unwrap();
        heronite_import::sync(&paths, &home, &found, &BTreeSet::new(), true, Default::default()).unwrap();
        let (in_collection, removable) = read_counts(&paths);
        assert_eq!((in_collection[&Launcher::Heroic], removable[&Launcher::Heroic]), (2, 1));
        assert_eq!(in_collection[&Launcher::Lutris], removable[&Launcher::Lutris]);

        assert_eq!(heronite_import::collection::remove(&paths, Launcher::Heroic).unwrap(), 1);
        let (in_collection, removable) = read_counts(&paths);
        assert_eq!((in_collection[&Launcher::Heroic], removable[&Launcher::Heroic]), (1, 0));
    }
}
