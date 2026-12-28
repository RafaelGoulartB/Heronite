//! Archives and folders into mods, in two phases: [`stage`] unpacks (so a
//! FOMOD installer can ask its questions), [`commit`] builds the mod folder.

mod place;
mod scan;
mod stage;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use heronite_i18n::tr;
use heronite_installer::engine::CANCELLED;

use crate::fluffy::{self, Payload, SourcePart};
use crate::fsutil::{entries, extension, remove_any};
use crate::games::{Kind, Profile};
use crate::model::{CopyRule, ModEntry, ModList, ModSource};
use crate::paths::{safe_name, GameDirs};
use crate::{layout, store};
use place::{components, resolve, Placer, Transfer};
pub(crate) use scan::scan;

pub use scan::{exe_dirs, is_proxy_dll, proxy_dlls, PROXY_DLLS};
pub use stage::{find_fomod, stage, sweep, Source, Staged};

/// Normalizes a user-selected game-relative directory. `.` selects the game folder itself.
pub fn normalize_install_folder(path: &str) -> Result<String, String> {
    let invalid = || tr!("Choose a folder inside the game folder.").to_string();
    if path.starts_with(['/', '\\']) || path.contains([':', '*', '?', '"', '<', '>', '|']) || path.chars().any(char::is_control) {
        return Err(invalid());
    }
    let parts = components(path).map_err(|_| invalid())?;
    if parts.iter().any(|part| part.ends_with(['.', ' '])) {
        return Err(invalid());
    }
    Ok(if parts.is_empty() { ".".into() } else { parts.join("/") })
}

/// The installed mod's files do not line up with the game: none of its
/// top-level names is a folder or file of the game folder, the first folder
/// of the game's mod folder, a marker of the game's tree, `BepInEx` or a
/// proxy DLL next to an executable, so the game will most likely not see
/// them.
pub fn looks_misplaced(mod_dir: &Path, game_dir: &Path, profile: &Profile) -> bool {
    let top = entries(mod_dir);
    if top.is_empty() {
        return false;
    }
    let game: HashSet<String> = entries(game_dir).into_iter().map(|(n, _)| n.to_lowercase()).collect();
    let first = profile.mod_root.split('/').next().unwrap_or("").to_lowercase();
    // A proxy DLL at the mod's root is next to an executable when the game
    // folder has one.
    let exe_at_root = || exe_dirs(game_dir).iter().any(String::is_empty);
    let fits = |(name, is_dir): &(String, bool)| {
        let lower = name.to_lowercase();
        game.contains(&lower)
            || (!first.is_empty() && lower == first)
            || profile.markers.iter().any(|m| m.eq_ignore_ascii_case(name))
            || (!is_dir && profile.paks.is_some() && fluffy::paks::is_pak(name))
            || (*is_dir && lower == "bepinex")
            || (!is_dir && is_proxy_dll(name) && exe_at_root())
    };
    !top.iter().any(fits)
}

/// What goes where.
pub enum Plan {
    /// [`layout::auto`] decides.
    Auto,
    /// The FOMOD wizard's result: sources relative to [`Staged::fomod`],
    /// destinations relative to the mod root of the game (`Data`).
    Rules(Vec<CopyRule>),
    /// Independent, game-relative file trees from a Fluffy package.
    Fluffy(Vec<SourcePart>),
}

pub struct InstallCtx<'a> {
    pub dirs: &'a GameDirs,
    /// The game's folder, read for the spelling of its folders; never written.
    pub game_dir: Option<&'a Path>,
    pub profile: &'a Profile,
}

struct Job {
    source: String,
    destination: String,
    priority: i64,
}

