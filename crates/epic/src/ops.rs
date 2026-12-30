use std::path::Path;

use anyhow::Result;
use heronite_data::game_config;
use heronite_data::sideload::{self, PrefixOutcome};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde_json::{json, Value};

use crate::cmd::{Cancel, Legendary, Output};
use crate::info::install_info_with_cancel;
use crate::library;
use crate::manager::{Job, JobResult};
use crate::progress::{verification_percent, Progress, ProgressParser};
use crate::queue::{DmElement, DmStatus, ElementKind, InstallParams};
use crate::third_party::{self, Provider};

/// Settings of `config.json` that change how legendary downloads.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DownloadSettings {
    pub max_workers: u32,
    pub no_https: bool,
}

impl DownloadSettings {
    pub fn load(data_paths: &DataPaths) -> Self {
        let g = game_config::load_global(data_paths, &home());
        Self {
            max_workers: g.get("maxWorkers").and_then(Value::as_u64).unwrap_or(0) as u32,
            no_https: g.get("downloadNoHttps").and_then(Value::as_bool).unwrap_or(false),
        }
    }

    fn append(&self, args: &mut Vec<String>) {
        if self.max_workers > 0 {
            args.extend(["--max-workers".into(), self.max_workers.to_string()]);
        }
        if self.no_https {
            args.push("--no-https".into());
        }
    }
}

/// The user's folder, for `~` in the settings (`HOME`; Windows sets none of its own: the profile folder there).
pub fn home() -> String {
    if cfg!(windows) {
        if let Some(home) = heronite_platform::dirs::home() {
            return home.to_string_lossy().into_owned();
        }
    }
    std::env::var("HOME").unwrap_or_default()
}

/// `legendary install` arguments (`commandToArgsArray` order).
pub fn install_args(app_name: &str, platform: &str, base_path: &str, sdl_tags: &[String], dl: &DownloadSettings) -> Vec<String> {
    let mut args: Vec<String> = vec!["install".into(), app_name.into()];
    if !sdl_tags.is_empty() {
        args.push("--install-tag=".into());
        // Legendary persists a comma-separated list. A single empty tag is
        // read back as "no filter" by update/repair. Two encode the same
        // untagged-only selection as "," and survive that round trip.
        if sdl_tags.iter().all(String::is_empty) {
            args.push("--install-tag=".into());
        }
        for tag in sdl_tags.iter().filter(|t| !t.is_empty()) {
            args.extend(["--install-tag".into(), tag.clone()]);
        }
    }
    args.extend([
        "--platform".into(),
        platform.into(),
        "--base-path".into(),
        // Only the quotes wrapping the path: legendary runs without a shell, so an apostrophe inside the folder name is part of it.
        base_path.trim_matches('\'').to_owned(),
        "--skip-dlcs".into(),
        "-y".into(),
    ]);
    dl.append(&mut args);
    if sdl_tags.is_empty() {
        args.push("--skip-sdl".into());
    }
    args
}

/// `legendary update` / `repair` arguments.
pub fn update_args(verb: &str, app_name: &str, dl: &DownloadSettings) -> Vec<String> {
    let mut args: Vec<String> = vec![verb.into(), app_name.into(), "-y".into(), "--skip-sdl".into()];
    dl.append(&mut args);
    args
}

/// Port of `LegendaryGame.install` / `update` as a download-manager job.
pub struct LegendaryJob {
    pub data_paths: DataPaths,
    pub legendary: Legendary,
}

