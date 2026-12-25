//! The recomps other launchers installed: which ones there are, and bringing them into the library.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use heronite_data::{game_config, DataPaths};
use heronite_recomp::import::{self, Found, Imported};
use serde_json::Value;

use super::{Recomps, RecompsEvent, CHECK_EVERY};

/// Brings `found` in, ready to play. Blocking.
fn bring(paths: &DataPaths, found: &Found) -> anyhow::Result<Imported> {
    let game = import::import(paths, found)?;
    if let Some(prefix) = game.wine.as_ref().filter(|_| game.added) {
        if let Err(e) = give_wine(paths, &game, prefix.as_deref()) {
            log::warn!("recomps: the Wine settings of {}: {e:#}", game.name);
        }
    }
    if game.added {
        for m in crate::system::shortcuts::on_game_added(paths, "sideload", &game.app_name).messages {
            log::info!("shortcuts for {}: {}", game.name, m.text);
        }
    }
    Ok(game)
}

/// The Wine settings a new game gets, but with the prefix it ran in: its saves may be there.
fn give_wine(paths: &DataPaths, game: &Imported, prefix: Option<&Path>) -> anyhow::Result<()> {
    crate::dialogs::add_game::init_wine(paths, &[(&game.app_name, &game.name)], true)?;
    let Some(prefix) = prefix else { return Ok(()) };
    let home = crate::env::home().unwrap_or_default();
    let settings = game_config::load_game(paths, &game.app_name, &home);
    let proton = settings.get("wineVersion").is_some_and(|w| w["type"] == "proton");
    let set = |key: &str, value: Value| game_config::set_game_setting(paths, &game.app_name, &home, key, value);
    let folder = match folder_for(prefix, proton) {
        Some(folder) => folder,
        // Proton would start a prefix of its own beside the files of a plain Wine one.
        None => {
            let Some(wine) = heronite_wine::list_installations(paths).into_iter().find(|w| w.kind == "wine") else {
                log::warn!("recomps: {} ran with Wine in {}, which is not installed: it gets a new prefix", game.name, prefix.display());
                return Ok(());
            };
            set("wineVersion", serde_json::to_value(&wine)?)?;
            prefix.to_path_buf()
        }
    };
    set("winePrefix", folder.to_string_lossy().into_owned().into())
}

/// The folder Wine or Proton is given for the Windows files under `prefix`: Proton looks for them
/// in the `pfx` of its own, Wine right there. `None`: Proton does not find them.
fn folder_for(prefix: &Path, proton: bool) -> Option<PathBuf> {
    let inner = prefix.join("pfx");
    let (outside, inside) = (prefix.join("drive_c").is_dir(), inner.join("drive_c").is_dir());
    match proton {
        true => (inside || !outside).then(|| prefix.to_path_buf()),
        false if !outside && inside => Some(inner),
        false => Some(prefix.to_path_buf()),
    }
}

impl Recomps {
    /// The recomps other launchers installed that the library does not have, while the page is
    /// shown.
    pub fn found(&self) -> &[Found] {
        &self.found
    }

    /// The ones the user was not asked about yet.
    pub fn offered(&self) -> impl Iterator<Item = &Found> {
        self.found.iter().filter(|f| !f.left)
    }

    pub fn importing(&self) -> bool {
        self.importing
    }

    /// Brings in the found ones with these [`Found::key`]s.
    pub fn import(&mut self, keys: &[String], cx: &mut Context<Self>) {
        // One that is being downloaded too comes from there.
        let free = |f: &&Found| !self.job_of(&f.recomp).is_some_and(|j| j.running());
        let picked: Vec<Found> = self.found.iter().filter(|f| keys.contains(&f.key())).filter(free).cloned().collect();
        if self.importing || picked.is_empty() {
            return;
        }
        self.importing = true;
        cx.notify();
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let (names, failed) = cx
                .background_spawn(async move {
                    let (mut names, mut failed) = (Vec::new(), None);
                    for found in &picked {
                        match bring(&paths, found) {
                            Ok(game) => names.push(game.name),
                            Err(e) => {
                                log::warn!("recomps: importing {}: {e:#}", found.recomp.name);
                                failed = Some((found.recomp.name.clone(), format!("{e:#}")));
                            }
                        }
                    }
                    (names, failed)
                })
                .await;
            this.update(cx, |this, cx| {
                this.importing = false;
                cx.emit(RecompsEvent::Imported { names, failed });
                this.read_catalog(CHECK_EVERY, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stops offering the found ones; the page's options still have them.
    pub fn leave_offered(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<String> = self.offered().map(Found::key).collect();
        self.found.iter_mut().for_each(|f| f.left = true);
        cx.notify();
        let paths = self.paths.clone();
        cx.background_spawn(async move {
            if let Err(e) = import::leave(&paths, &keys) {
                log::warn!("recomps: {e:#}");
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::folder_for;

    #[test]
    fn wine_gets_the_folder_its_files_are_in() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("steam/pfx/drive_c")).unwrap();
        std::fs::create_dir_all(d.path().join("wine/drive_c")).unwrap();
        let of = |name: &str, proton| folder_for(&d.path().join(name), proton);
        assert_eq!((of("steam", true), of("steam", false)), (Some(d.path().join("steam")), Some(d.path().join("steam/pfx"))));
        assert_eq!((of("wine", true), of("wine", false)), (None, Some(d.path().join("wine"))));
    }
}