/// Builds `mods/<id>` from `staged` and adds `entry` to the list (saved).
pub fn commit(
    ctx: &InstallCtx,
    list: &mut ModList,
    staged: &Staged,
    plan: Plan,
    mut entry: ModEntry,
    replace: Option<&str>,
    cancel: &AtomicBool,
) -> Result<String, String> {
    entry.install_folder = entry.install_folder.as_deref().map(normalize_install_folder).transpose()?;
    let id = pick_id(list, &entry, replace);
    let mods_dir = ctx.dirs.mods_dir();
    let partial = mods_dir.join(format!("{id}.partial"));
    fs::create_dir_all(&mods_dir).map_err(|e| format!("{}: {e}", mods_dir.display()))?;
    remove_any(&partial).map_err(|e| format!("{}: {e}", partial.display()))?;
    fs::create_dir(&partial).map_err(|e| format!("{}: {e}", partial.display()))?;

    let previous = replace.and_then(|old| list.get(old)).or_else(|| list.get(&id));
    let plan = match plan {
        // An old multi-option install does not record which option was used.
        // Keep its original placement on reinstall.
        Plan::Fluffy(parts)
            if previous.is_some_and(|mod_entry| mod_entry.fluffy.is_none())
                && parts.iter().filter(|part| !part.part.dummy).take(2).count() != 1 =>
        {
            Plan::Auto
        }
        plan => plan,
    };
    let seeds = spelling_seeds(ctx, list, &[replace.unwrap_or(""), &id]);
    let scanned = match plan {
        Plan::Fluffy(parts) => build_fluffy(ctx, staged, parts, &mut entry, &partial, seeds, cancel),
        plan => build(ctx, staged, plan, &entry, &partial, seeds, cancel).and_then(|()| {
            entry.fluffy = None;
            let exe_dirs = ctx.game_dir.map(scan::exe_dirs).unwrap_or_default();
            let found = scan(&partial, (ctx.profile.kind == Kind::Bethesda).then_some(ctx.profile.mod_root.as_str()), &exe_dirs);
            // A Thunderstore modpack is only a manifest: it stays in the list so
            // its dependencies keep meaning.
            if found.files == 0 && !matches!(entry.source, ModSource::Thunderstore { .. }) {
                Err(tr!("The archive has no files to install").to_string())
            } else {
                Ok(found)
            }
        }),
    };
    let found = match scanned {
        Ok(f) => f,
        Err(e) => {
            let _ = remove_any(&partial);
            return Err(e);
        }
    };

    entry.name = if entry.name.trim().is_empty() { id.clone() } else { entry.name.trim().to_string() };
    entry.id = id.clone();
    entry.installed_at = store::now_rfc3339();
    entry.files = found.files;
    entry.size = found.size;
    entry.plugins = found.plugins;
    entry.dll_overrides = found.dll_overrides;
    put_in_place(ctx.dirs, list, &partial, entry, replace)?;
    Ok(id)
}

fn pick_id(list: &ModList, entry: &ModEntry, replace: Option<&str>) -> String {
    let wanted = entry.id.trim();
    if !wanted.is_empty() {
        let id = safe_name(wanted);
        return if list.get(&id).is_none() || replace == Some(id.as_str()) { id } else { store::unique_id(list, wanted) };
    }
    match replace {
        Some(old) => old.to_string(),
        None => store::unique_id(list, &entry.name),
    }
}

fn spelling_seeds(ctx: &InstallCtx, list: &ModList, except: &[&str]) -> Vec<PathBuf> {
    let mods = list
        .mods
        .iter()
        .filter(|m| !except.contains(&m.id.as_str()))
        .flat_map(fluffy::layers)
        .map(|layer| layer.path(ctx.dirs))
        .filter(|d| d.is_dir());
    ctx.game_dir.map(Path::to_path_buf).into_iter().chain(mods).collect()
}

fn build_fluffy(
    ctx: &InstallCtx,
    staged: &Staged,
    sources: Vec<SourcePart>,
    entry: &mut ModEntry,
    into: &Path,
    mut seeds: Vec<PathBuf>,
    cancel: &AtomicBool,
) -> Result<scan::Scan, String> {
    let exe_dirs = ctx.game_dir.map(scan::exe_dirs).unwrap_or_default();
    let mut parts = Vec::new();
    let mut total = scan::Scan::default();
    for (index, SourcePart { mut part, payload, preview }) in sources.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.to_string());
        }
        let dir = fluffy::part_dir(into, index);
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if let Some(preview) = preview {
            if let Err(error) = copy_preview(&preview, &dir, &mut part) {
                log::warn!("mods: couldn't import the preview of {}: {error}", part.name);
            }
        }
        if !part.dummy {
            let files = dir.join("files");
            fs::create_dir(&files).map_err(|e| format!("{}: {e}", files.display()))?;
            match payload {
                Payload::Automatic => build(ctx, staged, Plan::Auto, entry, &files, seeds.clone(), cancel)?,
                Payload::Relative { root, entries } => {
                    let mut placer = Placer::new(&files, seeds.clone(), Transfer::Copy, cancel);
                    for name in entries {
                        let Some((source, is_dir)) = resolve(&root, &name)? else { continue };
                        placer.place(&source, is_dir, &components(&name)?)?;
                    }
                }
            }
            let found = scan(&files, None, &exe_dirs);
            if found.files == 0 {
                return Err(tr!("The Fluffy mod {name} has no files to install", name = part.name.clone()));
            }
            part.dll_overrides = found.dll_overrides;
            total.files += found.files;
            total.size += found.size;
            seeds.push(files);
        }
        parts.push(part);
    }
    if let [part] = parts.as_slice() {
        if matches!(entry.source, ModSource::File) && entry.id.is_empty() && entry.fluffy.is_none() {
            entry.name.clone_from(&part.name);
        }
        entry.author = entry.author.take().or_else(|| part.author.clone());
        entry.summary = entry.summary.take().or_else(|| part.description.clone());
        entry.version = entry.version.take().or_else(|| part.version.clone());
    }
    entry.fluffy = Some(parts);
    Ok(total)
}

