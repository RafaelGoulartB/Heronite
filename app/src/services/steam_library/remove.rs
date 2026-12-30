use std::collections::HashSet;
use std::sync::atomic::Ordering;

use gpui_kit::*;
use heronite_data::models::LocalMetaFile;
use heronite_data::steam_owned;
use heronite_data::{json_store, DataPaths};
use heronite_i18n::tr;
use heronite_shortcuts::menu::Roots;

use super::{save_wanted, SteamLibrary, SteamLibraryEvent};

use crate::services::store_libraries::remove_sideload;
pub use crate::services::store_libraries::Removal;

/// The app names of the Steam entries Heronite added. Blocking.
fn added(paths: &DataPaths) -> Result<Vec<String>, String> {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).map_err(|e| format!("{e:#}"))?;
    Ok(steam_owned::added_entries(&metas))
}

/// The work of [`SteamLibrary::remove_games`] once reading is off and saved: removes the entries but the `running` ones, and forgets the cached library (not after a failure, which leaves everything to try again).
fn run(paths: &DataPaths, roots: &Roots, all: Vec<String>, running: &HashSet<String>) -> Result<Removal, String> {
    let (kept, entries): (Vec<String>, Vec<String>) = all.into_iter().partition(|app| running.contains(app));
    let entries: HashSet<String> = entries.into_iter().collect();
    let removed = remove_sideload(paths, roots, &entries).map_err(|e| format!("{e:#}"))?;
    steam_owned::forget(paths).map_err(|e| format!("{e:#}"))?;
    Ok(Removal { removed, running: kept.len() })
}

impl SteamLibrary {
    /// Takes the Steam games Heronite added out of the Collection and forgets the cached library, so no game joins a Steam copy any more.
    pub fn remove_games(&mut self, cx: &mut Context<Self>) {
        if self.removing || self.changing_source {
            return;
        }
        self.removing = true;
        self.removal = None;
        self.enabled = false;
        self.wanted.store(false, Ordering::SeqCst);
        if self.syncing {
            self.remove_after_read = true;
            cx.notify();
            return;
        }
        self.start_removal(cx);
        cx.notify();
    }

