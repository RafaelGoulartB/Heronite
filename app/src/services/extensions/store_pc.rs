//! A store supplies a short-lived download at the time the queue runs.
//! Heronite owns the directory, installer UI, executable and uninstall.
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use heronite_data::models::{LocalGameMeta, LocalMetaFile};
use heronite_data::proc::Cancel;
use heronite_data::sideload::{self, SideloadPlatform};
use heronite_data::{json_store, CollectionGame, DataPaths};
use heronite_epic::progress::Progress;
use heronite_epic::queue::{DmElement, InstallParams};
use heronite_ext::store_download::DownloadProgress;
use heronite_ext::{ext_store_app_name, store_pc, ExtManager, InstallPlan};
use heronite_i18n::tr;
use heronite_installer::pc::{self, is_setup};
use serde_json::{json, Value};

use super::library_write::{INSTALL_PLAN_KEY, PC_INSTALL_KEY};
use super::store_download::{progress, read_meta, running_manager, store_label, Outcome, RUNNER};

const MARKER: &str = ".heronite-install";
const GONE: &str = "The game or its store changed. Sync the library and try again.";

// A sync, removal and final commit all write the same two library files.
// Never hold this across a callback into an extension or a download.
pub(crate) fn commit_guard() -> MutexGuard<'static, ()> {
    static WRITES: Mutex<()> = Mutex::new(());
    WRITES.lock().unwrap_or_else(|e| e.into_inner())
}

fn identity(meta: &LocalGameMeta) -> Option<(&str, &str)> {
    let owner = meta.plugin_id.as_deref().filter(|s| !s.is_empty())?;
    let id = meta.store_game_id.as_deref().filter(|s| !s.is_empty())?;
    let store = meta.source.strip_prefix("ext:")?;
    (meta.runner == RUNNER && meta.app_name == ext_store_app_name(store, id)).then_some((owner, id))
}

fn plan(meta: &LocalGameMeta) -> Option<InstallPlan> {
    identity(meta)?;
    match serde_json::from_value(meta.extra.get(INSTALL_PLAN_KEY)?.clone()).ok()? {
        p @ (InstallPlan::PcDownload { .. } | InstallPlan::Handoff { .. }) => Some(p),
        _ => None,
    }
}

pub(crate) fn pc_plan(game: &CollectionGame) -> Option<InstallPlan> {
    plan(game.meta.as_deref()?)
}

pub(crate) fn pc_download_allowed(game: &CollectionGame) -> bool {
    let Some((id, _)) = game.meta.as_deref().and_then(identity) else { return false };
    running_manager().is_some_and(|m| store_pc::download_allowed(&m, id))
}

pub(crate) fn pc_handoff_allowed(game: &CollectionGame) -> bool {
    let Some(InstallPlan::Handoff { uri, .. }) = pc_plan(game) else { return false };
    let Some((id, _)) = game.meta.as_deref().and_then(identity) else { return false };
    running_manager().is_some_and(|m| store_pc::handoff_allowed(&m, id, &uri))
}

fn offers(meta: &LocalGameMeta, platform: &str) -> bool {
    matches!(platform, "linux" | "windows")
        && (!cfg!(windows) || platform == "windows")
        && matches!(plan(meta),Some(InstallPlan::PcDownload{platforms}) if platforms.iter().any(|p|p==platform))
}

pub(crate) fn pc_queue_element(game: &CollectionGame, folder: &Path, platform: &str) -> Option<InstallParams> {
    let meta = game.meta.as_deref()?;
    if game.installed || !folder.is_absolute() || !offers(meta, platform) {
        return None;
    }
    let (owner, _) = identity(meta)?;
    Some(InstallParams {
        app_name: game.app_name.clone(),
        path: folder.to_str()?.to_owned(),
        runner: RUNNER.into(),
        platform_to_install: platform.to_owned(),
        game_info: json!({
            "app_name":game.app_name,"title":game.title,"art_square":game.game.art_square,
            "runner":RUNNER,"store_label":store_label(meta),"pcOwner":owner,
            "pcJob":sideload::generate_app_name()
        }),
        ..Default::default()
    })
}

