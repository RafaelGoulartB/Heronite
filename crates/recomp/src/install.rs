//! Downloading a recomp, or its next version, and making it a game of the library.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use heronite_data::models::LocalMetaFile;
use heronite_data::sideload::{self, SideloadPlatform, SideloadSpec, RECOMP_SOURCE};
use heronite_data::{json_store, DataPaths};
use heronite_emulation::install::download::{place, takes, Placing};
use heronite_emulation::install::{is_build_folder, remove_build, InstallError, Progress};
use heronite_i18n::tr;
use heronite_launch::net::Net;

use crate::files::{self, Kind};
use crate::import;
use crate::installed::{self, Brought, Claim, Installed};
use crate::{program, release, Build, File, Os, Recomp, Ref};

/// The game an install made or updated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub app_name: String,
    /// It is new in the library.
    pub added: bool,
    /// The first Windows program its game has: on Linux it needs its Wine settings.
    pub new_to_wine: bool,
    pub version: String,
}

/// Downloads `build` of `recomp`, checks it and puts it in: a folder in `into` for a new one, its
/// own folder for one that is or was installed. Then adds it to the library, or points its game at
/// the new program. Files the player or the game left in the folder stay. Blocking; `cancel` is
/// polled throughout and leaves the version before it as it was.
pub fn install(
    net: &dyn Net,
    paths: &DataPaths,
    recomp: &Recomp,
    build: &Build,
    into: &Path,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Outcome, InstallError> {
    let failed = |e: String| InstallError::Failed(e);
    progress(Progress::Resolving);
    let release = release::resolve(net, recomp, build).map_err(failed)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(InstallError::Cancelled);
    }
    let before = installed::of_recomp(paths, recomp);
    let own = match &before {
        Some(b) => Some(Claim::on(&b.folder).ok_or_else(|| failed(busy(&recomp.name)))?),
        None => None,
    };
    // Another launcher's until now, and updated where it is.
    let kept = before.as_ref().filter(|b| import::can_take_over(b));
    let claim = match own.filter(|c| c.folder().is_dir() && (kept.is_some() || takes(c.folder(), &recomp.repo))) {
        Some(claim) => claim,
        None => {
            let mine = before.as_ref().map(|b| b.app_name.as_str());
            let others = installed::all(paths).into_iter().filter(|r| Some(r.app_name.as_str()) != mine);
            installed::free_folder(into, recomp, &others.map(|r| r.folder).collect::<Vec<_>>())
        }
    };
    let folder = claim.folder().to_path_buf();
    let find = |root: &Path| {
        program::let_run(root);
        program::find(root, build.os, &recomp.programs, &[&recomp.name, &recomp.game])
            .ok_or_else(|| tr!("{file} has no program Heronite can start.", file = release.asset).to_string())
    };
    let placing = match files::kind(&release.asset, build.os) {
        Some(Kind::Archive) => Placing::Archive(&find),
        _ => Placing::File(program_name(&folder, &release.asset, before.as_ref().filter(|b| b.brought.is_some()))),
    };
    let theirs = kept.filter(|b| b.folder == folder).map(import::Theirs::of);
    let program = place(net, &folder, &release, &placing, theirs.as_ref().map(import::Theirs::build).as_ref(), cancel, progress)?;
    progress(Progress::Registering);
    let source =
        Ref { source: build.source, id: recomp.refs.iter().find(|r| r.source == build.source).map(|r| r.id.clone()).unwrap_or_default() };
    // Quiver may have verified another one since its list was read.
    let version = if matches!(build.file, File::Quiver { .. }) { release.tag.clone() } else { build.version.clone() };
    let mut record = Installed {
        app_name: before.as_ref().map(|b| b.app_name.clone()).unwrap_or_default(),
        from: source,
        name: recomp.name.clone(),
        repo: recomp.repo.clone(),
        os: build.os,
        listed: if version == build.version { String::new() } else { build.version.clone() },
        version,
        file: release.asset.clone(),
        sha256: release.sha256.clone().unwrap_or_default(),
        folder,
        program: program.clone(),
        installed: true,
        wine: build.os == Os::Windows || before.as_ref().is_some_and(|b| b.wine),
        offered: String::new(),
        brought: before.as_ref().and_then(|b| b.brought.clone()).map(|b| Brought { handed_over: true, ..b }),
        broken: false,
        rest: before.as_ref().map(|b| b.rest.clone()).unwrap_or_default(),
    };
    let added = add_to_library(paths, recomp, before.as_ref(), &mut record)
        .and_then(|added| installed::save(paths, &record).map(|()| added))
        .map_err(|e| failed(tr!("It was installed, but adding it failed: {error}", error = format!("{e:#}"))))?;
    let had_wine = !added && before.is_some_and(|b| b.wine);
    log::info!("recomps: {} {} in {}", record.name, record.version, record.folder.display());
    Ok(Outcome { app_name: record.app_name, added, new_to_wine: build.os == Os::Windows && !had_wine, version: record.version })
}

