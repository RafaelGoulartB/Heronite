use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use heronite_data::game_actions::{self, ActionKind, TrackBy};
use heronite_data::models::LocalGameMeta;
use heronite_data::{json_store, CollectionGame, DataPaths, Library};

use super::command::{self, at, Arguments, Run};
use crate::args::split_args_for;
use crate::emulators::EmulatorsFile;
use crate::native;
use crate::steam::SteamLocator;
use crate::{AdoptedGame, Probe, SystemProbe};

pub(super) struct Target {
    pub(super) game: AdoptedGame,
    pub(super) only_first: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hit {
    pub(super) slot: usize,
    pub(super) rom: Option<String>,
}

// None means the path is reserved or ambiguous. Never pick one by library order.
type Owners = HashMap<PathBuf, Option<usize>>;

fn claim(map: &mut Owners, path: PathBuf, slot: usize) {
    map.entry(path)
        .and_modify(|owner| {
            if *owner != Some(slot) {
                *owner = None;
            }
        })
        .or_insert(Some(slot));
}

#[derive(Default)]
struct Programs {
    files: Owners,
    folders: Owners,
}

impl Programs {
    fn folder(&mut self, slot: usize, path: &Path, home: &str) {
        for folder in folder_aliases(path, home) {
            claim(&mut self.folders, folder, slot);
        }
    }

    fn in_folder(&self, path: &Path) -> Option<Option<usize>> {
        if self.folders.is_empty() {
            return None;
        }
        let owner = path.ancestors().skip(1).find_map(|parent| self.folders.get(parent).copied())?;
        Some(owner.filter(|_| !crate::bystanders::outside_helper(&path.to_string_lossy())))
    }
}

/// An action that plays one game, or one that should not count (e.g. Game.exe -config).
struct Invocation {
    slot: Option<usize>,
    args: Vec<String>,
}

#[derive(Default)]
pub(super) struct Index {
    pub(super) targets: Vec<Target>,
    chosen: Programs,
    installs: Programs,
    excluded: HashSet<PathBuf>,
    packages: Owners,
    /// Programs or packages where the invocation, not just the path, selects the game.
    with_args: HashMap<PathBuf, Vec<Invocation>>,
    has_package_rules: bool,
    pub(super) scripts: bool,
    /// The same emulator runs many games. A ROM argument, never the emulator alone, identifies one.
    emulators: HashMap<PathBuf, HashMap<PathBuf, Option<Hit>>>,
}

fn path_key(path: &Path) -> PathBuf {
    if cfg!(windows) {
        path.to_string_lossy().replace('/', "\\").to_lowercase().into()
    } else {
        path.to_path_buf()
    }
}

fn aliases(path: &Path) -> impl Iterator<Item = PathBuf> {
    let key = path_key(path);
    let real = heronite_platform::disks::canonical(path).ok().map(|p| path_key(&p)).filter(|p| *p != key);
    std::iter::once(key).chain(real)
}

fn folder_aliases<'a>(path: &'a Path, home: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
    std::iter::once(path)
        .filter(|p| p.is_absolute())
        .flat_map(aliases)
        .filter(move |p| !crate::game_folder::generic_install(&p.to_string_lossy(), home))
}

