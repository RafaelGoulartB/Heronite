use std::io;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

use gpui_kit::*;
use heronite_i18n::tr;
use heronite_mods::games::Profile;
use heronite_mods::order::{self, LayerId};
use heronite_mods::{overwrite, store, GameDirs, GameLinks, ModEntry, ModList, ModsRoot};

use super::{ModsEvent, ModsService};

struct Slot {
    list: ModList,
    loaded: bool,
}

/// A game's list as the service and the job threads share it.
pub(super) struct GameShared {
    slot: Mutex<Slot>,
    /// Held while `mods.json` or a mod folder is being written.
    io: Mutex<()>,
    /// Held by the install that is running (including the wait for a FOMOD answer).
    install: Mutex<()>,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl GameShared {
    pub fn new() -> Self {
        Self { slot: Mutex::new(Slot { list: ModList::default(), loaded: false }), io: Mutex::new(()), install: Mutex::new(()) }
    }

    /// The list, read from disk the first time. Blocking.
    pub fn ensure_loaded(&self, root: &ModsRoot, key: &str, title: &str) -> ModList {
        if !locked(&self.slot).loaded {
            // Read outside the lock: the screen never waits for the disk.
            let disk = store::load_or_new(root, key, title);
            let mut slot = locked(&self.slot);
            if !slot.loaded {
                slot.list = disk;
                slot.loaded = true;
            }
        }
        let mut slot = locked(&self.slot);
        if !title.is_empty() && slot.list.title != title {
            slot.list.title = title.to_string();
        }
        slot.list.clone()
    }

    pub fn list(&self) -> ModList {
        locked(&self.slot).list.clone()
    }

    #[cfg(test)]
    pub fn is_loaded(&self) -> bool {
        locked(&self.slot).loaded
    }

    /// Changes the list in memory only; gives what `change` returned and the list.
    pub fn edit<R>(&self, change: impl FnOnce(&mut ModList) -> R) -> (R, ModList) {
        let mut slot = locked(&self.slot);
        let result = change(&mut slot.list);
        (result, slot.list.clone())
    }

    /// Puts a mod a job built into the list (see [`merge_installed`]).
    pub fn merge(&self, entry: ModEntry, replace: Option<&str>) {
        merge_installed(&mut locked(&self.slot).list, entry, replace);
    }

    pub fn save(&self, dirs: &GameDirs) -> io::Result<()> {
        let _io = locked(&self.io);
        let snapshot = self.list();
        store::save(dirs, &snapshot)
    }

    pub fn lock_io(&self) -> MutexGuard<'_, ()> {
        locked(&self.io)
    }

    pub fn try_install(&self) -> Option<MutexGuard<'_, ()>> {
        match self.install.try_lock() {
            Ok(g) => Some(g),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }
}

/// A mod built by a job goes where the one it replaces was (and keeps its switch); a new one goes last.
pub(super) fn merge_installed(list: &mut ModList, entry: ModEntry, replace: Option<&str>) {
    list.put_installed(entry, replace);
}

impl ModsService {
    pub(super) fn shared_for(&mut self, game_key: &str) -> Arc<GameShared> {
        self.shared.entry(game_key.to_string()).or_insert_with(|| Arc::new(GameShared::new())).clone()
    }

    /// Writes the list in the background; a failure becomes a notice.
    pub(super) fn save_later(&mut self, game_key: &str, cx: &mut Context<Self>) {
        let Some(shared) = self.shared.get(game_key).cloned() else { return };
        let dirs = self.root.game(game_key);
        let key = game_key.to_string();
        cx.spawn(async move |this, cx| {
            if let Err(e) = cx.background_spawn(async move { shared.save(&dirs) }).await {
                log::warn!("mods: could not save the list of {key}: {e}");
                this.update(cx, |_, cx| {
                    cx.emit(ModsEvent::Notice {
                        game_key: key,
                        message: tr!("Could not save the list of mods: {error}", error = e),
                        error: true,
                    })
                })
                .ok();
            }
        })
        .detach();
    }

    /// Applies `change` to the loaded game's list at once.
    fn edit_list(&mut self, game_key: &str, check: bool, change: impl FnOnce(&mut ModList) -> bool, cx: &mut Context<Self>) -> bool {
        let (Some(shared), Some(game)) = (self.shared.get(game_key).cloned(), self.games.get_mut(game_key)) else {
            log::warn!("mods: a change to {game_key}, whose list is not loaded");
            return false;
        };
        let (changed, list) = shared.edit(change);
        if !changed {
            return false;
        }
        game.list = list;
        cx.emit(ModsEvent::Changed { game_key: game_key.to_string() });
        if check {
            self.recheck(game_key, cx);
        }
        self.save_later(game_key, cx);
        true
    }