impl LegendaryJob {
    fn install_total(&self, p: &InstallParams, platform: &str, cancel: &Cancel) -> Option<f64> {
        // Prefer a measured total from before a pause. After an abrupt
        // shutdown, a new queue still has the estimate for this selection.
        if let Some(bytes) = p.initial_download_bytes {
            return Some(bytes as f64);
        }
        if p.disk_bytes.is_some() {
            return p.size.as_deref().and_then(crate::util::parse_size);
        }
        // Legacy queues may include every optional component. Only look up
        // their manifest for an actual resume. A fresh install supplies its own total.
        let app = &p.app_name;
        let name = app.replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "");
        if !self.legendary.config_dir.join("tmp").join(format!("{name}.resume")).is_file() {
            return None;
        }
        let info = install_info_with_cancel(&self.data_paths, &self.legendary, app, platform, cancel).ok()?;
        if p.sdl_list.is_empty() {
            return Some(info.download_size());
        }
        let sizes = info.component_sizes_with(&self.data_paths, app, platform, || self.legendary.list_files(app, platform, cancel)).ok()?;
        Some(sizes.size_for(&p.sdl_list).0 as f64)
    }

    fn run_install(&self, el: &DmElement, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> JobResult {
        let p = &el.params;
        match third_party::managed_by(&p.game_info) {
            Some(Ok(provider)) => return self.run_third_party(el, provider, cancel, on_progress),
            Some(Err(app)) => return JobResult::error(format!("{} is managed by {app}, which is not supported", p.title())),
            None => {}
        }
        let platform = if p.platform_to_install.is_empty() { "Windows" } else { p.platform_to_install.as_str() };
        let parser = match el.kind {
            ElementKind::Install => ProgressParser::for_install(
                self.install_total(p, platform, cancel),
                p.initial_download_bytes.is_some() || !p.sdl_list.is_empty(),
            ),
            ElementKind::Update => ProgressParser::new(None),
        };
        if cancel.is_requested() {
            return JobResult::abort();
        }
        let dl = DownloadSettings::load(&self.data_paths);
        let mut args = match el.kind {
            ElementKind::Install => install_args(&p.app_name, platform, &p.path, &p.sdl_list, &dl),
            ElementKind::Update => update_args("update", &p.app_name, &dl),
        };
        if p.ignore_free_space {
            args.push("--ignore-free-space".into());
        }
        let mut current = parser.clone();
        let mut result = self.run_once(&args, &mut current, cancel, on_progress);
        // Retry with a higher shared memory limit, like Heroic.
        if let Ok(out) = &result {
            if !out.success() && !out.aborted && out.stderr.contains("MemoryError:") && el.kind == ElementKind::Install {
                args.extend(["--max-shared-memory".into(), "5000".into()]);
                current = parser;
                result = self.run_once(&args, &mut current, cancel, on_progress);
            }
        }
        let mut job = match result {
            Err(err) => JobResult::error(format!("{err:#}")),
            Ok(out) if out.aborted => JobResult::abort(),
            Ok(out) if out.success() => {
                library::sync_logged(&self.data_paths);
                JobResult::done()
            }
            Ok(out) => {
                let why = out.error_lines();
                JobResult::error(if why.is_empty() { tr!("legendary exited with {code}", code = format!("{:?}", out.code)) } else { why })
            }
        };
        job.initial_download_bytes = current.initial_download_bytes();
        job
    }

    /// `installEA` / `installUbisoft` on Linux: fetch the store's installer
    /// (run in the prefix at the first launch) and mark the game installed.
    fn run_third_party(&self, el: &DmElement, provider: Provider, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> JobResult {
        // Windows: a store app already installed opens the game; nothing to fetch.
        let have_app = cfg!(windows) && heronite_launch::legendary_windows::link_handler_installed(provider.link_scheme());
        if have_app {
            log::info!("{} is installed: no installer to fetch", provider.label());
        } else if let Err(err) = third_party::ensure_installer(&self.data_paths, provider, cancel, on_progress) {
            if cancel.is_requested() {
                return JobResult::abort();
            }
            return JobResult::error(tr!(
                "Could not download the {store} installer: {error}",
                store = provider.label(),
                error = format!("{err:#}")
            ));
        }
        let platform = if el.params.platform_to_install.is_empty() { "Windows" } else { el.params.platform_to_install.as_str() };
        if let Err(err) = third_party::add_installed(&self.data_paths, &el.params.app_name, platform) {
            return JobResult::error(format!("{err:#}"));
        }
        library::sync_logged(&self.data_paths);
        JobResult::done()
    }

    fn run_once(
        &self,
        args: &[String],
        parser: &mut ProgressParser,
        cancel: &Cancel,
        on_progress: &mut dyn FnMut(Progress),
    ) -> Result<Output> {
        self.legendary.run_streaming(args, &[], cancel, |line| {
            if let Some(p) = parser.feed(line) {
                on_progress(p);
            }
        })
    }
}

impl Job for LegendaryJob {
    fn run(&self, el: &DmElement, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> JobResult {
        self.run_install(el, cancel, on_progress)
    }
}

/// Result of a one-off operation, for the UI to show.
#[derive(Debug, Clone, Default)]
pub struct OpResult {
    pub ok: bool,
    pub aborted: bool,
    /// Done, but `message` is a problem to read (shown as an error).
    pub warning: bool,
    pub message: String,
}

impl OpResult {
    pub(crate) fn ok(message: impl Into<String>) -> Self {
        Self { ok: true, aborted: false, warning: false, message: message.into() }
    }
    pub fn warn(message: impl Into<String>) -> Self {
        Self { ok: true, aborted: false, warning: true, message: message.into() }
    }
    pub(crate) fn err(message: impl Into<String>) -> Self {
        Self { ok: false, aborted: false, warning: false, message: message.into() }
    }
}

/// Percent of `repair` (file verification, then re-download of broken files).
#[derive(Debug, Clone, PartialEq)]
pub enum RepairUpdate {
    Verifying(f64),
    Downloading(Progress),
}

/// `repair`: verify the files and download what is missing or corrupted.
pub fn repair(
    data_paths: &DataPaths,
    legendary: &Legendary,
    app_name: &str,
    cancel: &Cancel,
    mut on_update: impl FnMut(RepairUpdate),
) -> OpResult {
    // Repairs download only what is broken: legendary's own percent is used.
    let mut parser = ProgressParser::new(None);
    let args = update_args("repair", app_name, &DownloadSettings::load(data_paths));
    let out = legendary.run_streaming(&args, &[], cancel, |line| {
        if let Some(p) = verification_percent(line) {
            on_update(RepairUpdate::Verifying(p));
        } else if let Some(p) = parser.feed(line) {
            on_update(RepairUpdate::Downloading(p));
        }
    });
    match out {
        Err(err) => OpResult::err(format!("{err:#}")),
        Ok(out) if out.aborted => OpResult { ok: false, aborted: true, warning: false, message: tr!("Cancelled").into() },
        Ok(out) if out.success() => {
            library::sync_logged(data_paths);
            OpResult::ok(tr!("Finished repairing"))
        }
        Ok(out) => OpResult::err(out.error_lines()),
    }
}

/// `uninstall` (`legendary uninstall -y`) and updates the library file.
pub fn uninstall(data_paths: &DataPaths, legendary: &Legendary, app_name: &str) -> OpResult {
    if third_party::is_installed(data_paths, app_name) {
        return match third_party::remove_installed(data_paths, app_name) {
            Ok(_) => {
                after_removal(data_paths, app_name);
                OpResult::ok(tr!("Uninstalled"))
            }
            Err(err) => OpResult::err(format!("{err:#}")),
        };
    }
    // A folder already gone has nothing to delete: legendary only drops the record.
    if install_folder_missing(data_paths, app_name) {
        return force_uninstall(data_paths, legendary, app_name);
    }
    match legendary.run(&["uninstall", app_name, "-y"], &[]) {
        Err(err) => OpResult::err(format!("{err:#}")),
        Ok(out) if out.success() => {
            after_removal(data_paths, app_name);
            OpResult::ok(tr!("Uninstalled"))
        }
        Ok(out) => OpResult::err(out.error_lines()),
    }
}

/// legendary records the game at a folder that no longer exists.
fn install_folder_missing(data_paths: &DataPaths, app_name: &str) -> bool {
    let installed = heronite_data::json_store::read_value(&data_paths.legendary_config_dir().join("installed.json")).unwrap_or(Value::Null);
    let path = installed.get(app_name).and_then(|e| e.get("install_path")).and_then(Value::as_str).unwrap_or_default();
    !path.is_empty() && !Path::new(path).exists()
}

pub fn remove_installed_record(data_paths: &DataPaths, app_name: &str) -> Result<()> {
    let installed_file = data_paths.legendary_config_dir().join("installed.json");
    if installed_file.exists() {
        heronite_data::json_store::update_value(&installed_file, |doc| {
            if let Some(map) = doc.as_object_mut() {
                map.shift_remove(app_name);
            }
            Ok(())
        })?;
    }
    if third_party::is_installed(data_paths, app_name) {
        let _ = third_party::remove_installed(data_paths, app_name);
    }
    after_removal(data_paths, app_name);
    Ok(())
}

fn after_removal(data_paths: &DataPaths, app_name: &str) {
    library::sync_logged(data_paths);
    heronite_data::install_origins::forget(data_paths, "legendary", app_name);
    heronite_launch::native_setup::forget(data_paths, "legendary", app_name);
}

/// `forceUninstall`: forget the install in `installed.json` but keep the files.
pub fn force_uninstall(data_paths: &DataPaths, legendary: &Legendary, app_name: &str) -> OpResult {
    drop_install(data_paths, legendary, app_name, &[])
}

/// [`force_uninstall`] that never runs the game's own uninstaller (`--skip-uninstaller`): what is left in the folder stays as it is.
pub fn forget_with(data_paths: &DataPaths, legendary: &Legendary, app_name: &str) -> OpResult {
    drop_install(data_paths, legendary, app_name, &["--skip-uninstaller"])
}

/// `legendary uninstall <app> -y --keep-files <extra>`, else drops the record directly.
fn drop_install(data_paths: &DataPaths, legendary: &Legendary, app_name: &str, extra: &[&str]) -> OpResult {
    let mut args = vec!["uninstall", app_name, "-y", "--keep-files"];
    args.extend_from_slice(extra);
    match legendary.run(&args, &[]) {
        Ok(out) if out.success() => {
            after_removal(data_paths, app_name);
            OpResult::ok(tr!("Removed from the installed games"))
        }
        other => {
            let why = match other {
                Ok(out) => out.error_lines(),
                Err(err) => format!("{err:#}"),
            };
            log::warn!("legendary could not forget {app_name} ({why}): removing record directly");
            match remove_installed_record(data_paths, app_name) {
                Ok(()) => OpResult::ok(tr!("Removed from the installed games")),
                Err(err) => OpResult::err(format!("{err:#}")),
            }
        }
    }
}

pub fn forget(data_paths: &DataPaths, app_name: &str) -> OpResult {
    match Legendary::locate(data_paths) {
        Ok(lg) => forget_with(data_paths, &lg, app_name),
        Err(_) => match remove_installed_record(data_paths, app_name) {
            Ok(()) => OpResult::ok(tr!("Removed from the installed games")),
            Err(err) => OpResult::err(format!("{err:#}")),
        },
    }
}

pub fn relocate(data_paths: &DataPaths, legendary: &Legendary, app_name: &str, folder: &str) -> OpResult {
    let folder = folder.trim().trim_end_matches(SEPARATORS);
    let dir = Path::new(folder);
    if !dir.is_dir() {
        return OpResult::err(tr!("The folder does not exist"));
    }
    let installed = heronite_data::json_store::read_value(&data_paths.legendary_config_dir().join("installed.json")).unwrap_or(Value::Null);
    let Some(entry) = installed.get(app_name) else { return OpResult::err(tr!("The game is not installed")) };
    let old = entry.get("install_path").and_then(Value::as_str).unwrap_or_default();
    let old_name = Path::new(old.trim_end_matches(SEPARATORS)).file_name();
    if old_name.is_some() && !same_name(dir.file_name(), old_name) {
        let name = old_name.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return OpResult::err(tr!("Epic games keep the name of their folder: pick a folder named {name}, or rename it back.", name));
    }
    let exe = entry.get("executable").and_then(Value::as_str).unwrap_or_default().replace('\\', "/");
    if !exe.is_empty() && !dir.join(&exe).exists() {
        return OpResult::err(tr!("That folder does not have the game's {exe}", exe));
    }
    let Some(parent) = dir.parent().map(|p| p.to_string_lossy().into_owned()) else {
        return OpResult::err(tr!("The folder does not exist"));
    };
    match legendary.run(&["move", app_name, &parent, "--skip-move"], &[]) {
        Err(err) => OpResult::err(format!("{err:#}")),
        Ok(out) if out.success() => {
            library::sync_logged(data_paths);
            OpResult::ok(tr!("Install location changed"))
        }
        Ok(out) => OpResult::err(out.error_lines()),
    }
}

/// What may end a folder path: `/`, and `\` on Windows (legendary writes `C:\Games\Control` there).
const SEPARATORS: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };

/// Folder names compare the way the file system does: without case on Windows.
fn same_name(a: Option<&std::ffi::OsStr>, b: Option<&std::ffi::OsStr>) -> bool {
    match (a.and_then(|a| a.to_str()), b.and_then(|b| b.to_str())) {
        (Some(x), Some(y)) if cfg!(windows) => x.eq_ignore_ascii_case(y),
        _ => a == b,
    }
}

/// `importGame`: tells legendary an existing folder is the install of a game.
pub fn import_game(data_paths: &DataPaths, legendary: &Legendary, app_name: &str, folder: &str, platform: &str) -> OpResult {
    if !Path::new(folder).is_dir() {
        return OpResult::err(tr!("The folder does not exist"));
    }
    let args = ["import", app_name, folder, "--with-dlcs", "--platform", platform];
    match legendary.run(&args, &[]) {
        Err(err) => OpResult::err(format!("{err:#}")),
        Ok(out) => {
            let errors: Vec<&str> = out.stderr.lines().filter(|l| l.contains("ERROR:")).collect();
            if out.success() && errors.is_empty() {
                library::sync_logged(data_paths);
                OpResult::ok(tr!("Game imported"))
            } else {
                OpResult::err(if errors.is_empty() { out.error_lines() } else { errors.join("\n") })
            }
        }
    }
}

pub fn move_install(data_paths: &DataPaths, legendary: &Legendary, app_name: &str, install_path: &str, new_parent: &str) -> OpResult {
    crate::moves::move_install(data_paths, legendary, app_name, install_path, new_parent)
}

/// `removePrefix`: deletes the game's Wine prefix, with Heroic's sanity checks
/// (see [`sideload::remove_prefix`]); `Skipped` says why it was kept.
pub fn remove_prefix(data_paths: &DataPaths, app_name: &str) -> PrefixOutcome {
    sideload::remove_prefix(data_paths, app_name, &home())
}

/// [`remove_prefix`] for an uninstall: `Some(note)` when the prefix stayed, for the toast.
pub fn remove_prefix_note(data_paths: &DataPaths, app_name: &str) -> Option<String> {
    match remove_prefix(data_paths, app_name) {
        PrefixOutcome::Removed(_) => None,
        PrefixOutcome::Skipped(why) => {
            log::warn!("Wine prefix of {app_name} kept: {why}");
            Some(tr!("Wine prefix kept: {why}", why))
        }
    }
}

/// `removeSettingsAndLogs`.
pub fn remove_settings_and_logs(data_paths: &DataPaths, app_name: &str) {
    for ext in [".json", ".log", "-lastPlay.log"] {
        let f = data_paths.games_config_dir().join(format!("{app_name}{ext}"));
        if f.exists() {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// Writes the Wine settings picked in the install dialog (Heroic's `writeConfig` at install time on Linux).
pub fn write_wine_config(data_paths: &DataPaths, app_name: &str, wine_prefix: &str, wine_version: Option<&Value>) -> Result<()> {
    if wine_prefix.is_empty() && wine_version.is_none() {
        return Ok(());
    }
    let mut changes: Vec<(String, Value)> = Vec::new();
    if !wine_prefix.is_empty() {
        changes.push(("winePrefix".into(), json!(wine_prefix)));
    }
    if let Some(v) = wine_version {
        changes.push(("wineVersion".into(), v.clone()));
        changes.push(("wineCrossoverBottle".into(), json!("")));
    }
    game_config::set_game_settings(data_paths, app_name, &home(), &changes)
}

/// Removes `<path>/<folder_name>` (the partial download of a cancelled install).
pub fn remove_partial_download(path: &str, folder_name: &str) -> bool {
    if path.is_empty() || folder_name.is_empty() || folder_name.contains(SEPARATORS) || folder_name == ".." || folder_name == "." {
        return false;
    }
    let target = Path::new(path.trim_matches('\'')).join(folder_name);
    target.is_dir() && std::fs::remove_dir_all(target).is_ok()
}

impl JobResult {
    pub fn done() -> Self {
        Self { status: DmStatus::Done, error: None, initial_download_bytes: None }
    }
    pub fn abort() -> Self {
        Self { status: DmStatus::Abort, error: None, initial_download_bytes: None }
    }
    pub fn error(message: impl Into<String>) -> Self {
        Self { status: DmStatus::Error, error: Some(message.into()), initial_download_bytes: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testing::{fake_tool, FakeTool, Reply};

    fn dl() -> DownloadSettings {
        DownloadSettings::default()
    }

    #[test]
    fn install_arguments_follow_heroics_order() {
        assert_eq!(
            install_args("Calluna", "Windows", "/g/Control", &[], &dl()),
            ["install", "Calluna", "--platform", "Windows", "--base-path", "/g/Control", "--skip-dlcs", "-y", "--skip-sdl"]
        );
        for tags in [vec![String::new()], vec![String::new(), String::new()]] {
            assert_eq!(
                install_args("A", "Windows", "/g", &tags, &dl()),
                ["install", "A", "--install-tag=", "--install-tag=", "--platform", "Windows", "--base-path", "/g", "--skip-dlcs", "-y"]
            );
        }
        let tags = vec!["".to_string(), "voices".to_string()];
        let dls = DownloadSettings { max_workers: 4, no_https: true };
        assert_eq!(
            install_args("A", "Windows", "/g", &tags, &dls),
            [
                "install",
                "A",
                "--install-tag=",
                "--install-tag",
                "voices",
                "--platform",
                "Windows",
                "--base-path",
                "/g",
                "--skip-dlcs",
                "-y",
                "--max-workers",
                "4",
                "--no-https"
            ]
        );
        assert_eq!(update_args("update", "A", &dls), ["update", "A", "-y", "--skip-sdl", "--max-workers", "4", "--no-https"]);
        assert_eq!(update_args("repair", "A", &dl()), ["repair", "A", "-y", "--skip-sdl"]);
    }

    fn job(dir: &Path, tool: FakeTool) -> (LegendaryJob, DataPaths, FakeTool) {
        let data_paths = DataPaths::at(dir.join("h"));
        std::fs::create_dir_all(data_paths.legendary_config_dir()).unwrap();
        let legendary = Legendary::with_bin(tool.bin(), data_paths.legendary_config_dir());
        (LegendaryJob { data_paths: data_paths.clone(), legendary }, data_paths, tool)
    }

    fn element(kind: ElementKind) -> DmElement {
        DmElement::new(
            kind,
            InstallParams {
                app_name: "Calluna".into(),
                path: "/games".into(),
                runner: "legendary".into(),
                platform_to_install: "Windows".into(),
                game_info: json!({"title": "Control"}),
                ..Default::default()
            },
        )
    }

    fn report(reply: Reply) -> Reply {
        reply
            .err("[DLManager] INFO: = Progress: 50.00% (1/2), Running for 00:00:10, ETA: 00:00:10")
            .err("[DLManager] INFO:  - Downloaded: 100.00 MiB, Written: 99.00 MiB")
            .err("[DLManager] INFO:  + Download\t- 5.00 MiB/s (raw) / 5.00 MiB/s (decompressed)")
            .err("[DLManager] INFO:  + Disk\t- 4.00 MiB/s (write) / 0.00 MiB/s (read)")
    }

    fn info(json: &str) -> Reply {
        Reply::new().out(json)
    }

    #[test]
    fn resumed_progress_counts_reused_files_but_not_skipped_components() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = json!({"manifest": {
            "download_size": 1000 * 1048576, "disk_size": 1500 * 1048576, "install_tags": ["", "core", "hd"],
            "tag_disk_size": [
                {"tag":"", "size":100 * 1048576}, {"tag":"core","size":400 * 1048576}, {"tag":"hd","size":1000 * 1048576}
            ],
            "tag_download_size": [
                {"tag":"", "size":100 * 1048576}, {"tag":"core","size":300 * 1048576}, {"tag":"hd","size":605 * 1048576}
            ]
        }});
        let size = "[cli] INFO: Download size: 200.00 MiB";
        let filtered = "[DLManager] INFO: Found 5 files to skip based on install tag.";
        let resumed = "[DLManager] INFO: Skipping 2 files based on resume data.";
        let tool = fake_tool(dir.path())
            .on(&["info"], info(&manifest.to_string()))
            .on(&["/fresh"], report(Reply::new().err(filtered).err(size)))
            .on(&["/resume"], report(Reply::new().err(resumed).err(filtered).err(size)))
            .otherwise(report(Reply::new().err(resumed).err(size)));
        let (job, paths, tool) = job(dir.path(), tool);
        sign_in(&paths);
        let mut el = element(ElementKind::Install);
        for (path, explicit, expected) in [
            ("/fresh", true, 50.),
            ("/fresh", false, 50.),
            ("/resume", true, 75.),  // 200 MiB reused + 100 MiB downloaded, out of 400 selected.
            ("/resume", false, 50.), // Unknown default selection: use Legendary's own progress.
            ("/all", false, 90.),
        ] {
            if path == "/resume" {
                let tmp = job.legendary.config_dir.join("tmp");
                std::fs::create_dir_all(&tmp).unwrap();
                std::fs::write(tmp.join("Calluna.resume"), "hash:file").unwrap();
            }
            el.params.path = path.into();
            el.params.sdl_list = if explicit { vec![String::new(), "core".into()] } else { vec![] };
            let mut seen = Vec::new();
            let r = job.run(&el, &Cancel::new(), &mut |p| seen.push(p.percent));
            assert_eq!(r.status, DmStatus::Done);
            assert_eq!(seen, [expected], "{path} explicit={explicit}");
            assert_eq!(r.initial_download_bytes, (path == "/fresh").then_some(200 * 1048576));
        }
        assert!(tool.calls()[0].contains("--install-tag= --install-tag core"));
        assert!(tool.calls()[1].starts_with("install Calluna "));
        assert_eq!(tool.calls()[2], "info Calluna --json --platform Windows");
        // A measured total also works when Legendary picked its own default tags.
        el.params.initial_download_bytes = Some(400 * 1048576);
        el.params.path = "/resume".into();
        let mut seen = Vec::new();
        let r = job.run(&el, &Cancel::new(), &mut |p| seen.push(p.percent));
        assert_eq!(seen, [75.]);
        assert_eq!(r.initial_download_bytes, None);
    }

    #[test]
    fn install_job_reports_progress_and_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_tool(dir.path()).otherwise(report(Reply::new()));
        let (job, data_paths, tool) = job(dir.path(), tool);
        sign_in(&data_paths);
        let mut seen = Vec::new();
        let r = job.run(&element(ElementKind::Install), &Cancel::new(), &mut |p| seen.push(p));
        assert_eq!(r.status, DmStatus::Done, "{:?}", r.error);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].percent, 50.);
        let c = tool.calls();
        assert_eq!(c, ["install Calluna --platform Windows --base-path /games --skip-dlcs -y --skip-sdl"]);
        assert!(data_paths.legendary_library().exists());
    }

    fn sign_in(data_paths: &DataPaths) {
        std::fs::write(data_paths.legendary_config_dir().join("user.json"), json!({"account_id": "1", "displayName": "P"}).to_string())
            .unwrap();
        assert!(crate::user::is_logged_in(data_paths));
    }

    #[test]
    fn move_install_moves_the_folder_and_updates_legendary() {
        let dir = tempfile::tempdir().unwrap();
        let (job, data_paths, tool) = job(dir.path(), fake_tool(dir.path()));
        let src = dir.path().join("old").join("Control");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub").join("a.txt"), "x").unwrap();
        let new_parent = dir.path().join("new");
        let r = move_install(&data_paths, &job.legendary, "Calluna", src.to_str().unwrap(), new_parent.to_str().unwrap());
        assert!(r.ok, "{}", r.message);
        assert!(new_parent.join("Control").join("sub").join("a.txt").exists());
        assert!(!src.exists());
        assert_eq!(tool.calls()[0], format!("move Calluna {} --skip-move", new_parent.display()));
        let again = move_install(
            &data_paths,
            &job.legendary,
            "Calluna",
            new_parent.join("Control").to_str().unwrap(),
            new_parent.join("Control").join("x").to_str().unwrap(),
        );
        assert!(!again.ok);
        let clash = dir.path().join("clash").join("Control");
        std::fs::create_dir_all(&clash).unwrap();
        std::fs::write(clash.join("f"), "x").unwrap();
        let r = move_install(
            &data_paths,
            &job.legendary,
            "Calluna",
            new_parent.join("Control").to_str().unwrap(),
            dir.path().join("clash").to_str().unwrap(),
        );
        assert!(!r.ok && r.message.contains("not empty"));
    }

    #[test]
    fn prefix_removal_has_sanity_checks() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        let prefix = dir.path().join("pfx");
        std::fs::create_dir_all(prefix.join("drive_c")).unwrap();
        game_config::set_game_setting(&data_paths, "A", &home(), "winePrefix", json!(prefix.to_str().unwrap())).unwrap();
        assert!(matches!(remove_prefix(&data_paths, "A"), PrefixOutcome::Removed(_)));
        assert!(!prefix.exists());
        let other = dir.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("file"), "x").unwrap();
        game_config::set_game_setting(&data_paths, "B", &home(), "winePrefix", json!(other.to_str().unwrap())).unwrap();
        assert!(matches!(remove_prefix(&data_paths, "B"), PrefixOutcome::Skipped(_)));
        assert!(remove_prefix_note(&data_paths, "B").is_some_and(|n| n.contains("drive_c")));
        assert!(other.exists());
        let default_install = dir.path().join("Games/Heroic");
        std::fs::create_dir_all(default_install.join("drive_c")).unwrap();
        game_config::set_global_setting(&data_paths, &home(), "defaultInstallPath", json!(default_install.to_str().unwrap())).unwrap();
        game_config::set_game_setting(&data_paths, "C", &home(), "winePrefix", json!(default_install.to_str().unwrap())).unwrap();
        assert!(matches!(remove_prefix(&data_paths, "C"), PrefixOutcome::Skipped(_)));
        assert!(default_install.exists());
    }
}
