use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use heronite_data::install_size::SizeCache;
use heronite_data::{game_config, json_store, CollectionGame, Library};
use serde_json::Value;

use crate::{games, Ctx, Group, Item, Kind, State};

const RECENT: Duration = Duration::from_secs(2 * 3600);

pub(crate) fn items(ctx: &Ctx, lib: &Library, listed: &[Item], walked: &SizeCache) -> Vec<Item> {
    let home = ctx.home_str();
    let global = game_config::load_global(&ctx.data_paths, &home);
    let mut roots: Vec<PathBuf> = [
        global.get("defaultInstallPath").and_then(Value::as_str).map(|s| game_config::expand_tilde(s, &home)),
        Some(game_config::default_install_dir(&home)),
        Some(format!("{home}/Games/Heroic")),
    ]
    .into_iter()
    .flatten()
    // The folders of the stores Heronite installs for (a client's games are the client's).
    .chain(heronite_data::store_folders::INSTALLED_BY_HERONITE.iter().filter_map(|s| heronite_data::store_folders::own(&global, s, &home)))
    .map(|s| PathBuf::from(s.trim_end_matches(std::path::is_separator)))
    .filter(|p| p.is_absolute() && p.is_dir())
    // A whole drive (`D:\`) is no games folder: everything else on it would show.
    .filter(|p| !cfg!(windows) || p.parent().is_some())
    .collect();
    roots.sort();
    roots.dedup();

    let mut installed_paths = Vec::new();
    #[cfg(target_os = "linux")]
    installed_paths.extend(xbox_folders(ctx));
    installed_paths.extend(lib.games.iter().filter(|g| g.installed).flat_map(|g| game_paths(g)));
    let mut known = installed_paths.clone();
    known.extend(listed.iter().flat_map(|i| i.paths.iter().cloned().chain([i.folder.clone()])));
    known.push(ctx.data_paths.root.clone());
    // What Lutris, Bottles, Faugus and the store clients keep is theirs, installed there or not.
    known.extend(heronite_data::launchers::managed_paths(&ctx.data_paths, &home).into_iter().map(|m| m.path));
    known.extend(json_paths(&Value::Object(global)));
    for file in [ctx.data_paths.rom_scanners(), ctx.data_paths.emulators(), ctx.data_paths.download_manager()] {
        if let Ok(v) = json_store::read_value(&file) {
            known.extend(json_paths(&v));
        }
    }
    // The folder an uninstalled game was in names what is left of it.
    let former: HashMap<PathBuf, String> =
        lib.games.iter().filter(|g| !g.installed).flat_map(|g| game_paths(g).into_iter().map(|p| (p, g.title.clone()))).collect();

    let mut out = Vec::new();
    for root in roots {
        // A games folder that is itself (inside) a game.
        if installed_paths.iter().any(|p| root.starts_with(p)) {
            continue;
        }
        for dir in candidates(&root) {
            if known.iter().any(|p| p.starts_with(&dir)) {
                continue;
            }
            let title = former
                .iter()
                .find(|(p, _)| p.starts_with(&dir))
                .map(|(_, t)| t.clone())
                .unwrap_or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            let size = walked.get(&dir);
            let mut item = Item::new(Group::Leftovers, Kind::Leftover, State::Unused, title, dir);
            item.size = size;
            item.needs_walk = size.is_none();
            out.push(item);
        }
    }
    out
}

fn game_paths(g: &CollectionGame) -> Vec<PathBuf> {
    let meta = g.meta.as_deref();
    [g.install_path(), g.game.install.install_path.as_deref(), g.game.install.executable.as_deref()]
        .into_iter()
        .flatten()
        .chain(g.game.other_installs())
        .chain(meta.and_then(|m| m.selected_rom_path.as_deref()))
        .chain(meta.and_then(|m| m.roms.as_ref()).into_iter().flatten().map(|r| r.path.as_str()))
        .map(|p| PathBuf::from(p.trim()))
        .filter(|p| p.is_absolute())
        .chain(games::install_dir(g))
        .collect()
}

// An interrupted Xbox download has no installed Collection entry yet.
// Its directory may also be nested inside a recipe's own folder.
#[cfg(target_os = "linux")]
fn xbox_folders(ctx: &Ctx) -> impl Iterator<Item = PathBuf> {
    use heronite_launch::xbox::pc;
    let root = pc::root(&ctx.data_paths);
    [pc::PENDING, pc::INSTALLED].into_iter().flat_map(move |name| fs::read_dir(root.join(name)).into_iter().flatten().flatten()).filter_map(
        |entry| {
            let path = entry.path();
            if path.extension()? != "json" || !entry.file_type().ok()?.is_file() {
                return None;
            }
            json_store::read_value(&path).ok()?["dir"].as_str().map(PathBuf::from).filter(|p| p.is_absolute())
        },
    )
}

/// A transfer may have started since the scan. Check the records again.
pub(crate) fn reserved(_ctx: &Ctx, dir: &Path) -> bool {
    #[cfg(target_os = "linux")]
    if xbox_folders(_ctx).any(|p| p.starts_with(dir) || dir.starts_with(p)) {
        return true;
    }
    itch_folder(dir)
}

