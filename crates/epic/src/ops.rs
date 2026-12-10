//! Game operations through legendary (port of the `install`, `update`,
//! `repair`, `uninstall`, `moveInstall` and `importGame` parts of
//! `LegendaryGame`).

use std::path::Path;

use anyhow::{bail, Result};
use heronite_data::game_config;
use heronite_data::sideload::{self, PrefixOutcome};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde_json::{json, Value};

use crate::cmd::{Cancel, Legendary, Output};
use crate::info::install_info;
use crate::library;
use crate::manager::{Job, JobResult};
use crate::progress::{verification_percent, Progress, ProgressParser};
use crate::queue::{DmElement, DmStatus, ElementKind};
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

/// The user's folder, for `~` in the settings (`HOME`; Windows sets none
/// of its own: the profile folder there).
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
    let tags: Vec<&String> = sdl_tags.iter().filter(|t| !t.is_empty()).collect();
    if !tags.is_empty() {
        args.push("--install-tag=".into());
        for t in &tags {
            args.extend(["--install-tag".into(), (*t).clone()]);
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
    if tags.is_empty() {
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
    fn run_install(&self, el: &DmElement, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> JobResult {
        let p = &el.params;
        match third_party::managed_by(&p.game_info) {
            Some(Ok(provider)) => return self.run_third_party(el, provider, cancel, on_progress),
            Some(Err(app)) => return JobResult::error(format!("{} is managed by {app}, which is not supported", p.title())),
            None => {}
        }
        let platform = if p.platform_to_install.is_empty() { "Windows" } else { p.platform_to_install.as_str() };
        // Heroic scales progress by the manifest's download size. An update only
        // fetches the changed files, so there legendary's own percent is used.
        let total = match el.kind {
            ElementKind::Install => install_info(&self.data_paths, &self.legendary, &p.app_name, platform).map(|i| i.download_size()).ok(),
            ElementKind::Update => None,
        };
        let dl = DownloadSettings::load(&self.data_paths);
        let mut args = match el.kind {
            ElementKind::Install => install_args(&p.app_name, platform, &p.path, &p.sdl_list, &dl),
            ElementKind::Update => update_args("update", &p.app_name, &dl),
        };
        if p.ignore_free_space {
            args.push("--ignore-free-space".into());
        }
        let mut result = self.run_once(&args, total, cancel, on_progress);
        // Retry with a higher shared memory limit, like Heroic.
        if let Ok(out) = &result {
            if !out.success() && !out.aborted && out.stderr.contains("MemoryError:") && el.kind == ElementKind::Install {
                args.extend(["--max-shared-memory".into(), "5000".into()]);
                result = self.run_once(&args, total, cancel, on_progress);
            }
        }
        match result {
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
        }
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

    fn run_once(&self, args: &[String], total: Option<f64>, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<Output> {
        let mut parser = ProgressParser::new(total);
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

/// `uninstall` (`legendary uninstall -y`) and updates the library file. The
/// caller removes the prefix / settings afterwards if the user asked for it.
/// An EA app / Ubisoft Connect game only leaves `third-party-installed.json`
/// (the game itself lives inside the prefix, with its store app).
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

/// Drops `app_name` directly from legendary's `installed.json` (and
/// `third-party-installed.json`) without running the `legendary` binary,
/// then updates the library file. Used when `legendary` is unavailable or
/// fails to forget an entry whose files are already gone.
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

/// What follows a game leaving legendary's installed list: the library file,
/// where the install came from, and its first-launch setup (installed again,
/// it runs its prerequisites again on Windows).
fn after_removal(data_paths: &DataPaths, app_name: &str) {
    library::sync_logged(data_paths);
    heronite_data::install_origins::forget(data_paths, "legendary", app_name);
    heronite_launch::native_setup::forget(data_paths, "legendary", app_name);
}

/// `forceUninstall`: forget the install in `installed.json` but keep the files.
/// Falls back to removing the record directly if `legendary` fails.
pub fn force_uninstall(data_paths: &DataPaths, legendary: &Legendary, app_name: &str) -> OpResult {
    drop_install(data_paths, legendary, app_name, &[])
}

/// [`force_uninstall`] that never runs the game's own uninstaller
/// (`--skip-uninstaller`): what is left in the folder stays as it is.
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

/// Forgets an installed Epic game without requiring `legendary` to be installed
/// (tries `legendary uninstall --keep-files --skip-uninstaller` when
/// available, else edits `installed.json` directly). The game's own
/// uninstaller never runs.
pub fn forget(data_paths: &DataPaths, app_name: &str) -> OpResult {
    match Legendary::locate(data_paths) {
        Ok(lg) => forget_with(data_paths, &lg, app_name),
        Err(_) => match remove_installed_record(data_paths, app_name) {
            Ok(()) => OpResult::ok(tr!("Removed from the installed games")),
            Err(err) => OpResult::err(format!("{err:#}")),
        },
    }
}

/// The game's folder was moved or renamed outside the app: checks that
/// `folder` holds the game, then has legendary point the install at it
/// without moving anything. legendary keeps the folder's own name (only the
/// parent changes), so a renamed folder is refused with a hint.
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

/// What may end a folder path: `/`, and `\` on Windows (legendary writes
/// `C:\Games\Control` there).
const SEPARATORS: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };

/// Folder names compare the way the file system does: without case on
/// Windows.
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

/// `moveOnUnix` + `changeGameInstallPath`: moves the install folder into
/// `new_parent` and tells legendary where it is now (resumable, see
/// [`crate::moves`]).
pub fn move_install(data_paths: &DataPaths, legendary: &Legendary, app_name: &str, install_path: &str, new_parent: &str) -> OpResult {
    crate::moves::move_install(data_paths, legendary, app_name, install_path, new_parent)
}

/// `removePrefix`: deletes the game's Wine prefix, with Heroic's sanity checks
/// (see [`sideload::remove_prefix`]); `Skipped` says why it was kept.
pub fn remove_prefix(data_paths: &DataPaths, app_name: &str) -> PrefixOutcome {
    sideload::remove_prefix(data_paths, app_name, &home())
}

/// [`remove_prefix`] for an uninstall: `Some(note)` when the prefix stayed,
/// for the toast.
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

/// Writes the Wine settings picked in the install dialog (Heroic's
/// `writeConfig` at install time on Linux).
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

/// Removes `<path>/<folder_name>` (the partial download of a cancelled
/// install). Refuses anything that is not a plain folder name.
pub fn remove_partial_download(path: &str, folder_name: &str) -> bool {
    if path.is_empty() || folder_name.is_empty() || folder_name.contains(SEPARATORS) || folder_name == ".." || folder_name == "." {
        return false;
    }
    let target = Path::new(path.trim_matches('\'')).join(folder_name);
    target.is_dir() && std::fs::remove_dir_all(target).is_ok()
}

impl JobResult {
    pub fn done() -> Self {
        Self { status: DmStatus::Done, error: None }
    }
    pub fn abort() -> Self {
        Self { status: DmStatus::Abort, error: None }
    }
    pub fn error(message: impl Into<String>) -> Self {
        Self { status: DmStatus::Error, error: Some(message.into()) }
    }
}

/// Convenience: errors if legendary is not logged in.
pub fn ensure_logged_in(data_paths: &DataPaths) -> Result<()> {
    if !crate::user::is_logged_in(data_paths) {
        bail!(tr!("Log in to your Epic account first"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testing::{fake_tool, FakeTool, Reply};
    use crate::queue::InstallParams;

    fn dl() -> DownloadSettings {
        DownloadSettings::default()
    }

    #[test]
    fn an_apostrophe_in_the_install_folder_is_kept() {
        let base_path = |path: &str| {
            let args = install_args("A", "Windows", path, &[], &dl());
            args[args.iter().position(|a| a == "--base-path").unwrap() + 1].clone()
        };
        // Legendary runs without a shell: the folder is what the user picked.
        assert_eq!(base_path("/mnt/Rafa's SSD/Games"), "/mnt/Rafa's SSD/Games");
        // The quotes wrapping a path (old configs) are not part of it.
        assert_eq!(base_path("'/g/Control'"), "/g/Control");
        assert_eq!(base_path("'/mnt/Rafa's SSD'"), "/mnt/Rafa's SSD");
    }

    #[test]
    fn install_arguments_follow_heroics_order() {
        assert_eq!(
            install_args("Calluna", "Windows", "/g/Control", &[], &dl()),
            ["install", "Calluna", "--platform", "Windows", "--base-path", "/g/Control", "--skip-dlcs", "-y", "--skip-sdl"]
        );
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

    /// legendary's progress report (stderr).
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
    fn install_job_reports_progress_and_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_tool(dir.path())
            .on(&["info"], info(r#"{"manifest": {"download_size": 209715200, "disk_size": 1}}"#))
            .otherwise(report(Reply::new()));
        let (job, data_paths, tool) = job(dir.path(), tool);
        sign_in(&data_paths);
        let mut seen = Vec::new();
        let r = job.run(&element(ElementKind::Install), &Cancel::new(), &mut |p| seen.push(p));
        assert_eq!(r.status, DmStatus::Done, "{:?}", r.error);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].percent, 50.);
        let c = tool.calls();
        assert_eq!(c[0], "info Calluna --json --platform Windows");
        assert_eq!(c[1], "install Calluna --platform Windows --base-path /games --skip-dlcs -y --skip-sdl");
        // The library file was rebuilt (empty metadata folder -> no games).
        assert!(data_paths.legendary_library().exists());
    }

    /// Windows: legendary gets the folder as Windows writes it.
    #[test]
    fn a_windows_base_path_reaches_legendary_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_tool(dir.path()).on(&["info"], info(r#"{"manifest": {"download_size": 1}}"#));
        let (job, _, tool) = job(dir.path(), tool);
        let mut el = element(ElementKind::Install);
        el.params.path = r"D:\Games\Epic".into();
        assert_eq!(job.run(&el, &Cancel::new(), &mut |_| {}).status, DmStatus::Done);
        assert_eq!(tool.calls()[1], r"install Calluna --platform Windows --base-path D:\Games\Epic --skip-dlcs -y --skip-sdl");
    }

    #[test]
    fn update_job_uses_the_update_command() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_tool(dir.path()).on(&["info"], info(r#"{"manifest": {"download_size": 1}}"#));
        let (job, _, tool) = job(dir.path(), tool);
        let r = job.run(&element(ElementKind::Update), &Cancel::new(), &mut |_| {});
        assert_eq!(r.status, DmStatus::Done);
        assert_eq!(tool.calls(), ["update Calluna -y --skip-sdl"]);
    }

    #[test]
    fn failures_and_unsupported_stores_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let tool =
            fake_tool(dir.path()).on(&["info"], info(r#"{"manifest": {}}"#)).otherwise(Reply::new().err("[cli] ERROR: disk full").exit(1));
        let (job, _, _tool) = job(dir.path(), tool);
        let r = job.run(&element(ElementKind::Install), &Cancel::new(), &mut |_| {});
        assert_eq!(r.status, DmStatus::Error);
        assert!(r.error.unwrap().contains("disk full"));
        let mut third = element(ElementKind::Install);
        third.params.game_info = json!({"title": "Overwatch", "thirdPartyManagedApp": "Battle.net"});
        let r = job.run(&third, &Cancel::new(), &mut |_| {});
        assert_eq!(r.status, DmStatus::Error);
        assert!(r.error.unwrap().contains("Battle.net, which is not supported"));
    }

    #[test]
    fn ea_and_ubisoft_games_install_and_uninstall_without_legendary() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_tool(dir.path()).otherwise(Reply::new().err("called").exit(1));
        let (job, data_paths, tool) = job(dir.path(), tool);
        // The installer is already there: nothing to download.
        let redist = third_party::redist_dir(&data_paths);
        std::fs::create_dir_all(&redist).unwrap();
        std::fs::write(redist.join("UbisoftConnectInstaller.exe"), "MZ").unwrap();
        let mut el = element(ElementKind::Install);
        el.params.app_name = "Anchovy".into();
        el.params.path = "thirdParty".into();
        el.params.game_info = json!({"title": "Rayman Legends", "thirdPartyManagedApp": "UbisoftConnect"});
        // Signed out, the listed game is updated in place.
        let listed_game = json!([{"app_name": "Anchovy", "title": "Rayman Legends", "is_installed": false, "install": {}}]);
        crate::cache_store::CacheStore::library(&data_paths).set("library", listed_game).unwrap();
        let r = job.run(&el, &Cancel::new(), &mut |_| {});
        assert_eq!(r.status, DmStatus::Done, "{:?}", r.error);
        assert!(third_party::is_installed(&data_paths, "Anchovy"));
        assert!(tool.calls().is_empty(), "legendary must not run");
        let doc = heronite_data::json_store::read_value(&data_paths.legendary_library()).unwrap();
        assert_eq!(doc["library"][0]["is_installed"], true);
        assert_eq!(doc["library"][0]["install"]["platform"], "Windows");

        let r = uninstall(&data_paths, &job.legendary, "Anchovy");
        assert!(r.ok, "{}", r.message);
        assert!(!third_party::is_installed(&data_paths, "Anchovy"));
        assert!(tool.calls().is_empty(), "legendary must not run");
    }

    #[test]
    fn memory_errors_retry_with_more_shared_memory() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_tool(dir.path())
            .on(&["info"], info(r#"{"manifest": {"download_size": 1}}"#))
            .on(&["--max-shared-memory"], Reply::new())
            .otherwise(Reply::new().err("MemoryError: x").exit(1));
        let (job, _, tool) = job(dir.path(), tool);
        let r = job.run(&element(ElementKind::Install), &Cancel::new(), &mut |_| {});
        assert_eq!(r.status, DmStatus::Done);
        assert!(tool.calls().last().unwrap().ends_with("--max-shared-memory 5000"));
    }

    #[test]
    fn cancelled_jobs_abort() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_tool(dir.path())
            .on(&["info"], info(r#"{"manifest": {"download_size": 1}}"#))
            .otherwise(Reply::new().sleep(std::time::Duration::from_secs(30)));
        let (job, _, _tool) = job(dir.path(), tool);
        let cancel = Cancel::new();
        let c = cancel.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(600));
            c.request();
        });
        let started = std::time::Instant::now();
        let r = job.run(&element(ElementKind::Install), &cancel, &mut |_| {});
        t.join().unwrap();
        assert_eq!(r.status, DmStatus::Abort);
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
    }

    #[test]
    fn uninstall_import_and_force_uninstall_commands() {
        let dir = tempfile::tempdir().unwrap();
        let (job, data_paths, tool) = job(dir.path(), fake_tool(dir.path()));
        assert!(uninstall(&data_paths, &job.legendary, "Calluna").ok);
        assert!(force_uninstall(&data_paths, &job.legendary, "Calluna").ok);
        assert!(forget_with(&data_paths, &job.legendary, "Calluna").ok);
        let game_dir = dir.path().join("game");
        std::fs::create_dir_all(&game_dir).unwrap();
        assert!(import_game(&data_paths, &job.legendary, "Calluna", game_dir.to_str().unwrap(), "Windows").ok);
        assert!(!import_game(&data_paths, &job.legendary, "Calluna", "/nonexistent-dir", "Windows").ok);
        let c = tool.calls();
        assert_eq!(c[0], "uninstall Calluna -y");
        assert_eq!(c[1], "uninstall Calluna -y --keep-files");
        assert_eq!(c[2], "uninstall Calluna -y --keep-files --skip-uninstaller");
        assert_eq!(c[3], format!("import Calluna {} --with-dlcs --platform Windows", game_dir.display()));
    }

    #[test]
    fn an_uninstalled_game_runs_its_first_launch_setup_again() {
        let dir = tempfile::tempdir().unwrap();
        let (job, data_paths, _tool) = job(dir.path(), fake_tool(dir.path()));
        heronite_launch::native_setup::record(&data_paths, "legendary", "Calluna", "/games/Control").unwrap();
        assert!(uninstall(&data_paths, &job.legendary, "Calluna").ok);
        assert!(!heronite_launch::native_setup::is_recorded(&data_paths, "legendary", "Calluna", "/games/Control"));
    }

    /// legendary's installed list holds `apps`, and the library file lists
    /// them as installed.
    fn installed_and_listed(data_paths: &DataPaths, apps: &[&str]) {
        let installed: serde_json::Map<String, Value> =
            apps.iter().map(|a| (a.to_string(), json!({"app_name": a, "install_path": format!("/g/{a}")}))).collect();
        std::fs::write(data_paths.legendary_config_dir().join("installed.json"), Value::Object(installed).to_string()).unwrap();
        let games: Vec<Value> = apps.iter().map(|a| json!({"app_name": a, "is_installed": true})).collect();
        crate::cache_store::CacheStore::library(data_paths).set("library", json!(games)).unwrap();
    }

    fn write_metadata(data_paths: &DataPaths, app: &str) {
        let dir = library::metadata_dir(data_paths);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{app}.json")),
            json!({"app_name": app, "metadata": {"title": app, "releaseInfo": [{"platform": ["Windows"]}]}}).to_string(),
        )
        .unwrap();
    }

    fn sign_in(data_paths: &DataPaths) {
        std::fs::write(data_paths.legendary_config_dir().join("user.json"), json!({"account_id": "1", "displayName": "P"}).to_string())
            .unwrap();
        assert!(crate::user::is_logged_in(data_paths));
    }

    /// The library file's games, by app name.
    fn listed(data_paths: &DataPaths) -> Vec<String> {
        let doc = heronite_data::json_store::read_value(&data_paths.legendary_library()).unwrap();
        doc.get("library")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|g| g["app_name"].as_str().map(String::from))
            .collect()
    }

    #[test]
    fn signed_out_forgetting_keeps_only_the_games_still_installed() {
        use heronite_data::install_origins::{self, Origin};
        let dir = tempfile::tempdir().unwrap();
        // legendary forgets Calluna; for anything else it fails and the record is dropped here.
        let forgot = Reply::new().write_file("${LEGENDARY_CONFIG_PATH}/installed.json", r#"{"Alba": {"app_name": "Alba"}}"#);
        let tool = fake_tool(dir.path()).on(&["uninstall", "Calluna"], forgot).otherwise(Reply::new().exit(1));
        let (job, data_paths, _tool) = job(dir.path(), tool);
        installed_and_listed(&data_paths, &["Calluna", "Alba"]);
        // A rebuild from the metadata would keep Calluna and lose Alba.
        write_metadata(&data_paths, "Calluna");
        install_origins::record(&data_paths, "legendary", "Calluna", Origin::EpicLauncher, "/g/Calluna").unwrap();

        assert!(forget_with(&data_paths, &job.legendary, "Calluna").ok);
        assert_eq!(listed(&data_paths), ["Alba"]);
        assert!(install_origins::get(&data_paths, "legendary", "Calluna").is_none());
        assert!(forget_with(&data_paths, &job.legendary, "Alba").ok);
        assert!(library::installed_games(&data_paths).is_empty());
        assert_eq!(heronite_data::json_store::read_value(&data_paths.legendary_library()).unwrap(), json!({}));
    }

    #[test]
    fn expired_sign_in_forgetting_keeps_the_owned_games() {
        let dir = tempfile::tempdir().unwrap();
        let (_job, data_paths, _tool) = job(dir.path(), fake_tool(dir.path()));
        // legendary dropped `user.json` but kept the account's whole library.
        installed_and_listed(&data_paths, &["Alba", "Calluna"]);
        let library = crate::cache_store::CacheStore::library(&data_paths);
        let mut games = library.get("library").unwrap();
        games.as_array_mut().unwrap().insert(1, json!({"app_name": "Owned", "title": "Owned", "is_installed": false, "install": {}}));
        library.set("library", games).unwrap();

        remove_installed_record(&data_paths, "Alba").unwrap();
        assert_eq!(listed(&data_paths), ["Owned", "Calluna"]);
        let doc = heronite_data::json_store::read_value(&data_paths.legendary_library()).unwrap();
        assert_eq!(doc["library"][0]["is_installed"], false);
        assert_eq!(doc["library"][1]["is_installed"], true);
        assert_eq!(doc["library"][1]["install"]["install_path"], "/g/Calluna");
    }

    #[test]
    fn signed_in_forgetting_keeps_the_game_listed_as_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let (_job, data_paths, _tool) = job(dir.path(), fake_tool(dir.path()));
        sign_in(&data_paths);
        installed_and_listed(&data_paths, &["Calluna"]);
        write_metadata(&data_paths, "Calluna");
        remove_installed_record(&data_paths, "Calluna").unwrap();
        assert_eq!(listed(&data_paths), ["Calluna"]);
        let doc = heronite_data::json_store::read_value(&data_paths.legendary_library()).unwrap();
        assert_eq!(doc["library"][0]["is_installed"], false);
    }

    #[test]
    fn relocate_checks_the_folder_then_tells_legendary() {
        let dir = tempfile::tempdir().unwrap();
        let (job, data_paths, tool) = job(dir.path(), fake_tool(dir.path()));
        let old = if cfg!(windows) { r"D:\old\Control" } else { "/old/Control" };
        std::fs::write(
            data_paths.legendary_config_dir().join("installed.json"),
            json!({"Calluna": {"install_path": old, "executable": "Bin\\Control.exe"}}).to_string(),
        )
        .unwrap();
        let moved = dir.path().join("disk2").join("Control");
        std::fs::create_dir_all(moved.join("Bin")).unwrap();
        // Not the game yet: its executable is missing.
        assert!(!relocate(&data_paths, &job.legendary, "Calluna", moved.to_str().unwrap()).ok);
        std::fs::write(moved.join("Bin").join("Control.exe"), "").unwrap();
        let renamed = dir.path().join("disk2").join("Ctrl");
        std::fs::create_dir_all(&renamed).unwrap();
        let r = relocate(&data_paths, &job.legendary, "Calluna", renamed.to_str().unwrap());
        assert!(!r.ok && r.message.contains("Control"), "a renamed folder is refused: {}", r.message);
        assert!(!relocate(&data_paths, &job.legendary, "Other", moved.to_str().unwrap()).ok, "not installed");
        assert!(!relocate(&data_paths, &job.legendary, "Calluna", "/nonexistent-dir/Control").ok);
        assert!(tool.calls().is_empty(), "nothing ran yet");
        let sep = std::path::MAIN_SEPARATOR;
        let r = relocate(&data_paths, &job.legendary, "Calluna", &format!("{}{sep}", moved.display()));
        assert!(r.ok, "{}", r.message);
        assert_eq!(tool.calls(), [format!("move Calluna {} --skip-move", moved.parent().unwrap().display())]);
    }

    /// Windows' folder names ignore case: `control` is the game's `Control`.
    #[cfg(windows)]
    #[test]
    fn relocate_ignores_the_case_of_the_folder_name_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        let (job, data_paths, tool) = job(dir.path(), fake_tool(dir.path()));
        std::fs::write(
            data_paths.legendary_config_dir().join("installed.json"),
            json!({"Calluna": {"install_path": r"C:\Games\Control", "executable": "Control.exe"}}).to_string(),
        )
        .unwrap();
        let moved = dir.path().join("control");
        std::fs::create_dir_all(&moved).unwrap();
        std::fs::write(moved.join("Control.exe"), "").unwrap();
        let r = relocate(&data_paths, &job.legendary, "Calluna", moved.to_str().unwrap());
        assert!(r.ok, "{}", r.message);
        assert_eq!(tool.calls().len(), 1);
    }

    #[test]
    fn import_errors_come_from_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_tool(dir.path()).otherwise(Reply::new().err("[cli] ERROR: Game is not in the library"));
        let (job, data_paths, _tool) = job(dir.path(), tool);
        let r = import_game(&data_paths, &job.legendary, "x", dir.path().to_str().unwrap(), "Windows");
        assert!(!r.ok);
        assert!(r.message.contains("not in the library"));
    }

    #[test]
    fn repair_reports_verification_and_download() {
        let dir = tempfile::tempdir().unwrap();
        let tool = fake_tool(dir.path())
            .on(&["info"], info(r#"{"manifest": {"download_size": 1}}"#))
            .otherwise(report(Reply::new().err("[cli] INFO: Verification progress: 1/2 (50.0%) [10 MiB/s]")));
        let (job, data_paths, _tool) = job(dir.path(), tool);
        let mut updates = Vec::new();
        let r = repair(&data_paths, &job.legendary, "Calluna", &Cancel::new(), |u| updates.push(u));
        assert!(r.ok, "{}", r.message);
        assert_eq!(updates[0], RepairUpdate::Verifying(50.));
        assert!(matches!(updates[1], RepairUpdate::Downloading(_)));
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
        // Into itself, and onto a non-empty destination: refused.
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
        // A folder without drive_c/pfx is left alone.
        let other = dir.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("file"), "x").unwrap();
        game_config::set_game_setting(&data_paths, "B", &home(), "winePrefix", json!(other.to_str().unwrap())).unwrap();
        assert!(matches!(remove_prefix(&data_paths, "B"), PrefixOutcome::Skipped(_)));
        assert!(remove_prefix_note(&data_paths, "B").is_some_and(|n| n.contains("drive_c")));
        assert!(other.exists());
        // The default install path is never deleted (a temp one: never touch real folders in tests).
        let default_install = dir.path().join("Games/Heroic");
        std::fs::create_dir_all(default_install.join("drive_c")).unwrap();
        game_config::set_global_setting(&data_paths, &home(), "defaultInstallPath", json!(default_install.to_str().unwrap())).unwrap();
        game_config::set_game_setting(&data_paths, "C", &home(), "winePrefix", json!(default_install.to_str().unwrap())).unwrap();
        assert!(matches!(remove_prefix(&data_paths, "C"), PrefixOutcome::Skipped(_)));
        assert!(default_install.exists());
    }

    #[test]
    fn partial_downloads_are_removed_only_for_plain_folder_names() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Control");
        std::fs::create_dir_all(&game).unwrap();
        assert!(!remove_partial_download(dir.path().to_str().unwrap(), "../x"));
        assert!(!remove_partial_download(dir.path().to_str().unwrap(), ""));
        assert!(game.exists());
        assert!(remove_partial_download(dir.path().to_str().unwrap(), "Control"));
        assert!(!game.exists());
    }

    #[test]
    fn wine_choices_are_written_to_the_game_config() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        let wine = json!({"bin": "/p/proton", "name": "GE", "type": "proton"});
        write_wine_config(&data_paths, "Calluna", "/pfx/Control", Some(&wine)).unwrap();
        let s = game_config::game_overrides(&data_paths, "Calluna");
        assert_eq!(s["winePrefix"], "/pfx/Control");
        assert_eq!(s["wineVersion"]["name"], "GE");
        assert_eq!(s["wineCrossoverBottle"], "");
        let raw = std::fs::read_to_string(data_paths.game_config("Calluna")).unwrap();
        assert!(raw.contains("\n  \"Calluna\""), "2-space indent expected");
    }
}