    /// The view follows the shared list after a job changed it.
    pub(super) fn refresh_from_shared(&mut self, game_key: &str, cx: &mut Context<Self>) {
        let Some(shared) = self.shared.get(game_key).cloned() else { return };
        let list = shared.list();
        match self.games.get_mut(game_key) {
            Some(game) => game.list = list,
            None => {
                self.counts.insert(game_key.to_string(), (list.mods.len(), list.enabled().count()));
            }
        }
        cx.emit(ModsEvent::Changed { game_key: game_key.to_string() });
        self.recheck(game_key, cx);
    }

    #[cfg(not(windows))]
    pub(crate) fn set_deployment_backend(&mut self, game_key: &str, backend: heronite_mods::DeploymentBackend, cx: &mut Context<Self>) {
        self.edit_list(game_key, true, |list| std::mem::replace(&mut list.deployment_backend, backend) != backend, cx);
    }

    pub(crate) fn set_force_pak_mods(&mut self, game_key: &str, on: bool, cx: &mut Context<Self>) {
        self.edit_list(game_key, false, |list| std::mem::replace(&mut list.force_pak_mods, on) != on, cx);
    }

    pub(super) fn edit_active(&mut self, game_key: &str, on: bool, cx: &mut Context<Self>) {
        let written = self.games.get(game_key).map(|g| g.overwrite).unwrap_or_default();
        let changed = self.edit_list(
            game_key,
            false,
            |l| {
                let changed = l.active != on;
                l.active = on;
                changed
            },
            cx,
        );
        if changed && !on && !written.is_empty() {
            self.notice(game_key, tr!("What the game wrote while modded (settings, saves) stays in Overwrite. The game will not see it until mods are on again, unless you turn it into a mod."), false, cx);
        }
        if changed {
            self.recheck(game_key, cx);
        }
    }

    pub(super) fn edit_enabled(&mut self, game_key: &str, mod_id: &str, collection: Option<&str>, on: bool, cx: &mut Context<Self>) {
        self.edit_list(
            game_key,
            true,
            |l| {
                if collection.is_some_and(|id| l.paused_groups.contains(id)) {
                    return false;
                }
                l.get_mut(mod_id).is_some_and(|entry| entry.set_enabled(on, collection.is_none()))
            },
            cx,
        );
    }

    pub(crate) fn set_fluffy_part(&mut self, game_key: &str, scope: &str, id: &str, part_key: &str, on: bool, cx: &mut Context<Self>) {
        self.edit_list(
            game_key,
            true,
            |list| !list.paused_groups.contains(scope) && heronite_mods::fluffy::select_part(list, id, part_key, on),
            cx,
        );
    }

    pub(crate) fn set_fluffy_archive_visible(&mut self, game_key: &str, scope: &str, id: &str, visible: bool, cx: &mut Context<Self>) {
        self.edit_list(
            game_key,
            false,
            |list| {
                if list.paused_groups.contains(scope) {
                    false
                } else if visible {
                    list.hidden_fluffy_archives.remove(id)
                } else {
                    list.get(id).is_some_and(|entry| entry.components.is_some()) && list.hidden_fluffy_archives.insert(id.to_owned())
                }
            },
            cx,
        );
    }

    pub(crate) fn set_mods_enabled(&mut self, key: &str, ids: &[String], on: bool, cx: &mut Context<Self>) {
        self.edit_list(
            key,
            true,
            |list| {
                let selected: Vec<_> = heronite_mods::catalog::installed_mods(list)
                    .into_iter()
                    .filter(|m| ids.contains(&m.id()))
                    .map(|m| (m.id(), m.is_standalone(list).then(|| m.members()[0].1.id.clone())))
                    .collect();
                let mut changed = false;
                for (id, single) in selected {
                    changed |= if let Some(package) = single {
                        list.get_mut(&package).is_some_and(|m| m.set_enabled(on, true))
                    } else if on {
                        list.paused_groups.remove(&id)
                    } else {
                        list.paused_groups.insert(id)
                    };
                }
                changed
            },
            cx,
        );
    }