/// The itch app owns its staging area and all folders with its metadata,
/// including downloads we cannot launch, unlinked games and unreadable
/// receipts. A library entry is not required for this protection.
fn itch_folder(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("downloads"))
        || !matches!(fs::symlink_metadata(dir.join(".itch")), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

fn candidates(root: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter(|e| !e.metadata().is_ok_and(|m| heronite_platform::disks::hidden(&m)))
        // Not followed: a link to a folder elsewhere is not this folder's.
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter(|p| fs::read_dir(p).is_ok_and(|mut d| d.next().is_some()))
        .filter(|p| old_enough(p) && !itch_folder(p))
        .collect();
    out.sort();
    out
}

pub(crate) fn old_enough(path: &Path) -> bool {
    let now = SystemTime::now();
    let changed = fs::metadata(path).and_then(|m| m.modified()).unwrap_or(now);
    now.duration_since(changed).unwrap_or_default() >= RECENT
}

fn json_paths(v: &Value) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        match v {
            Value::String(s) if Path::new(s).is_absolute() => out.push(PathBuf::from(s.trim_end_matches(std::path::is_separator))),
            Value::Array(a) => stack.extend(a),
            Value::Object(o) => stack.extend(o.values()),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn age(dir: &Path, when: SystemTime) {
        let mut open = fs::File::options();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            open.write(true).custom_flags(0x0200_0000);
        }
        #[cfg(unix)]
        open.read(true);
        open.open(dir).unwrap().set_modified(when).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn xbox_downloads_are_protected_even_after_scanning_an_empty_library() {
        use heronite_data::{game_config, AppPaths, DataPaths};
        use heronite_launch::xbox::pc;

        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(tmp.path().join("data"));
        let ctx = Ctx { home: tmp.path().into(), app: AppPaths::for_data(&paths), data_paths: paths, updating: false };
        let library = PathBuf::from(game_config::default_install_dir(&ctx.home_str()));
        let dir = library.join("bedrock/game");
        fs::create_dir_all(&dir).unwrap();
        age(&library.join("bedrock"), SystemTime::now() - Duration::from_secs(3 * 3600));
        let lib = Library::load(&ctx.data_paths).unwrap();
        let scan = || items(&ctx, &lib, &[], &SizeCache::default());
        let first = scan();
        assert_eq!(first[0].path(), library.join("bedrock"));
        for state in [pc::PENDING, pc::INSTALLED] {
            let record = pc::root(&ctx.data_paths).join(state).join("9NBLGGH2JHXJ.json");
            json_store::write(&record, &serde_json::json!({"dir":dir})).unwrap();
            assert!(scan().is_empty());
            assert!(reserved(&ctx, first[0].path()));
            fs::remove_file(record).unwrap();
        }
        assert_eq!(scan().len(), 1);
    }

    #[test]
    fn the_itch_apps_files_and_other_versions_are_never_leftovers() {
        use heronite_data::{store_folders, AppPaths, DataPaths};
        use serde_json::json;

        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(tmp.path().join("data"));
        let ctx = Ctx { home: tmp.path().into(), app: AppPaths::for_data(&paths), data_paths: paths, updating: false };
        let root = tmp.path().join("itch");
        store_folders::set(&ctx.data_paths, &ctx.home_str(), store_folders::ITCH, root.to_str()).unwrap();
        let old = SystemTime::now() - Duration::from_secs(3 * 3600);
        for name in ["main", "second", "unlinked", "not-playable", "downloads", "leftover"] {
            let folder = root.join(name);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("data"), b"data").unwrap();
            if matches!(name, "unlinked" | "not-playable") {
                fs::create_dir(folder.join(".itch")).unwrap();
            }
            age(&folder, old);
        }
        json_store::write(
            &ctx.data_paths.itch_library(),
            &json!({"__timestamp":{"library":"now"},"library":[{
                "runner":"itch","app_name":"7","title":"Game","is_installed":true,
                "install":{"install_path":root.join("main")},"heroniteOtherInstalls":[root.join("second")]
            }]}),
        )
        .unwrap();
        let lib = Library::load(&ctx.data_paths).unwrap();
        assert!(lib.get("itch_7").unwrap().store_installed());
        let found = items(&ctx, &lib, &[], &SizeCache::default());
        assert_eq!(found.iter().map(|i| i.path()).collect::<Vec<_>>(), [root.join("leftover")]);
        // A previous storage scan cannot remove a newly installed game.
        fs::create_dir(root.join("leftover/.itch")).unwrap();
        assert!(crate::remove(&ctx, &found[0]).is_err());
        assert!(root.join("leftover/data").is_file());
    }

    #[test]
    fn candidates_are_old_non_empty_folders() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        fs::create_dir_all(r.join("Old Game/saves")).unwrap();
        fs::create_dir_all(r.join("Empty")).unwrap();
        fs::create_dir_all(r.join(".hidden/x")).unwrap();
        fs::create_dir_all(r.join("System Volume Information/x")).unwrap();
        fs::write(r.join("file.txt"), "x").unwrap();
        assert!(candidates(r).is_empty());
        let old = SystemTime::now() - Duration::from_secs(3 * 3600);
        for d in ["Old Game", "Empty", ".hidden", "System Volume Information"] {
            age(&r.join(d), old);
        }
        #[cfg(windows)]
        {
            let out = std::process::Command::new("attrib").arg("+h").arg("+s").arg(r.join("System Volume Information")).output().unwrap();
            assert!(out.status.success());
            assert_eq!(candidates(r), [r.join("Old Game")]);
        }
        #[cfg(unix)]
        assert_eq!(candidates(r), [r.join("Old Game"), r.join("System Volume Information")]);
    }
}