impl Index {
    pub(super) fn load(paths: &DataPaths, steam: &SteamLocator) -> anyhow::Result<Self> {
        let library = Library::load_with(paths, true)?;
        let rules = game_actions::load_tracking(paths);
        let actions = game_actions::load(paths);
        let emulators: EmulatorsFile = json_store::read(&paths.emulators()).unwrap_or_default();
        let home = SystemProbe.home();
        let roots = std::cell::OnceCell::new();
        let steam_folder = |id: &str| SteamLocator::install_dir_in(roots.get_or_init(|| steam.library_roots()), id);
        let mut index = Self::default();
        let mut galaxy = Programs::default();
        let has_galaxy = library.games.iter().any(|g| g.installed && g.galaxy_release_key().is_some());
        let mut reserved = HashSet::new();
        let mut emulator_keys = HashMap::new();
        for game in &library.games {
            let tracking = rules.get(&game.key).cloned().unwrap_or_default();
            // A mirror must not bypass a store's explicit tracking choices,
            // even though the store will skip its automatic folder claim.
            let restricted = tracking.ignore_outside || tracking.by == TrackBy::Started || tracking.chosen().is_some();
            if has_galaxy && restricted && game.galaxy_release_key().is_none() {
                if game.store_installed() {
                    for dir in game.game.install.install_path.as_deref().into_iter().chain(game.game.other_installs()) {
                        reserved.extend(folder_aliases(Path::new(dir), &home));
                    }
                }
                if let Some(dir) = game.steam_installed_id().and_then(steam_folder) {
                    reserved.extend(folder_aliases(&dir, &home));
                }
            }
            if tracking.ignore_outside
                || game.is_software()
                || game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser"))
            {
                continue;
            }
            if !game.installed && tracking.chosen().is_none() {
                continue;
            }
            let slot = index.targets.len();
            index.targets.push(Target {
                game: AdoptedGame {
                    app_name: game.app_name.clone(),
                    runner: game.runner.clone(),
                    title: game.title.clone(),
                    outside: true,
                },
                only_first: tracking.by == TrackBy::Started,
            });
            if let Some(meta) = game.meta.as_deref().filter(|m| m.launch_kind == "emulator") {
                index.emulator(slot, meta, &emulators, tracking.chosen(), &mut emulator_keys);
                continue;
            }
            let config = heronite_data::game_config::game_overrides(paths, &game.app_name);
            let dir = game.game.install.install_path.as_deref();
            let actions = actions.get(&game.key).into_iter().flatten();
            for companion in crate::companions::parse(config.get(crate::companions::KEY)) {
                index.excluded.extend(aliases(Path::new(&companion.path)));
            }
            let windows = cfg!(windows) || game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("windows"));
            for action in actions {
                if tracking.chosen().is_some() && action.plays() {
                    continue;
                }
                let owner = action.plays().then_some(slot);
                match action.kind {
                    ActionKind::Program => {
                        if let Some(path) = at(dir, &action.target) {
                            index.program(owner, &path, &split_args_for(windows, &action.args));
                        }
                    }
                    ActionKind::Command => index.command(owner, dir, &action.target, &[]),
                    ActionKind::Open => {}
                }
            }
            if let Some(target) = tracking.chosen() {
                index.chosen(slot, Path::new(target), &home);
                continue;
            }
            if let Some(dir) = game.steam_installed_id().and_then(steam_folder) {
                index.installs.folder(slot, &dir, &home);
            }
            let args = config.get("launcherArgs").and_then(|v| v.as_str()).map(|s| split_args_for(windows, s)).unwrap_or_default();
            if game.store_installed() {
                if game.galaxy_release_key().is_some() {
                    if let Some(dir) = dir {
                        galaxy.folder(slot, Path::new(dir), &home);
                    }
                } else {
                    index.install(slot, game, &home, &args);
                }
            }
            if let Some(path) = config.get("targetExe").and_then(|p| p.as_str()).and_then(|p| at(dir, p)) {
                index.program(Some(slot), &path, &args);
            }
        }
        // A manually added game's executable may be several levels
        // below a real store installation. Keep the store's owner.
        galaxy.folders.retain(|folder, _| !folder.ancestors().any(|p| index.installs.folders.contains_key(p) || reserved.contains(p)));
        // Conversely, a loose Galaxy game can live above an installation
        // the user excluded. Stop that folder match at the excluded root.
        for folder in reserved {
            if galaxy.in_folder(&folder).is_some() {
                index.installs.folders.entry(folder).or_insert(None);
            }
        }
        index.installs.folders.extend(galaxy.folders);
        // A single game's optional launch flags can't affect a unique file match. Avoid
        // reading its command line at all unless an action excludes a particular invocation.
        index.with_args.retain(|key, rules| {
            let owner = index.installs.files.get(key).or_else(|| index.packages.get(key)).copied().flatten();
            owner.is_none() || rules.iter().any(|rule| rule.slot != owner)
        });
        // Don't inspect shell/interpreter arguments on a machine with no scripts to follow.
        index.scripts = !index.chosen.folders.is_empty()
            || !index.installs.folders.is_empty()
            || index
                .chosen
                .files
                .keys()
                .chain(index.installs.files.keys())
                .chain(index.with_args.keys())
                .chain(index.emulators.keys())
                .any(|p| script_path(p));
        Ok(index)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.chosen.files.is_empty()
            && self.chosen.folders.is_empty()
            && self.installs.files.is_empty()
            && self.installs.folders.is_empty()
            && self.packages.is_empty()
            && self.with_args.is_empty()
            && self.emulators.is_empty()
    }

    fn chosen(&mut self, slot: usize, path: &Path, home: &str) {
        if !path.is_absolute() {
            return;
        }
        if path.is_dir() {
            for folder in aliases(path).filter(|p| !crate::game_folder::generic_install(&p.to_string_lossy(), home)) {
                claim(&mut self.chosen.folders, folder, slot);
            }
        } else {
            for file in aliases(path) {
                claim(&mut self.chosen.files, file, slot);
            }
        }
    }

    fn program(&mut self, slot: Option<usize>, path: &Path, args: &[String]) {
        if !path.is_absolute() {
            return;
        }
        #[cfg(target_os = "linux")]
        if let Some(id) = command::exported(path) {
            self.register(slot, id.into(), args, true);
            return;
        }
        #[cfg(target_os = "linux")]
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("desktop")) {
            if let Some(entry) = heronite_platform::desktop_entry::read(path) {
                if let Some(mut words) = entry.argv() {
                    words.extend_from_slice(args);
                    self.argv(slot, entry.working_dir.as_deref(), &words);
                }
            }
            return;
        }
        if native::is_shortcut(&path.to_string_lossy()) {
            if let Some(shortcut) = native::read_shortcut(&path.to_string_lossy(), &SystemProbe) {
                let words: Vec<_> = std::iter::once(shortcut.program).chain(shortcut.args).chain(args.iter().cloned()).collect();
                self.argv(slot, shortcut.folder.as_deref(), &words);
            }
            return;
        }
        if args.is_empty() {
            for file in aliases(path) {
                self.register(slot, file, &[], false);
            }
        } else {
            let words: Vec<_> = std::iter::once(path.to_string_lossy().into_owned()).chain(args.iter().cloned()).collect();
            self.argv(slot, path.parent().and_then(Path::to_str), &words);
        }
    }

    fn command(&mut self, slot: Option<usize>, dir: Option<&str>, command: &str, args: &[String]) {
        let words = if cfg!(windows) { Some(split_args_for(true, command)) } else { shlex::split(command) };
        if let Some(mut words) = words {
            words.extend_from_slice(args);
            self.argv(slot, dir, &words);
        }
    }

    fn argv(&mut self, slot: Option<usize>, dir: Option<&str>, words: &[String]) {
        match command::parse(dir, words) {
            Some(Run::Package(id, args)) => self.register(slot, id.into(), args, true),
            Some(Run::File(path, args)) if path.is_absolute() => {
                for file in aliases(&path) {
                    self.register(slot, file, args, false);
                }
            }
            _ => {}
        }
    }

    fn register(&mut self, slot: Option<usize>, key: PathBuf, args: &[String], package: bool) {
        self.has_package_rules |= package;
        if !args.is_empty() {
            self.with_args.entry(key.clone()).or_default().push(Invocation { slot, args: args.to_vec() });
        }
        let Some(slot) = slot else {
            if args.is_empty() {
                self.excluded.insert(key);
            }
            return;
        };
        // A game's own graphics options may be missing when the user starts it directly.
        // Require the invocation only for shared hosts and non-game system tools.
        let identifies = args.iter().any(|a| !a.is_empty() && (!a.starts_with('-') || a.contains('=')));
        let system = key.starts_with("/usr") || key.starts_with("/bin") || key.parent().is_some_and(|p| p.ends_with("system32"));
        if command::shared(&key) || (identifies && (package || system)) {
            return;
        }
        if package {
            self.package(slot, &key.to_string_lossy());
        } else {
            claim(&mut self.installs.files, key, slot);
        }
    }

    fn package(&mut self, slot: usize, name: &str) {
        if let Some((family, _)) = name.split_once('!') {
            claim(&mut self.packages, family.to_lowercase().into(), slot);
        }
        claim(&mut self.packages, name.to_lowercase().into(), slot);
    }

    fn install(&mut self, slot: usize, game: &CollectionGame, home: &str, args: &[String]) {
        let info = &game.game;
        let meta = game.meta.as_deref();
        if game.is_xbox() {
            if let Some(aumid) = meta.and_then(|m| m.launcher_args.as_deref()).filter(|s| crate::xbox::valid_aumid(s)) {
                self.package(slot, aumid);
            }
        }
        let folder = info.install.install_path.as_deref();
        let mut has_program = false;
        let imported = meta
            .filter(|m| m.launch_kind == heronite_data::launchers::LAUNCH_KIND)
            .and_then(|m| m.extra.get(heronite_data::launchers::PROGRAM_KEY)?.as_str());
        if let Some((command, dir)) = heronite_data::sideload::command_of(info) {
            self.command(Some(slot), Some(dir), command, args);
            has_program = true;
        } else {
            let own = game.runner == "sideload" && game.client().is_none() && !game.is_xbox() && imported.is_none();
            for exe in
                [info.install.executable.as_deref(), meta.and_then(|m| m.remapped_executable.as_deref()), imported].into_iter().flatten()
            {
                if let Some(path) = at(folder, exe) {
                    self.program(Some(slot), &path, if own { args } else { &[] });
                    has_program = true;
                }
            }
        }
        // Battle.net keeps the three editions under the same root.
        if let Some(sub) = meta.and_then(wow_edition) {
            if let Some(folder) = folder.map(Path::new) {
                let already = folder.file_name().is_some_and(|name| name.eq_ignore_ascii_case(sub));
                self.installs.folder(slot, &if already { folder.to_path_buf() } else { folder.join(sub) }, home);
            }
            return;
        }
        // A hand-added executable can live right beside unrelated programs. Only a game's own
        // installation directory, never the inferred parent of a loose file, is a fallback.
        if !has_program
            || (!self.targets[slot].only_first
                && (game.runner != "sideload"
                    || game.client().is_some()
                    || game.is_xbox()
                    || meta.is_some_and(|m| m.launch_kind == heronite_data::launchers::LAUNCH_KIND)))
        {
            for dir in folder.into_iter().chain(info.other_installs()) {
                self.installs.folder(slot, Path::new(dir), home);
            }
        }
    }

    fn emulator(
        &mut self,
        slot: usize,
        meta: &LocalGameMeta,
        emulators: &EmulatorsFile,
        chosen: Option<&str>,
        cache: &mut HashMap<PathBuf, Vec<PathBuf>>,
    ) {
        let emulator = meta.emulator_id.as_deref().and_then(|id| emulators.get(id));
        let program = emulator.map(|e| e.executable.as_str()).filter(|p| !p.is_empty()).or(meta.remapped_executable.as_deref());
        let key = if let Some(path) = chosen.map(Path::new).filter(|p| p.is_absolute() && !p.is_dir()) {
            path.to_path_buf()
        } else if let Some(id) = emulator.filter(|e| e.launch_kind == "flatpak").and_then(|e| e.flatpak_id.as_deref()) {
            self.has_package_rules = true;
            PathBuf::from(id.to_lowercase())
        } else if let Some(path) = program.map(Path::new).filter(|p| p.is_absolute()) {
            path.to_path_buf()
        } else {
            return;
        };
        let keys = cache.entry(key).or_insert_with_key(|key| if key.is_absolute() { aliases(key).collect() } else { vec![key.clone()] });
        for key in keys.iter() {
            let roms = self.emulators.entry(key.clone()).or_default();
            for rom in meta.roms.iter().flatten() {
                let path = Path::new(&rom.path);
                if !path.is_absolute() {
                    continue;
                }
                let hit = Hit { slot, rom: Some(rom.path.clone()) };
                roms.entry(path_key(path))
                    .and_modify(|old| {
                        if old.as_ref() != Some(&hit) {
                            *old = None;
                        }
                    })
                    .or_insert(Some(hit));
            }
        }
    }

    pub(super) fn has_packages(&self) -> bool {
        !self.packages.is_empty() || self.has_package_rules
    }

    pub(super) fn identify(&self, path: &Path, package: Option<&str>, args: impl FnOnce() -> Arguments) -> Option<Hit> {
        let file = path_key(path);
        let package = package.map(|id| PathBuf::from(id.to_lowercase()));
        let hit = |slot, bundled| (!crate::bystanders::outside_client(&file.to_string_lossy(), bundled)).then_some(Hit { slot, rom: None });
        let roms = self.emulators.get(&file).or_else(|| package.as_ref().and_then(|id| self.emulators.get(id)));
        if let Some(roms) = roms {
            if crate::bystanders::outside_client(&file.to_string_lossy(), true) {
                return None;
            }
            let mut found = None;
            for arg in args().paths {
                if let Some(rom) = aliases(&arg).find_map(|key| roms.get(&key)) {
                    if found.is_some() && found != *rom {
                        return None;
                    }
                    found = Some(rom.clone()?);
                }
            }
            return found;
        }
        let rules = self.with_args.get(&file).or_else(|| package.as_ref().and_then(|id| self.with_args.get(id)));
        if let Some(candidates) = rules {
            let words = args().words;
            let mut matching = candidates.iter().filter(|rule| words.windows(rule.args.len()).any(|part| part == rule.args));
            if let Some(first) = matching.next() {
                let slot = first.slot?;
                if matching.any(|rule| rule.slot != Some(slot))
                    || self.excluded.contains(&file)
                    || crate::bystanders::outside_helper(&file.to_string_lossy())
                {
                    return None;
                }
                return hit(slot, false);
            }
        }
        if let Some(owner) = self.chosen.files.get(&file) {
            return owner.and_then(|slot| hit(slot, false));
        }
        if self.excluded.contains(&file) || package.as_ref().is_some_and(|id| self.excluded.contains(id)) {
            return None;
        }
        if let Some(owner) = self.chosen.in_folder(&file) {
            return owner.and_then(|slot| hit(slot, true));
        }
        // Windows can distinguish several games in one package. When it does, never let a
        // sibling app (e.g. the package's launcher) match the game's shared installation folder.
        if let Some(id) = package.as_deref() {
            if let Some((family, _)) = id.to_str().and_then(|s| s.split_once('!')) {
                if self.packages.contains_key(Path::new(family)) {
                    return self
                        .packages
                        .get(id)?
                        .filter(|_| !crate::bystanders::outside_helper(&file.to_string_lossy()))
                        .and_then(|slot| hit(slot, true));
                }
            }
        }
        if let Some(owner) = self.installs.files.get(&file) {
            return owner.and_then(|slot| hit(slot, self.installs.in_folder(&file) == Some(Some(slot))));
        }
        // Some GOG games ship their own DOSBox or ScummVM. Only that game's installation
        // or a user-chosen path can identify such a runtime without arguments.
        if let Some(owner) = self.installs.in_folder(&file) {
            return owner.and_then(|slot| hit(slot, true));
        }
        let owner = self.packages.get(&package?)?;
        owner.filter(|_| !crate::bystanders::outside_helper(&file.to_string_lossy())).and_then(|slot| hit(slot, true))
    }
}

fn script_path(path: &Path) -> bool {
    let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    #[cfg(target_os = "linux")]
    if path.is_absolute() && ext.is_empty() {
        return SystemProbe.read_head(&path.to_string_lossy(), 2).is_some_and(|b| b == b"#!");
    }
    matches!(ext.as_str(), "bat" | "cmd" | "ps1" | "vbs" | "js" | "py" | "pyw" | "jar" | "sh" | "bash" | "pl" | "lua" | "rb")
}

fn wow_edition(meta: &LocalGameMeta) -> Option<&'static str> {
    if meta.source != "battlenet" {
        return None;
    }
    match meta.store_game_id.as_deref()?.to_ascii_lowercase().as_str() {
        "wow" => Some("_retail_"),
        "wow_classic" | "wowc" => Some("_classic_"),
        "wow_classic_era" | "wow_wow_classic_era" => Some("_classic_era_"),
        _ => None,
    }
}