    pub(super) fn start_removal(&mut self, cx: &mut Context<Self>) {
        let (paths, wanted) = (self.paths.clone(), self.wanted.clone());
        cx.spawn(async move |this, cx| {
            // Reading off is saved first, so nothing adds a game in the meantime.
            let saved = {
                let paths = paths.clone();
                cx.background_spawn(async move { save_wanted(&paths, &wanted).map_err(|e| format!("{e:#}")) }).await
            };
            let listed = match saved {
                Ok(()) => {
                    let paths = paths.clone();
                    cx.background_spawn(async move { added(&paths) }).await
                }
                Err(e) => Err(e),
            };
            let res = match listed {
                Err(e) => Err(e),
                Ok(entries) => {
                    // Without the session service nothing says which games run: do not guess.
                    let running: Option<HashSet<String>> = this
                        .update(cx, |_, cx| {
                            crate::services::session::get(cx)?;
                            Some(entries.iter().filter(|app| crate::services::session::is_running(cx, app)).cloned().collect())
                        })
                        .ok()
                        .flatten();
                    match running {
                        Some(running) => cx.background_spawn(async move { run(&paths, &Roots::detect(), entries, &running) }).await,
                        None => Err(tr!("Could not tell which games are running.").to_string()),
                    }
                }
            };
            this.update(cx, |this, cx| {
                this.removing = false;
                if let Err(e) = &res {
                    log::warn!("Removing the Steam games: {e}");
                }
                this.removal = Some(res);
                cx.emit(SteamLibraryEvent::Removed);
                this.load_summary(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::fs;
    use std::path::PathBuf;

    use heronite_data::json_store;
    use heronite_data::steam_owned::SteamOwnedFile;
    use heronite_data::DataPaths;
    use heronite_shortcuts::menu::Roots;

    use super::{added, run, Removal};

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn entry(app: &str, title: &str) -> String {
        format!(r#"{{"runner":"sideload","app_name":"{app}","title":"{title}","is_installed":true,"install":{{"executable":"x"}}}}"#)
    }

    fn meta(app: &str, steam: bool, auto: bool, id: &str) -> String {
        let kind = if steam { r#""launchKind":"steam-uri","# } else { "" };
        let auto = if auto { r#","heroniteSteamAuto":true"# } else { "" };
        format!(r#""{app}":{{"appName":"{app}","runner":"sideload",{kind}"steamAppId":"{id}"{auto}}}"#)
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        paths: DataPaths,
        roots: Roots,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let roots = Roots { desktop: Some(dir.path().join("Desktop")), applications: dir.path().join("menu") };
        write(
            paths.sideload_library(),
            &format!(
                r#"{{"games":[{},{},{},{},{}]}}"#,
                entry("steam_10", "Heronite Test One"),
                entry("steam_11", "Heronite Test Eleven"),
                entry("steam_400", "Heronite Test Two"),
                entry("mine", "Heronite Test Mine"),
                entry("ctl", "Heronite Test Control"),
            ),
        );
        write(
            paths.local_meta(),
            &format!(
                r#"{{"games":{{{},{},{},{},{}}}}}"#,
                meta("steam_10", true, true, "10"),
                meta("steam_11", true, true, "11"),
                meta("steam_400", true, false, "400"),
                meta("mine", false, false, ""),
                meta("ctl", false, false, "870780"),
            ),
        );
        write(
            paths.steam_owned(),
            r#"{"games":[{"appId":"10","name":"Heronite Test One"},{"appId":"870780","name":"Heronite Test Control","installed":true}],"updatedAt":"x"}"#,
        );
        write(paths.sessions(), r#"{"sessions":{"steam_10":[],"mine":[]}}"#);
        write(paths.timestamps(), r#"{"steam_10":{"totalPlayed":3},"mine":{"totalPlayed":1}}"#);
        write(
            paths.metadata(),
            r#"{"games":{"sideload:steam_10":{"appName":"steam_10","runner":"sideload"},"sideload:mine":{"appName":"mine","runner":"sideload"}}}"#,
        );
        write(
            paths.art(),
            r#"{"games":{"sideload:steam_10":{"coverUrl":"https://x/y.png"},"sideload:mine":{"coverUrl":"https://x/z.png"}}}"#,
        );
        write(
            paths.store_config(),
            r#"{"games":{"recent":[{"appName":"steam_10","title":"a"},{"appName":"mine","title":"b"}],"favourites":[{"appName":"steam_10","title":"a"}],"hidden":[]},"other":1}"#,
        );
        Fixture { _dir: dir, paths, roots }
    }

    #[test]
    fn removing_the_steam_games_keeps_the_others_and_forgets_the_library() {
        let f = fixture();
        let load = || heronite_data::Library::load_with(&f.paths, true).unwrap();
        let steam_link =
            |lib: &heronite_data::Library, app: &str| lib.games.iter().find(|g| g.app_name == app).map(|g| g.steam_link.is_some());
        assert_eq!(steam_link(&load(), "ctl"), Some(true));

        let all = added(&f.paths).unwrap();
        assert_eq!(all, ["steam_10", "steam_11"]);
        assert_eq!(run(&f.paths, &f.roots, all, &HashSet::new()), Ok(Removal { removed: 2, running: 0 }));

        let lib = load();
        let names: Vec<&str> = lib.games.iter().map(|g| g.app_name.as_str()).collect();
        assert!(!names.contains(&"steam_10") && !names.contains(&"steam_11"), "{names:?}");
        for stays in ["steam_400", "mine", "ctl"] {
            assert!(names.contains(&stays), "{stays} stays: {names:?}");
        }
        assert_eq!(steam_link(&lib, "ctl"), Some(false));
        assert!(!SteamOwnedFile::read(&f.paths).known());
        other_files_lost_only_those_games(&f.paths);
    }

    fn other_files_lost_only_those_games(paths: &DataPaths) {
        let sessions = json_store::read_value(&paths.sessions()).unwrap();
        assert!(sessions["sessions"].get("steam_10").is_none());
        assert!(sessions["sessions"].get("mine").is_some());
        let stamps = json_store::read_value(&paths.timestamps()).unwrap();
        assert!(stamps.get("steam_10").is_none());
        assert!(stamps.get("mine").is_some());
        let md = json_store::read_value(&paths.metadata()).unwrap();
        assert!(md["games"].get("sideload:steam_10").is_none());
        assert!(md["games"].get("sideload:mine").is_some());
        let art = json_store::read_value(&paths.art()).unwrap();
        assert!(art["games"].get("sideload:steam_10").is_none());
        assert!(art["games"].get("sideload:mine").is_some());
        let cfg = json_store::read_value(&paths.store_config()).unwrap();
        assert_eq!(cfg["games"]["recent"].as_array().unwrap().len(), 1);
        assert!(cfg["games"]["favourites"].as_array().unwrap().is_empty());
        assert_eq!(cfg["other"], 1);
    }

    #[test]
    fn a_failed_file_leaves_the_games_listed_so_a_second_try_finishes() {
        let f = fixture();
        write(f.paths.sessions(), "not json");
        let all = added(&f.paths).unwrap();
        assert!(run(&f.paths, &f.roots, all, &HashSet::new()).is_err());
        assert_eq!(added(&f.paths).unwrap(), ["steam_10", "steam_11"]);
        assert!(SteamOwnedFile::read(&f.paths).known());
        let art = json_store::read_value(&f.paths.art()).unwrap();
        assert!(art["games"].get("sideload:steam_10").is_none());

        write(f.paths.sessions(), r#"{"sessions":{"steam_10":[],"mine":[]}}"#);
        let all = added(&f.paths).unwrap();
        assert_eq!(run(&f.paths, &f.roots, all, &HashSet::new()), Ok(Removal { removed: 2, running: 0 }));
        assert!(added(&f.paths).unwrap().is_empty());
        assert!(!SteamOwnedFile::read(&f.paths).known());
        other_files_lost_only_those_games(&f.paths);
    }
}