fn busy(name: &str) -> String {
    tr!("{name} is being installed or uninstalled. Try again in a moment.", name).to_string()
}

/// The name a program downloaded alone is kept under: its folder's, the same for every version, or
/// the one it has there when another launcher installed it (`theirs`).
fn program_name(folder: &Path, asset: &str, theirs: Option<&Installed>) -> String {
    let end_of = |name: &str| {
        let lower = name.to_ascii_lowercase();
        [(".appimage", ".AppImage"), (".exe", ".exe")].into_iter().find(|(end, _)| lower.ends_with(end)).map_or("", |(_, end)| end)
    };
    let end = end_of(asset);
    let old = theirs.map(|i| i.program.as_path()).filter(|p| p.parent() == Some(folder)).and_then(Path::file_name);
    if let Some(old) = old.map(|n| n.to_string_lossy().into_owned()).filter(|n| end_of(n) == end) {
        return old;
    }
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    format!("{name}{end}")
}

fn platform(os: Os) -> SideloadPlatform {
    match os {
        Os::Linux => SideloadPlatform::Linux,
        Os::Windows => SideloadPlatform::Windows,
    }
}

/// Points the game of `record` at its program, or adds the game (`true`) and names it in `record`.
pub(crate) fn add_to_library(paths: &DataPaths, recomp: &Recomp, before: Option<&Installed>, record: &mut Installed) -> Result<bool> {
    let program = record.program.to_string_lossy().into_owned();
    if let Some(before) = before {
        if let Some(game) = sideload::find_game(paths, &before.app_name)? {
            let starts = PathBuf::from(game["install"]["executable"].as_str().unwrap_or_default());
            // Another program of the build the user picked stays while the new version has it.
            let picked = before.installed && before.os == record.os && starts != before.program && starts.is_file();
            if !picked {
                sideload::set_program(paths, &before.app_name, &program, platform(record.os))?;
            }
            return Ok(false);
        }
    }
    let picture = |own: &str, other: &str| if own.is_empty() { other.to_string() } else { own.to_string() };
    let spec = SideloadSpec {
        app_name: sideload::generate_app_name(),
        title: recomp.name.clone(),
        executable: program,
        platform: platform(record.os),
        art_cover: picture(&recomp.hero, &recomp.cover),
        art_square: picture(&recomp.cover, &recomp.hero),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: None,
        install: false,
        install_folder: String::new(),
        command: String::new(),
    };
    sideload::save_game(paths, &spec)?;
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        if let Some(meta) = file.games.get_mut(&spec.app_name) {
            meta.source = RECOMP_SOURCE.into();
        }
        Ok(())
    })?;
    record.app_name = spec.app_name;
    Ok(true)
}

/// Deletes the files of the recomp that is the game `app_name`: what was downloaded, or
/// `everything` in its folder, where saves, settings and the player's copy of the game may be.
/// `forget` then tells the library that it is gone, while nothing else can touch the folder. Its
/// record stays for the next install.
pub fn remove<T>(paths: &DataPaths, app_name: &str, everything: bool, forget: impl FnOnce() -> Result<T>) -> Result<T> {
    let Some(record) = installed::of_game(paths, app_name) else { return forget() };
    if record.kept_by().is_some() {
        // The launcher that installed it goes on without the Collection's game.
        return forget();
    }
    let folder = &record.folder;
    let _claim = Claim::on(folder).ok_or_else(|| anyhow::anyhow!(busy(&record.name)))?;
    let ours = folder.is_absolute()
        && std::fs::symlink_metadata(folder).is_ok_and(|m| m.is_dir())
        && is_build_folder(folder)
        && takes(folder, &record.repo);
    if ours {
        let removed = match everything {
            true => std::fs::remove_dir_all(folder),
            false => remove_build(folder, &record.program),
        };
        removed.map_err(|e| anyhow::anyhow!(tr!("Could not delete {path}: {e}", path = folder.display(), e)))?;
    }
    let out = forget()?;
    installed::mark_removed(paths, app_name)?;
    Ok(out)
}

#[cfg(test)]
#[path = "install_tests.rs"]
pub(crate) mod tests;