fn current(paths: &DataPaths, el: &DmElement) -> Option<LocalGameMeta> {
    let m = read_meta(paths, &el.params.app_name)?;
    let (id, _) = identity(&m)?;
    if el.params.game_info["pcOwner"].as_str() != Some(id) || !offers(&m, &el.params.platform_to_install) {
        return None;
    }
    Some(m)
}

fn staging(el: &DmElement) -> Option<PathBuf> {
    let nonce = el.params.game_info.get("pcJob")?.as_str()?;
    let parent = Path::new(&el.params.path);
    if nonce.len() != 22 || !nonce.bytes().all(|c| c.is_ascii_alphanumeric()) || !parent.is_absolute() {
        return None;
    }
    Some(parent.join(format!(".heronite-download-{nonce}")))
}

fn plain_dir(path: &Path) -> bool {
    let Ok(md) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    md.is_dir() && !md.is_symlink()
}

// A pause keeps the same queue id for a verified Range request. Only
// remove files from the private staging folder when the job leaves the queue.
pub(crate) fn pc_cleanup(el: &DmElement) {
    if let Some(stage) = staging(el).filter(|p| plain_dir(p)) {
        for file in ["package.part", "package"] {
            let _ = fs::remove_file(stage.join(file));
        }
        let _ = fs::remove_dir(stage);
    }
}

pub(super) fn run(paths: &DataPaths, el: &DmElement, manager: &ExtManager, cancel: &Cancel, report: &mut dyn FnMut(Progress)) -> Outcome {
    let m = current(paths, el).ok_or_else(|| Some(GONE.into()))?;
    if managed_root(&m).is_some() || has_program(&m) {
        return Err(Some(tr!("This game already has an installation.").into()));
    }
    let (owner, id) = identity(&m).ok_or_else(|| Some(GONE.into()))?;
    let platform = &el.params.platform_to_install;
    let stage = staging(el).ok_or_else(|| Some(GONE.into()))?;
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    fs::create_dir_all(&el.params.path).map_err(|e| Some(e.to_string()))?;
    if let Err(e) = builder.create(&stage) {
        if e.kind() != std::io::ErrorKind::AlreadyExists || !plain_dir(&stage) {
            return Err(Some(e.to_string()));
        }
    }
    let file = stage.join("package");
    let start = Instant::now();
    let mut update = |done, total| report(progress(DownloadProgress { done, total, elapsed: start.elapsed() }));
    let result = store_pc::download(manager, owner, id, platform, &file, cancel, &mut update)
        .and_then(|package| finish(paths, el, &file, package, cancel));
    // The resolver verifies a retained package against a fresh checksum
    // before reuse. Removing the job also clears its private staging folder.
    if !cancel.is_requested() || result.is_ok() {
        let _ = fs::remove_file(&file);
        let _ = fs::remove_dir(&stage);
    }
    result.map_err(|err| (!cancel.is_requested()).then_some(err))
}