    pub(crate) fn set_group_paused(&mut self, game_key: &str, id: &str, paused: bool, cx: &mut Context<Self>) {
        self.edit_list(
            game_key,
            true,
            |list| if paused { list.paused_groups.insert(id.to_string()) } else { list.paused_groups.remove(id) },
            cx,
        );
    }

    pub(crate) fn save_loadout(&mut self, game_key: &str, name: String, cx: &mut Context<Self>) {
        self.edit_list(
            game_key,
            false,
            |list| {
                let loadout = heronite_mods::loadout::Loadout::capture(name, list);
                if let Some(old) = list.loadouts.iter_mut().find(|p| p.name.eq_ignore_ascii_case(&loadout.name)) {
                    *old = loadout;
                } else {
                    list.loadouts.push(loadout);
                }
                true
            },
            cx,
        );
    }

    pub(crate) fn apply_loadout(&mut self, game_key: &str, name: &str, cx: &mut Context<Self>) {
        self.edit_list(
            game_key,
            true,
            |list| {
                let Some(loadout) = list.loadouts.iter().find(|p| p.name == name).cloned() else { return false };
                loadout.apply(list);
                true
            },
            cx,
        );
    }

    pub(crate) fn remove_loadout(&mut self, game_key: &str, name: &str, cx: &mut Context<Self>) {
        self.edit_list(
            game_key,
            false,
            |list| {
                let count = list.loadouts.len();
                list.loadouts.retain(|p| p.name != name);
                count != list.loadouts.len()
            },
            cx,
        );
    }

    pub(crate) fn set_layers_enabled(&mut self, key: &str, ids: &std::collections::HashSet<LayerId>, on: bool, cx: &mut Context<Self>) {
        self.edit_list(key, true, |list| heronite_mods::layers::set_enabled(list, ids, on), cx);
    }

    pub(crate) fn move_layers(
        &mut self,
        key: &str,
        ids: &[LayerId],
        target: &[LayerId],
        after: bool,
        cx: &mut Context<Self>,
    ) -> Option<(Vec<LayerId>, Vec<LayerId>)> {
        let mut result = None;
        self.edit_list(
            key,
            true,
            |list| {
                let previous = order::installed_ids(list);
                if !order::move_layers(list, ids, target, after) {
                    return false;
                }
                result = Some((previous, list.layer_order.clone()));
                true
            },
            cx,
        );
        result
    }

    pub(crate) fn restore_order(&mut self, key: &str, current: &[LayerId], next: &[LayerId], cx: &mut Context<Self>) -> bool {
        self.edit_list(
            key,
            true,
            |list| {
                if order::installed_ids(list) != current
                    || next.len() != current.len()
                    || current.iter().collect::<std::collections::HashSet<_>>() != next.iter().collect()
                {
                    return false;
                }
                list.layer_order = next.to_vec();
                true
            },
            cx,
        )
    }

    pub(super) fn edit_rename(&mut self, game_key: &str, mod_id: &str, name: String, cx: &mut Context<Self>) {
        self.edit_list(
            game_key,
            false,
            |l| {
                let before = l.get(mod_id).map(|m| m.name.clone());
                store::rename_mod(l, mod_id, &name);
                l.get(mod_id).map(|m| m.name.clone()) != before
            },
            cx,
        );
    }

    pub(super) fn edit_plugin(&mut self, game_key: &str, plugin: &str, on: bool, cx: &mut Context<Self>) {
        let plugin = plugin.to_lowercase();
        self.edit_list(
            game_key,
            false,
            |l| {
                let at = l.disabled_plugins.iter().position(|p| p.eq_ignore_ascii_case(&plugin));
                match (on, at) {
                    (true, Some(i)) => {
                        l.disabled_plugins.remove(i);
                        true
                    }
                    (false, None) => {
                        l.disabled_plugins.push(plugin);
                        true
                    }
                    _ => false,
                }
            },
            cx,
        );
    }