fn copy_preview(source: &Path, dir: &Path, part: &mut fluffy::Part) -> image::ImageResult<()> {
    if source.metadata()?.len() > 16 * 1024 * 1024 {
        return Ok(());
    }
    let mut ext = extension(source.to_str().unwrap_or_default());
    if ext == "tga" {
        let mut reader = image::ImageReader::open(source)?;
        reader.set_format(image::ImageFormat::Tga);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(48 * 1024 * 1024);
        reader.limits(limits);
        reader.decode()?.save(dir.join("preview.png"))?;
        ext = "png".into();
    } else {
        fs::copy(source, dir.join(format!("preview.{ext}")))?;
    }
    part.screenshot = Some(ext);
    Ok(())
}

pub fn entry_looks_misplaced(entry: &ModEntry, dirs: &GameDirs, game_dir: &Path, profile: &Profile) -> bool {
    if entry.fluffy.is_some() {
        // The package specifies explicit game-relative paths, including
        // directories the game may only create once the mod is loaded.
        return false;
    }
    let mut profile = profile.clone();
    if let Some(folder) = entry.install_folder.as_ref().filter(|_| entry.fomod.is_none()) {
        profile.mod_root.clone_from(folder);
    }
    looks_misplaced(&dirs.mod_dir(&entry.id), game_dir, &profile)
}

fn build(
    ctx: &InstallCtx,
    staged: &Staged,
    plan: Plan,
    entry: &ModEntry,
    into: &Path,
    seeds: Vec<PathBuf>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let (src_root, rules, mode) = match plan {
        Plan::Auto => {
            let rules = match entry.install_folder.as_deref() {
                Some(folder) => layout::custom(&staged.root, ctx.profile, ctx.game_dir, folder),
                None => layout::auto(&staged.root, ctx.profile, ctx.game_dir, &entry.source),
            };
            (staged.root.as_path(), rules, if staged.owned { Transfer::Move } else { Transfer::Copy })
        }
        Plan::Rules(rules) => {
            let root = staged.fomod.as_deref().unwrap_or(&staged.root);
            let rules =
                rules.into_iter().map(|r| CopyRule { destination: join_root(&ctx.profile.mod_root, &r.destination), ..r }).collect();
            (root, rules, if staged.owned { Transfer::Link } else { Transfer::Copy })
        }
        Plan::Fluffy(_) => unreachable!("Fluffy parts are built separately"),
    };
    let mut jobs: Vec<Job> =
        rules.into_iter().map(|r| Job { source: r.source, destination: r.destination, priority: r.priority }).collect();
    jobs.sort_by_key(|j| j.priority);

    let mut placer = Placer::new(into, seeds, mode, cancel);
    for job in &jobs {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.to_string());
        }
        let Some((src, is_dir)) = resolve(src_root, &job.source)? else {
            log::info!("mods: skipping {}: not in the archive", job.source);
            continue;
        };
        let mut dest = components(&job.destination)?;
        let names_the_file = job.destination.is_empty() || job.destination.ends_with(['/', '\\']);
        if !is_dir && names_the_file {
            dest.push(src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        }
        placer.place(&src, is_dir, &dest)?;
    }
    Ok(())
}

fn join_root(mod_root: &str, destination: &str) -> String {
    let dest = destination.trim_start_matches(['/', '\\']);
    match (mod_root.is_empty(), dest.is_empty()) {
        (true, _) => dest.to_string(),
        (false, true) => format!("{mod_root}/"),
        (false, false) => format!("{mod_root}/{dest}"),
    }
}