fn finish(paths: &DataPaths, el: &DmElement, file: &Path, package: store_pc::Package, cancel: &Cancel) -> Result<(), String> {
    let name = &el.params.app_name;
    let platform = &el.params.platform_to_install;
    // A fresh, private child of the chosen directory. A store cannot name
    // the destination, overwrite another install, or supply a cleanup path.
    let title: String = el.params.title().chars().filter(|c| c.is_alphanumeric() || *c == ' ').take(40).collect();
    let dir = tempfile::Builder::new()
        .prefix(&format!("{}-", title.trim()))
        .rand_bytes(10)
        .tempdir_in(&el.params.path)
        .map_err(|e| e.to_string())?;
    let root = dir.path();
    pc::unpack(file, &package.format, root, platform, cancel)?;
    let installer = package.format == "installer";
    let mut candidates = pc::candidates(root, platform)?;
    candidates.retain(|p| !is_setup(p));
    let program = if installer {
        None
    } else if let [only] = candidates.as_slice() {
        Some(only)
    } else {
        package.executable.as_deref().and_then(|hint| candidates.iter().find(|p| p.as_path() == Path::new(hint)))
    };
    let state = if installer {
        "installer"
    } else if program.is_some() {
        "ready"
    } else {
        "choose"
    };
    let marker = root.join(MARKER);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)
        .and_then(|mut f| f.write_all(name.as_bytes()))
        .map_err(|e| e.to_string())?;
    let _guard = commit_guard();
    let m = current(paths, el).ok_or(GONE)?;
    if cancel.is_requested() {
        return Err("cancelled".into());
    }
    if has_program(&m) || managed_root(&m).is_some() {
        return Err(tr!("This game already has an installation.").into());
    }
    let record = json!({"root":root,"platform":platform,"file":program,"state":state});
    record_install(paths, name, record)?;
    let root = dir.keep();
    if let Some(rel) = program {
        set_program(paths, name, &root.join(rel), platform)?;
    }
    Ok(())
}

fn record_install(paths: &DataPaths, name: &str, record: Value) -> Result<(), String> {
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        let meta = file.games.get_mut(name).filter(|m| identity(m).is_some()).ok_or_else(|| anyhow::anyhow!(GONE))?;
        meta.extra.insert(PC_INSTALL_KEY.into(), record);
        Ok(())
    })
    .map_err(|e| e.to_string())
}

fn set_program(paths: &DataPaths, name: &str, file: &Path, platform: &str) -> Result<(), String> {
    let program = file.to_str().ok_or(GONE)?;
    if !file.is_absolute() || is_setup(file) || !file.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(tr!("Select the game's executable.").into());
    }
    let platform = match platform {
        "windows" => SideloadPlatform::Windows,
        "linux" => SideloadPlatform::Linux,
        _ => return Err(GONE.into()),
    };
    if !sideload::set_program(paths, name, program, platform).map_err(|e| e.to_string())? {
        return Err(GONE.into());
    }
    Ok(())
}

fn root_of(m: &LocalGameMeta) -> Option<PathBuf> {
    identity(m)?;
    let root = PathBuf::from(m.extra.get(PC_INSTALL_KEY)?.get("root")?.as_str()?);
    root.is_absolute().then_some(root)
}

pub(super) fn managed_root(m: &LocalGameMeta) -> Option<PathBuf> {
    let root = root_of(m)?;
    let marker = root.join(MARKER);
    if !plain_dir(&root) || !marker.symlink_metadata().is_ok_and(|md| md.is_file() && md.len() == m.app_name.len() as u64) {
        return None;
    }
    (fs::read_to_string(marker).ok()? == m.app_name).then_some(root)
}

fn has_program(m: &LocalGameMeta) -> bool {
    m.remapped_executable.as_deref().is_some_and(|s| Path::new(s).is_file())
}

pub(super) fn local_program(m: &LocalGameMeta) -> bool {
    m.launch_kind == "executable"
        && m.remapped_executable.is_some()
        && m.extra.get("extStoreExecutable").and_then(Value::as_str) != m.remapped_executable.as_deref()
}

pub(crate) fn pc_has_record(game: &CollectionGame) -> bool {
    game.meta.as_deref().is_some_and(|m| identity(m).is_some() && (m.extra.contains_key(PC_INSTALL_KEY) || local_program(m)))
}

pub(crate) fn pc_install_root(paths: &DataPaths, name: &str) -> Option<PathBuf> {
    managed_root(&read_meta(paths, name)?)
}