    /// Runs `then` unless the game runs with its mods (a notice says why not).
    pub(super) fn unless_mounted(
        &mut self,
        game_key: &str,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let (root, game_dir, key) =
            (self.root.clone(), self.games.get(game_key).and_then(|g| g.info.game_dir.clone()), game_key.to_string());
        cx.spawn(async move |this, cx| {
            let refused = cx.background_spawn(async move { refuse_while_mounted(&root, game_dir.as_deref()) }).await;
            this.update(cx, |s, cx| match refused {
                Ok(()) => then(s, cx),
                Err(message) => cx.emit(ModsEvent::Notice { game_key: key, message, error: true }),
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn edit_remove(&mut self, game_key: &str, mod_id: &str, cx: &mut Context<Self>) {
        self.remove_downloads(game_key, vec![mod_id.to_string()], cx);
    }

    pub(crate) fn remove_downloads(&mut self, game_key: &str, ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(shared) = self.shared.get(game_key).cloned() else { return };
        let root = self.root.clone();
        let dirs = root.game(game_key);
        let game_dir = self.games.get(game_key).and_then(|game| game.info.game_dir.clone());
        let key = game_key.to_string();
        cx.spawn(async move |this, cx| {
            let (removed, errors) = cx
                .background_spawn(async move {
                    let _turn = locked(&shared.install);
                    let _io = shared.lock_io();
                    if let Err(message) = refuse_while_mounted(&root, game_dir.as_deref()) {
                        return (Vec::new(), vec![message]);
                    }
                    let mut snapshot = shared.list();
                    let mut removed = Vec::new();
                    let mut errors = Vec::new();
                    for id in ids {
                        let name = snapshot.get(&id).map(|entry| entry.download_name().to_string()).unwrap_or_else(|| id.clone());
                        match store::delete_mod(&dirs, &mut snapshot, &id) {
                            Ok(true) => removed.push(id),
                            Ok(false) => {}
                            Err(error) => errors.push(tr!("Could not delete the files of {name}: {error}", name = name, error = error)),
                        }
                    }
                    if !removed.is_empty() {
                        let (_, list) = shared.edit(|list| list.remove_entries(&removed));
                        if let Err(error) = store::save(&dirs, &list) {
                            errors.push(tr!("Could not save the list of mods: {error}", error = error));
                        }
                    }
                    (removed, errors)
                })
                .await;
            this.update(cx, |s, cx| {
                if !removed.is_empty() {
                    if let Some(flagged) = s.flagged.get_mut(&key) {
                        flagged.retain(|id| !removed.contains(id));
                    }
                    s.refresh_from_shared(&key, cx);
                }
                for message in errors {
                    s.notice(&key, message, true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn edit_links(&mut self, game_key: &str, links: GameLinks, cx: &mut Context<Self>) {
        let mut links = links;
        if let Some(folder) = links.mod_root.take() {
            match heronite_mods::install::normalize_install_folder(&folder) {
                Ok(folder) => links.mod_root = Some(folder),
                Err(error) => {
                    self.notice(game_key, error, true, cx);
                    return;
                }
            }
        }
        let root_changed = self.games.get(game_key).is_some_and(|g| g.list.links.mod_root != links.mod_root);
        if root_changed {
            let key = game_key.to_owned();
            self.unless_mounted(game_key, cx, move |service, cx| service.update_links(&key, links, true, cx));
        } else {
            self.update_links(game_key, links, false, cx);
        }
    }

    fn update_links(&mut self, game_key: &str, links: GameLinks, root_changed: bool, cx: &mut Context<Self>) {
        let new = links.clone();
        if !self.edit_list(
            game_key,
            false,
            |l| {
                let links = GameLinks { game_dir: l.links.game_dir.clone(), ..links };
                let changed = l.links != links;
                l.links = links;
                changed
            },
            cx,
        ) {
            return;
        }
        // A cleared link falls back to what the sites say; the profile follows.
        if let Some(game) = self.games.get_mut(game_key) {
            game.info.nexus_domain = new.nexus_domain.clone();
            game.info.thunderstore = new.thunderstore.clone();
            game.info.profile = Profile::of(&new, game.info.known);
        }
        if root_changed {
            let ids: Vec<_> = self.games[game_key]
                .list
                .mods
                .iter()
                .filter(|m| m.install_folder.is_none() && heronite_mods::providers::Zip::configurable(m))
                .map(|m| m.id.clone())
                .collect();
            if !ids.is_empty() {
                self.reinstall_downloads(game_key, ids, cx);
            }
        }
        self.find_links(game_key, false, cx);
    }

    pub(crate) fn set_game_dir(&mut self, game_key: &str, dir: Option<String>, cx: &mut Context<Self>) {
        let key = game_key.to_string();
        self.unless_mounted(game_key, cx, move |service, cx| {
            let Some(source) = service.sources.get(&key).cloned() else { return };
            let expected = dir.clone();
            let changed = service.edit_list(
                &key,
                false,
                |list| {
                    let changed = list.links.game_dir != dir;
                    list.links.game_dir = dir;
                    changed
                },
                cx,
            );
            if !changed {
                return;
            }
            let links = service.games[&key].list.links.clone();
            let paths = service.data_paths.clone();
            cx.spawn(async move |this, cx| {
                let facts = cx.background_spawn(async move { super::facts::resolve(&paths, &source, &links) }).await;
                this.update(cx, |service, cx| {
                    let Some(game) = service.games.get_mut(&key).filter(|game| game.list.links.game_dir == expected) else { return };
                    game.info.game_dir = facts.dir;
                    game.info.prefix = facts.prefix;
                    game.info.native = facts.native;
                    service.recheck(&key, cx);
                    cx.emit(ModsEvent::Changed { game_key: key });
                })
                .ok();
            })
            .detach();
        });
    }

    pub(super) fn empty_overwrite(&mut self, game_key: &str, cx: &mut Context<Self>) {
        let Some(shared) = self.shared.get(game_key).cloned() else { return };
        let (dirs, game_dir, key) =
            (self.root.game(game_key), self.games.get(game_key).and_then(|g| g.info.game_dir.clone()), game_key.to_string());
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    refuse_while_mounted(&root, game_dir.as_deref())?;
                    let _io = shared.lock_io();
                    overwrite::clear(&dirs).map_err(|e| tr!("Could not empty the overwrite folder: {error}", error = e))
                })
                .await;
            this.update(cx, |s, cx| {
                if let Err(message) = result {
                    cx.emit(ModsEvent::Notice { game_key: key.clone(), message, error: true });
                }
                s.recheck(&key, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn turn_overwrite_into_mod(&mut self, game_key: &str, name: String, cx: &mut Context<Self>) {
        let Some(shared) = self.shared.get(game_key).cloned() else { return };
        let (dirs, game_dir, key) =
            (self.root.game(game_key), self.games.get(game_key).and_then(|g| g.info.game_dir.clone()), game_key.to_string());
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    refuse_while_mounted(&root, game_dir.as_deref())?;
                    let _turn = loop {
                        if let Some(g) = shared.try_install() {
                            break g;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    };
                    let mut scratch = shared.list();
                    let id = {
                        let _io = shared.lock_io();
                        overwrite::into_mod(&dirs, &mut scratch, name.trim())?
                    };
                    let entry = scratch.get(&id).cloned().ok_or_else(|| tr!("The mod was not created").to_string())?;
                    shared.merge(entry, None);
                    shared.save(&dirs).map_err(|e| tr!("Could not save the list of mods: {error}", error = e))
                })
                .await;
            this.update(cx, |s, cx| {
                if let Err(message) = result {
                    cx.emit(ModsEvent::Notice { game_key: key.clone(), message, error: true });
                }
                s.refresh_from_shared(&key, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Deletes everything the mods root keeps for the game.
    pub(super) fn forget(&mut self, game_key: &str, cx: &mut Context<Self>) {
        let key = game_key.to_string();
        self.unless_mounted(game_key, cx, move |s, cx| s.forget_now(&key, cx));
    }

    fn forget_now(&mut self, game_key: &str, cx: &mut Context<Self>) {
        self.flagged.remove(game_key);
        let (root, key) = (self.root.clone(), game_key.to_string());
        let game_dir = self.games.get(game_key).and_then(|g| g.info.game_dir.clone());
        cx.spawn(async move |this, cx| {
            let k = key.clone();
            let result = cx.background_spawn(async move { store::forget_game(&root, &k, game_dir.as_deref()) }).await;
            this.update(cx, |s, cx| match result {
                Ok(()) => {
                    s.games.remove(&key);
                    s.shared.remove(&key);
                    s.counts.remove(&key);
                    cx.emit(ModsEvent::Changed { game_key: key });
                }
                Err(message) => cx.emit(ModsEvent::Notice { game_key: key, message, error: true }),
            })
            .ok();
        })
        .detach();
    }
}

/// While the mods are applied (the game runs with them: the overlay is mounted on Linux, the files are in its folder on Windows) the mods' files are in use and what the game writes is not in the overwrite folder yet: nothing of them is deleted, replaced or emptied.
pub(super) fn refuse_while_mounted(root: &ModsRoot, game_dir: Option<&std::path::Path>) -> Result<(), String> {
    if game_dir.is_some_and(|d| heronite_mods::deployment::in_use(root, d)) {
        return Err(tr!("The game is running with mods; close it first").to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{merge_installed, refuse_while_mounted, GameShared};
    use heronite_mods::{store, ModEntry, ModList, ModsRoot};

    fn entry(id: &str, enabled: bool) -> ModEntry {
        ModEntry { id: id.into(), name: id.into(), enabled, ..Default::default() }
    }

    #[test]
    fn a_new_mod_goes_last_and_a_replacement_keeps_place_and_switch() {
        let mut list = ModList::new("g", "G");
        list.mods = vec![entry("a", true), entry("b", false), entry("c", true)];
        merge_installed(&mut list, entry("d", true), None);
        assert_eq!(list.mods.iter().map(|m| m.id.as_str()).collect::<String>(), "abcd");
        merge_installed(&mut list, entry("b2", true), Some("b"));
        let ids: Vec<_> = list.mods.iter().map(|m| (m.id.as_str(), m.enabled)).collect();
        assert_eq!(ids, vec![("a", true), ("b2", false), ("c", true), ("d", true)]);
        merge_installed(&mut list, entry("e", true), Some("gone"));
        assert_eq!(list.mods.last().map(|m| m.id.as_str()), Some("e"));
        merge_installed(&mut list, entry("a", false), None);
        assert_eq!((list.mods[0].id.as_str(), list.mods[0].enabled), ("a", true));
        assert_eq!(list.mods.len(), 5);
    }

    #[test]
    fn edits_apply_to_the_shared_list_and_save_the_latest() {
        let t = tempfile::tempdir().unwrap();
        let root = ModsRoot::at(t.path());
        let shared = GameShared::new();
        assert!(!shared.is_loaded());
        let list = shared.ensure_loaded(&root, "g", "Game");
        assert_eq!((list.game_key.as_str(), list.title.as_str()), ("g", "Game"));
        shared.merge(entry("a", true), None);
        let (changed, copy) = shared.edit(|l| {
            if let Some(m) = l.get_mut("a") {
                m.enabled = false;
            }
            true
        });
        assert!(changed && !copy.mods[0].enabled);
        shared.save(&root.game("g")).unwrap();
        assert_eq!(store::load(&root.game("g")).mods.len(), 1);
        assert!(!store::load(&root.game("g")).mods[0].enabled);
    }

    #[cfg(not(windows))]
    #[test]
    fn nothing_is_deleted_while_the_game_runs_with_its_mods() {
        use heronite_mods::{deploy, tool};
        let nowhere = std::path::Path::new("/nonexistent");
        let Some(bin) = tool::find(nowhere).filter(|_| std::path::Path::new("/dev/fuse").exists() && tool::fusermount().is_some()) else {
            return;
        };
        let t = tempfile::tempdir().unwrap();
        let root = ModsRoot::at(t.path().join("mods"));
        let dirs = root.game("g");
        let game = t.path().join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(dirs.mod_dir("a")).unwrap();
        assert!(refuse_while_mounted(&root, Some(&game)).is_ok());
        assert!(refuse_while_mounted(&root, None).is_ok());
        let mount = deploy::mount(&bin, &dirs, &game, &[dirs.mod_dir("a")]).unwrap();
        let said = refuse_while_mounted(&root, Some(&game)).unwrap_err();
        assert_eq!(said, "The game is running with mods; close it first");
        drop(mount);
        assert!(refuse_while_mounted(&root, Some(&game)).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn nothing_is_deleted_while_the_game_runs_with_its_mods() {
        let t = tempfile::tempdir().unwrap();
        let root = ModsRoot::at(t.path().join("mods"));
        let dirs = root.game("g");
        let game = t.path().join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(dirs.mod_dir("a")).unwrap();
        std::fs::write(dirs.mod_dir("a").join("f.txt"), b"x").unwrap();
        assert!(refuse_while_mounted(&root, Some(&game)).is_ok());
        let deployed = heronite_mods::journal_deploy::deploy(&dirs, &game, &[dirs.mod_dir("a")]).unwrap();
        let said = refuse_while_mounted(&root, Some(&game)).unwrap_err();
        assert_eq!(said, "The game is running with mods; close it first");
        drop(deployed);
        assert!(refuse_while_mounted(&root, Some(&game)).is_ok());
    }
}