fn put_in_place(dirs: &GameDirs, list: &mut ModList, partial: &Path, entry: ModEntry, replace: Option<&str>) -> Result<(), String> {
    let final_dir = dirs.mod_dir(&entry.id);
    let displaced = final_dir.with_file_name(format!("{}.replaced", entry.id));
    let fail = |e: std::io::Error, p: &Path| format!("{}: {e}", p.display());
    let _ = remove_any(&displaced);
    let had_old = final_dir.symlink_metadata().is_ok();
    if had_old {
        fs::rename(&final_dir, &displaced).map_err(|e| fail(e, &final_dir))?;
    }
    if let Err(e) = fs::rename(partial, &final_dir) {
        if had_old {
            let _ = fs::rename(&displaced, &final_dir);
        }
        let _ = remove_any(partial);
        return Err(fail(e, &final_dir));
    }

    let backup = list.clone();
    list.put_installed(entry, replace);
    if let Err(e) = store::save(dirs, list) {
        *list = backup;
        let _ = remove_any(&final_dir);
        if had_old {
            let _ = fs::rename(&displaced, &final_dir);
        }
        return Err(fail(e, &dirs.list_file()));
    }
    let _ = remove_any(&displaced);
    if let Some(old) = replace.filter(|r| dirs.mod_dir(r) != final_dir) {
        if let Err(e) = remove_any(&dirs.mod_dir(old)) {
            log::warn!("mods: could not remove the replaced mod {old}: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::find;
    use crate::model::GameLinks;
    use crate::paths::ModsRoot;
    use std::path::PathBuf;

    struct Env {
        _t: tempfile::TempDir,
        dirs: GameDirs,
        game: PathBuf,
        src: PathBuf,
        profile: Profile,
    }

    fn put(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn env(steam_id: &str) -> Env {
        let t = tempfile::tempdir().unwrap();
        let dirs = ModsRoot::at(t.path().join("mods")).game("g");
        let game = t.path().join("game");
        put(game.join("Data/Textures/old.dds"), "game");
        put(game.join("Data/Skyrim.esm"), "game");
        let src = t.path().join("src");
        fs::create_dir_all(&src).unwrap();
        let profile = Profile::of(&GameLinks::default(), find(Some(steam_id), ""));
        Env { _t: t, dirs, game, src, profile }
    }

    impl Env {
        fn ctx(&self) -> InstallCtx<'_> {
            InstallCtx { dirs: &self.dirs, game_dir: Some(&self.game), profile: &self.profile }
        }
        fn folder(&self) -> Staged {
            Staged { root: self.src.clone(), owned: false, fomod: find_fomod(&self.src) }
        }
        fn files(&self, id: &str) -> Vec<String> {
            let mut v = Vec::new();
            crate::fsutil::walk_files(&self.dirs.mod_dir(id), &mut |rel, _| v.push(rel.to_string()));
            v.sort();
            v
        }
    }

    fn entry(name: &str) -> ModEntry {
        ModEntry { name: name.into(), enabled: true, ..Default::default() }
    }

    const SKYRIM: &str = "489830";
    static NO: AtomicBool = AtomicBool::new(false);

    #[test]
    fn install_folders_are_relative_to_the_game() {
        assert_eq!(normalize_install_folder("reframework\\autorun/").unwrap(), "reframework/autorun");
        assert_eq!(normalize_install_folder(".").unwrap(), ".");
        for path in ["/tmp", "../mods", "mods/../other", "C:\\Game", "\\\\server\\Game", "mods/.. /other"] {
            assert!(normalize_install_folder(path).is_err(), "accepted {path}");
        }
    }

    #[test]
    fn world_fluffy_options_keep_nativepc_and_root_loader_files() {
        let e = env("582010");
        let mut list = ModList::new("g", "Monster Hunter: World");
        assert!(fluffy::supported(Some("582010"), &list.title));
        assert!(e.profile.paks.is_none());
        put(e.src.join("Pack/Base/modinfo.ini"), "Name=Armor\nAuthor=Hunter\nVersion=2");
        put(e.src.join("Pack/Base/nativePC/pl/armor.mod3"), "base");
        put(e.src.join("Pack/Base/loader.dll"), "loader");
        put(e.src.join("Pack/Color/modinfo.ini"), "Name=Blue\nAddonFor=Armor");
        put(e.src.join("Pack/Color/nativePC/pl/armor.tex"), "blue");
        let parts = fluffy::discover(&e.src, "Pack").unwrap();
        let id = commit(&e.ctx(), &mut list, &e.folder(), Plan::Fluffy(parts), entry("Pack"), None, &NO).unwrap();
        let groups = fluffy::groups(&list);
        assert_eq!(groups.len(), 1);
        let rows = &groups[0].rows;
        assert_eq!(rows[0].part.author.as_deref(), Some("Hunter"));
        assert_eq!(rows[0].part.version.as_deref(), Some("2"));
        assert_eq!((rows[1].part.name.as_str(), rows[1].depth), ("Blue", 1));
        assert!(fluffy::select_part(&mut list, &id, "Pack/Base", true));
        assert!(fluffy::select_part(&mut list, &id, "Pack/Color", true));
        let layers: Vec<_> = fluffy::enabled_layers(&list).iter().map(|layer| layer.path(&e.dirs)).collect();
        let deployed = crate::journal_deploy::deploy(&e.dirs, &e.game, &layers).unwrap();
        assert_eq!(fs::read(e.game.join("nativePC/pl/armor.mod3")).unwrap(), b"base");
        assert_eq!(fs::read(e.game.join("nativePC/pl/armor.tex")).unwrap(), b"blue");
        assert_eq!(fs::read(e.game.join("loader.dll")).unwrap(), b"loader");
        assert!(!e.game.join("modinfo.ini").exists());
        assert!(!e.game.join("pak_mods").exists());
        deployed.restore().unwrap();
    }

    #[test]
    fn fluffy_bundle_choices_previews_and_presets_survive_reinstallation() {
        let e = env("1446780");
        put(e.game.join("natives/STM/model.tex"), "original");
        put(e.src.join("Pack/Costumes/ModInfo.INI"), "Name=Costumes\nNameAsBundle=Costume options\nDummyMod=True");
        put(e.src.join("Pack/Blue/modinfo.ini"), "Name=Blue\nAddonFor=Costumes\nScreenshot=Blue.tga\nDescription=One\\nTwo");
        put(e.src.join("Pack/Blue/natives/stm/model.tex"), "blue");
        image::RgbImage::from_pixel(2, 2, image::Rgb([0, 0, 255])).save(e.src.join("Pack/Blue/Blue.tga")).unwrap();
        put(e.src.join("Pack/Red/modinfo.ini"), "Name=Red\nAddonFor=Costumes\nRequires=Core\nMenuPriority=5");
        put(e.src.join("Pack/Red/natives/STM/model.tex"), "red");
        image::RgbImage::from_pixel(2, 2, image::Rgb([255, 0, 0])).save(e.src.join("Pack/Red/screenshot.png")).unwrap();
        let source = if heronite_installer::exec::which_any(&["zip"]).is_some()
            && heronite_installer::exec::which_any(&["unzip", "7z", "7za", "7zz", "bsdtar"]).is_some()
        {
            let zip = e._t.path().join("costumes.zip");
            let status = std::process::Command::new("zip").args(["-qr"]).arg(&zip).arg("Pack").current_dir(&e.src).status().unwrap();
            assert!(status.success());
            Source::Archive(zip)
        } else {
            Source::Folder(e.src.clone())
        };
        let staged = stage(&e.dirs, &source, &NO).unwrap();
        let mut list = ModList::new("g", "Rise");
        let plan = || Plan::Fluffy(fluffy::discover(&staged.root, "Costume archive").unwrap());
        let id = commit(&e.ctx(), &mut list, &staged, plan(), entry("Pack"), None, &NO).unwrap();
        assert_eq!(fluffy::enabled_layers(&list).len(), 0, "options start off");
        let groups = fluffy::groups(&list);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].name, "Costume options");
        assert_eq!(
            groups[0].rows.iter().map(|row| (row.part.name.as_str(), row.depth)).collect::<Vec<_>>(),
            [("Costumes", 0), ("Red", 1), ("Blue", 1)]
        );
        for row in &groups[0].rows[1..] {
            let preview = row.part.preview(&e.dirs, &id, row.index).unwrap();
            assert_eq!(image::open(preview).unwrap().width(), 2);
        }
        let package = list.get_mut(&id).unwrap();
        assert_eq!(package.fluffy.as_ref().unwrap()[0].description.as_deref(), Some("One\nTwo"));
        assert!(fluffy::select(package, "Pack/Blue", true));
        assert!(fluffy::select(package, "Pack/Red", true));
        let chosen = fluffy::enabled_layers(&list);
        assert_eq!(chosen.iter().map(|layer| layer.name()).collect::<Vec<_>>(), ["Blue"], "Red requires Core");
        let selected = chosen[0].path(&e.dirs);
        assert_eq!(fs::read_to_string(selected.join("natives/STM/model.tex")).unwrap(), "blue");
        assert!(!selected.join("modinfo.ini").exists());
        assert!(!selected.join("Blue.tga").exists());

        list.mods.push(ModEntry { id: "core".into(), ..entry("Core") });
        fs::create_dir_all(e.dirs.mod_dir("core")).unwrap();
        assert_eq!(fluffy::enabled_layers(&list).iter().map(|layer| layer.name()).collect::<Vec<_>>(), ["Blue", "Red", "Core"]);
        list.loadouts.push(crate::loadout::Loadout::capture("Costumes".into(), &list));
        let next = ModEntry { id: "pack-v2".into(), ..entry("Pack") };
        let new_id = commit(&e.ctx(), &mut list, &staged, plan(), next, Some(&id), &NO).unwrap();
        assert!(!e.dirs.mod_dir(&id).exists());
        assert_eq!(store::load(&e.dirs), list);
        let package = list.get_mut(&new_id).unwrap();
        assert!(fluffy::select(package, "Pack/Blue", false));
        assert!(fluffy::select(package, "Pack/Blue", true));
        assert_eq!(fluffy::enabled_layers(&list).iter().map(|layer| layer.name()).collect::<Vec<_>>(), ["Red", "Blue", "Core"]);
        let saved = list.loadouts[0].clone();
        saved.apply(&mut list);
        let paths = fluffy::enabled_layers(&list).iter().map(|layer| layer.path(&e.dirs)).collect::<Vec<_>>();
        let layer_files = crate::journal_deploy::deploy(&e.dirs, &e.game, &paths).unwrap();
        assert_eq!(fs::read_to_string(e.game.join("natives/STM/model.tex")).unwrap(), "red");
        layer_files.restore().unwrap();
        assert_eq!(fs::read_to_string(e.game.join("natives/STM/model.tex")).unwrap(), "original");
    }

    #[test]
    fn bundled_preview_headers_are_visible_without_installable_layers() {
        let e = env("1446780");
        put(e.src.join("Info/modinfo.ini"), "Name=-0- Basic files\nNameAsBundle=Armor\nScreenshot=cover.png");
        image::RgbImage::new(2, 2).save(e.src.join("Info/cover.png")).unwrap();
        put(e.src.join("Helm/modinfo.ini"), "Name=-1- Helm 01\nNameAsBundle=Armor");
        put(e.src.join("Helm/natives/STM/model.tex"), "armor");

        let mut list = ModList::new("g", "Rise");
        let plan = || Plan::Fluffy(fluffy::discover(&e.src, "Armor").unwrap());
        let first = commit(&e.ctx(), &mut list, &e.folder(), plan(), entry("Natural"), None, &NO).unwrap();
        let second = commit(&e.ctx(), &mut list, &e.folder(), plan(), entry("Origin"), None, &NO).unwrap();
        assert!(fluffy::select_part(&mut list, &first, "Helm", true));
        assert!(!fluffy::select_part(&mut list, &first, "Info", true));
        list.hidden_fluffy_archives.insert(first.clone());
        store::save(&e.dirs, &list).unwrap();
        let saved = store::load(&e.dirs);
        assert!(saved.hidden_fluffy_archives.contains(&first));
        let groups = fluffy::groups(&saved);
        assert_eq!(groups.len(), 1);
        let rows = &groups[0].rows;
        assert_eq!(
            rows.iter().map(|row| row.part.name.as_str()).collect::<Vec<_>>(),
            ["-0- Basic files", "-0- Basic files", "-1- Helm 01", "-1- Helm 01"]
        );
        for (row, id) in rows.iter().zip([&first, &second]) {
            assert!(row.part.dummy);
            assert!(row.part.preview(&e.dirs, id, row.index).unwrap().is_file());
            assert!(!fluffy::part_dir(&e.dirs.mod_dir(id), row.index).join("files").exists());
        }
        let visible = fluffy::filter_rows(rows, |row| !saved.hidden_fluffy_archives.contains(&row.entry.id));
        assert_eq!(visible.iter().map(|row| row.entry.id.as_str()).collect::<Vec<_>>(), [second.as_str(), second.as_str()]);
        let layers = fluffy::enabled_layers(&saved);
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].name(), "-1- Helm 01");
        assert_eq!(layers[0].entry.id, first);
    }

    #[test]
    fn an_archive_with_only_a_preview_keeps_automatic_file_placement() {
        let mut e = env("1446780");
        e.profile.mod_root = "CustomMods".into();
        put(e.src.join("Loose Pack 1.0/custom.bin"), "ordinary loose file");
        image::RgbImage::new(2, 2).save(e.src.join("screenshot.png")).unwrap();

        let mut list = ModList::new("g", "Rise");
        let legacy = commit(&e.ctx(), &mut list, &e.folder(), Plan::Auto, entry("Automatic"), None, &NO).unwrap();
        let parts = fluffy::discover(&e.src, "With preview").unwrap();
        let imported = commit(&e.ctx(), &mut list, &e.folder(), Plan::Fluffy(parts), entry("With preview"), None, &NO).unwrap();
        let layer = fluffy::layers(list.get(&imported).unwrap()).next().unwrap();
        let (_, part) = layer.part.expect("the package preview is available in Mods");
        assert!(part.preview(&e.dirs, &imported, 0).unwrap().is_file());
        let file = Path::new("CustomMods/Loose Pack 1.0/custom.bin");
        assert_eq!(fs::read(e.dirs.mod_dir(&legacy).join(file)).unwrap(), b"ordinary loose file");
        assert_eq!(fs::read(layer.path(&e.dirs).join(file)).unwrap(), b"ordinary loose file");
    }

    #[test]
    fn legacy_reinstall_keeps_enabled_downloads_and_saved_choices() {
        let e = env("1446780");
        put(e.src.join("modinfo.ini"), "Name=Variant A\nNameAsBundle=Variants");
        put(e.src.join("natives/STM/model.tex"), "variant");
        let mut list = ModList::new("g", "Rise");
        let id = commit(&e.ctx(), &mut list, &e.folder(), Plan::Auto, entry("Old variant"), None, &NO).unwrap();
        list.loadouts.push(crate::loadout::Loadout::capture("Enabled".into(), &list));
        list.get_mut(&id).unwrap().enabled = false;
        list.loadouts.push(crate::loadout::Loadout::capture("Disabled".into(), &list));
        list.get_mut(&id).unwrap().enabled = true;

        let parts = fluffy::discover(&e.src, "Variant A").unwrap();
        let existing = list.get(&id).unwrap().clone();
        let id = commit(&e.ctx(), &mut list, &e.folder(), Plan::Fluffy(parts), existing, Some(&id), &NO).unwrap();
        assert_eq!(list.get(&id).unwrap().name, "Old variant");
        let enabled = |list: &ModList| list.enabled().any(|entry| entry.id == id);
        assert!(enabled(&list), "the enabled mod must stay in the overlay after reinstall");
        let saved = store::load(&e.dirs);
        saved.loadouts[1].apply(&mut list);
        assert!(!enabled(&list));
        saved.loadouts[0].apply(&mut list);
        assert!(enabled(&list), "a loadout made before the conversion still enables the mod");
    }

    #[test]
    fn legacy_multi_part_reinstall_keeps_its_existing_layout() {
        let e = env("1446780");
        for part in ["Blue", "Red"] {
            put(e.src.join(part).join("modinfo.ini"), &format!("Name={part}\nNameAsBundle=Colors"));
            put(e.src.join(part).join("natives/STM/model.tex"), part);
        }
        let mut list = ModList::new("g", "Rise");
        let id = commit(&e.ctx(), &mut list, &e.folder(), Plan::Auto, entry("Old archive"), None, &NO).unwrap();
        let original = e.files(&id);
        let parts = fluffy::discover(&e.src, "Colors").unwrap();
        assert_eq!(parts.len(), 2);
        let id = commit(&e.ctx(), &mut list, &e.folder(), Plan::Fluffy(parts), entry("Old archive"), Some(&id), &NO).unwrap();
        assert_eq!(e.files(&id), original);
        assert!(list.get(&id).is_some_and(|entry| entry.enabled && entry.fluffy.is_none()));
    }

    #[test]
    fn auto_install_unwraps_and_spells_like_the_game() {
        let e = env(SKYRIM);
        put(e.src.join("Cool Mod 1.0/textures/a.dds"), "mod");
        put(e.src.join("Cool Mod 1.0/CoolMod.esp"), "mod");
        let mut list = ModList::new("g", "Skyrim");
        let id = commit(&e.ctx(), &mut list, &e.folder(), Plan::Auto, entry("Cool Mod"), None, &NO).unwrap();
        assert_eq!(id, "cool-mod");
        assert_eq!(e.files(&id), ["Data/CoolMod.esp", "Data/Textures/a.dds"]);
        let m = list.get(&id).unwrap();
        assert_eq!((m.files, m.plugins.clone(), m.name.as_str()), (2, vec!["CoolMod.esp".to_string()], "Cool Mod"));
        assert!(m.installed_at.ends_with('Z') && m.enabled);
        assert_eq!(store::load(&e.dirs), list, "saved");
        assert!(e.src.join("Cool Mod 1.0/textures/a.dds").exists(), "a folder source is copied, not moved");
        assert!(!e.game.join("Data/Textures/a.dds").exists());
        let again = commit(&e.ctx(), &mut list, &e.folder(), Plan::Auto, entry("Cool Mod"), None, &NO).unwrap();
        assert_eq!(again, "cool-mod-2");
        assert!(!e.dirs.mods_dir().join("cool-mod-2.partial").exists());
    }

    #[test]
    fn fomod_rules_resolve_case_and_separators_and_skip_missing_sources() {
        let e = env(SKYRIM);
        put(e.src.join("Wrapper/fomod/ModuleConfig.xml"), "<config/>");
        put(e.src.join("Wrapper/Core/Core.esp"), "core");
        put(e.src.join("Wrapper/Core/textures/c.dds"), "core");
        put(e.src.join("Wrapper/Optional/Shiny.esp"), "optional");
        let staged = e.folder();
        assert_eq!(staged.fomod, Some(e.src.join("Wrapper")));
        let rule = |s: &str, d: &str, folder: bool, priority: i64| CopyRule {
            source: s.into(),
            destination: d.into(),
            is_folder: folder,
            priority,
        };
        let rules = vec![
            rule("optional\\shiny.esp", "", false, 5),
            rule("core", "", true, 0),
            rule("Core\\Core.esp", "Alt\\Core.esp", false, 1),
            rule("Missing", "x", true, 0),
        ];
        let mut list = ModList::new("g", "Skyrim");
        let id = commit(&e.ctx(), &mut list, &staged, Plan::Rules(rules), entry("Fancy"), None, &NO).unwrap();
        assert_eq!(e.files(&id), ["Data/Alt/Core.esp", "Data/Core.esp", "Data/Shiny.esp", "Data/Textures/c.dds"]);
        assert_eq!(list.get(&id).unwrap().plugins, ["Core.esp", "Shiny.esp"]);
    }

    #[test]
    fn replacing_keeps_position_and_switch() {
        let e = env(SKYRIM);
        put(e.src.join("v1/meshes/a.nif"), "1");
        put(e.src.join("v2/meshes/b.nif"), "2");
        let mut list = ModList::new("g", "Skyrim");
        let s1 = Staged { root: e.src.join("v1"), owned: false, fomod: None };
        commit(&e.ctx(), &mut list, &s1, Plan::Auto, entry("First"), None, &NO).unwrap();
        commit(&e.ctx(), &mut list, &s1, Plan::Auto, entry("Second"), None, &NO).unwrap();
        list.get_mut("first").unwrap().enabled = false;
        let s2 = Staged { root: e.src.join("v2"), owned: false, fomod: None };
        let id = commit(&e.ctx(), &mut list, &s2, Plan::Auto, entry("First 2"), Some("first"), &NO).unwrap();
        assert_eq!(id, "first", "the old id is kept");
        assert_eq!(
            list.mods.iter().map(|m| (m.id.as_str(), m.enabled, m.name.as_str())).collect::<Vec<_>>(),
            [("first", false, "First 2"), ("second", true, "Second")]
        );
        assert_eq!(e.files("first"), ["Data/meshes/b.nif"]);
        assert!(!e.dirs.mods_dir().join("first.replaced").exists());

        let ent = ModEntry { id: "first-v3".into(), ..entry("First 3") };
        let id = commit(&e.ctx(), &mut list, &s1, Plan::Auto, ent, Some("first"), &NO).unwrap();
        assert_eq!(id, "first-v3");
        assert!(!e.dirs.mod_dir("first").exists() && e.dirs.mod_dir("first-v3").exists());
        assert_eq!(list.mods[0].id, "first-v3");
    }
}