pub(crate) fn pc_pending(game: &CollectionGame) -> Option<(PathBuf, String, bool)> {
    if game.installed {
        return None;
    }
    let m = game.meta.as_deref()?;
    let root = managed_root(m)?;
    let record = m.extra.get(PC_INSTALL_KEY)?;
    Some((root, record.get("platform")?.as_str()?.to_owned(), record.get("state")?.as_str()? == "installer"))
}

// Only the queue's completion event needs to know whether there is a
// second step. Orders needing a choice stay resumable through Install.
pub(crate) fn pc_staged(paths: &DataPaths, el: &DmElement) -> bool {
    el.params.game_info.get("pcJob").is_some()
        && read_meta(paths, &el.params.app_name)
            .and_then(|m| m.extra.get(PC_INSTALL_KEY)?.get("state")?.as_str().map(str::to_owned))
            .is_some_and(|s| matches!(s.as_str(), "choose" | "installer"))
}

pub(crate) fn pc_select(paths: &DataPaths, name: &str, rel: &Path) -> Result<(), String> {
    let meta = read_meta(paths, name).ok_or(GONE)?;
    let root = managed_root(&meta).ok_or(GONE)?;
    let mut record = meta.extra[PC_INSTALL_KEY].clone();
    let platform = record["platform"].as_str().ok_or(GONE)?.to_owned();
    if is_setup(rel) || !pc::candidates(&root, &platform)?.iter().any(|p| p == rel) {
        return Err(tr!("Select an executable in the game's installation folder.").into());
    }
    let _guard = commit_guard();
    if pc_install_root(paths, name).as_ref() != Some(&root) {
        return Err(GONE.into());
    }
    set_program(paths, name, &root.join(rel), &platform)?;
    record["file"] = json!(rel);
    record["state"] = json!("ready");
    record_install(paths, name, record)
}

// A game the user explicitly picked, e.g. an existing client install.
// Never claim its directory. Keep only the folder we unpacked, if any.
pub(crate) fn pc_link(paths: &DataPaths, name: &str, file: &Path) -> Result<(), String> {
    let _guard = commit_guard();
    let m = read_meta(paths, name).ok_or(GONE)?;
    if identity(&m).is_none() || plan(&m).is_none() {
        return Err(GONE.into());
    }
    let windows = file.extension().is_some_and(|s| s.eq_ignore_ascii_case("exe"));
    if cfg!(windows) && !windows || !file.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(tr!("Select the game's executable.").into());
    }
    let mut magic = [0u8; 4];
    let len = fs::File::open(file).and_then(|mut f| f.read(&mut magic)).unwrap_or(0);
    let head = &magic[..len];
    if !(if windows { head.starts_with(b"MZ") } else { head == b"\x7fELF" || head.starts_with(b"#!") }) {
        return Err(tr!("Select the game's executable.").into());
    }
    let platform = if windows { "windows" } else { "linux" };
    set_program(paths, name, file, platform)?;
    record_install(paths, name, json!({"state":"external","root":managed_root(&m),"platform":platform}))
}

/// Leave the library item and its plan in place. Clear the old path even if
/// the user kept the files, or the next install-state refresh could relink it.
pub(crate) fn pc_clear(paths: &DataPaths, name: &str) -> anyhow::Result<()> {
    json_store::update_value(&paths.sideload_library(), |doc| {
        if let Some(g) = doc["games"].as_array_mut().and_then(|gs| gs.iter_mut().find(|g| g["app_name"] == name)) {
            g["is_installed"] = json!(false);
            g["folder_name"] = json!("");
            g["install"]["executable"] = json!("");
            g["install"]["install_path"] = json!("");
        }
        Ok(())
    })?;
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        if let Some(m) = file.games.get_mut(name).filter(|m| identity(m).is_some()) {
            m.extra.remove(PC_INSTALL_KEY);
            m.remapped_executable = None;
            m.launch_kind.clear();
        }
        Ok(())
    })
}

#[cfg(test)]
#[path = "store_pc_tests.rs"]
mod tests;
