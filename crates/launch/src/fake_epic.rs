//! Fake `EpicGamesLauncher.exe` wrapper for Epic games that verify ownership through their parent
//! process (Rockstar Games Launcher titles such as GTA V, GTA V Enhanced and Red Dead Redemption 2,
//! Returnal, etc.), ported from Heroic's `USE_FAKE_EPIC_EXE` handling in
//! `storeManagers/legendary/games.ts`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use heronite_data::DataPaths;
use heronite_i18n::tr;

use crate::env::Env;
use crate::legendary::known_fixes_env;
use crate::legendary_install::sha256_of;
use crate::net::{Cancel, Net, CANCELLED};
use crate::plan::{PlanContext, PrepSpec};
use crate::prepare::{Notice, Prep};
use crate::probe::Probe;
use crate::settings::GameSettings;

/// Environment switch set by Heroic's `known_fixes.json` or the user.
pub const ENV_KEY: &str = "USE_FAKE_EPIC_EXE";
/// Variable `legendary` reads to insert a wrapper executable before the game.
pub const WRAPPER_ENV_KEY: &str = "LEGENDARY_WRAPPER_EXE";
/// Executable name expected by third-party launchers as parent process.
pub const EXE_NAME: &str = "EpicGamesLauncher.exe";
/// Windows path used inside Wine/Proton prefixes (matches Heroic).
pub const PREFIX_WIN_PATH: &str = r"C:\windows\command\EpicGamesLauncher.exe";

const REPO: &str = "BananaWorks07/heroic-epic-integration";
/// The release Heroic pins (`RELEASE_TAGS['epic-integration']`).
pub const VERSION: &str = "v0.4";
/// SHA-256 of `EpicGamesLauncher.exe` in [`VERSION`]: a download that does not match is never kept
/// or copied into a prefix.
pub const SHA256: &str = "1feb21e21e19cbb34e881791c8f2557769f59231e46850915d49a6d0c1ce4583";
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(30);

/// Result of preparing `EpicGamesLauncher.exe` before a launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeEpicOutcome {
    /// Pass this value as `LEGENDARY_WRAPPER_EXE`.
    Use(String),
    /// Not requested, or setup failed with a warning (launch without wrapper).
    Skip,
    /// The user stopped the launch while downloading.
    Cancelled,
}

pub fn download_url() -> String {
    format!("https://github.com/{REPO}/releases/download/{VERSION}/{EXE_NAME}")
}

/// `<data>/tools/epic/EpicGamesLauncher.exe`.
pub fn cached_exe(paths: &DataPaths) -> PathBuf {
    paths.tools_dir().join("epic").join(EXE_NAME)
}

/// Whether a `USE_FAKE_EPIC_EXE` value turns the wrapper on: anything other than absent, empty,
/// `"0"` or `"false"` (case-insensitive), matching Heroic.
pub fn is_enabled(value: Option<&str>) -> bool {
    match value.map(str::trim) {
        None | Some("") | Some("0") => false,
        Some(v) if v.eq_ignore_ascii_case("false") => false,
        Some(_) => true,
    }
}

/// Whether this Epic launch should run under the fake `EpicGamesLauncher.exe`.
pub(crate) fn is_requested(
    ctx: &PlanContext,
    probe: &dyn Probe,
    app_name: &str,
    settings: &GameSettings,
    env: &Env,
    store_managed: bool,
) -> bool {
    if store_managed {
        return false;
    }
    // Plan/user env shadows an inherited host value (so setting "" clears it).
    let effective_wrapper = env.get(WRAPPER_ENV_KEY).cloned().or_else(|| probe.env_var(WRAPPER_ENV_KEY));
    if effective_wrapper.is_some_and(|v| !v.trim().is_empty()) {
        return false;
    }
    if let Some((_, v)) = settings.env_options.iter().rev().find(|(k, _)| k == ENV_KEY) {
        return is_enabled(Some(v));
    }
    let fixes = known_fixes_env(ctx, "epic", app_name);
    if let Some(v) = fixes.get(ENV_KEY) {
        return is_enabled(Some(v));
    }
    let inherited = probe.env_var(ENV_KEY);
    is_enabled(inherited.as_deref())
}

/// Ensures the pinned `EpicGamesLauncher.exe` is in `<data>/tools/epic/`.
pub fn ensure(paths: &DataPaths, net: &dyn Net, cancel: Cancel) -> Result<PathBuf, String> {
    ensure_pinned(paths, net, cancel, SHA256, || {})
}

fn ensure_pinned(paths: &DataPaths, net: &dyn Net, cancel: Cancel, pin: &str, on_download: impl FnOnce()) -> Result<PathBuf, String> {
    static BUSY: Mutex<()> = Mutex::new(());
    let _guard = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let target = cached_exe(paths);
    if fs::symlink_metadata(&target).is_ok_and(|m| m.is_file()) && sha256_of(&target).is_ok_and(|sum| sum == pin) {
        return Ok(target);
    }
    if !net.is_online() {
        if target.exists() {
            return Err(format!(
                "{EXE_NAME} in Heronite's data folder is not the release Heronite expects, and there is no internet connection to download it again"
            ));
        }
        return Err(format!("{EXE_NAME} is not downloaded and there is no internet connection"));
    }
    if cancel() {
        return Err(CANCELLED.into());
    }
    on_download();
    let dir = target.parent().ok_or_else(|| format!("{EXE_NAME} has no folder"))?;
    fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let part = dir.join(format!("{EXE_NAME}.part"));
    let _ = fs::remove_file(&part);
    let fail = |msg: String| {
        let _ = fs::remove_file(&part);
        msg
    };
    net.download_within(&download_url(), &part, cancel, DOWNLOAD_LIMIT)
        .map_err(|e| fail(if e == CANCELLED { e } else { format!("downloading {EXE_NAME} failed: {e}") }))?;
    let sum = sha256_of(&part).map_err(|e| fail(format!("reading the downloaded {EXE_NAME}: {e}")))?;
    if sum != pin {
        return Err(fail(format!("the downloaded {EXE_NAME} is not the expected file (SHA-256 {sum})")));
    }
    heronite_platform::fs::rename_replacing(&part, &target).map_err(|e| fail(format!("installing {EXE_NAME}: {e}")))?;
    log::info!("{EXE_NAME} {VERSION} downloaded to {}", target.display());
    Ok(target)
}

fn check_dir_inside(path: &Path, prefix_canon: &Path) -> Result<PathBuf, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("checking {}: {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("refusing to follow non-directory or link in prefix: {}", path.display()));
    }
    let canon = fs::canonicalize(path).map_err(|e| format!("resolving {}: {e}", path.display()))?;
    if !canon.starts_with(prefix_canon) {
        return Err(format!("prefix path {} escapes {}", path.display(), prefix_canon.display()));
    }
    Ok(canon)
}

fn prefix_drive_c(settings: &GameSettings) -> Result<(PathBuf, PathBuf), String> {
    let prefix = Path::new(settings.wine_prefix.trim());
    if prefix.as_os_str().is_empty() {
        return Err("Wine prefix is empty".into());
    }
    let prefix_canon = fs::canonicalize(prefix).map_err(|e| format!("Wine prefix {}: {e}", prefix.display()))?;
    let candidates: [(Option<&str>, PathBuf); 2] = if settings.wine_version.kind == "proton" {
        [(Some("pfx"), prefix.join("pfx")), (None, prefix.to_path_buf())]
    } else {
        [(None, prefix.to_path_buf()), (Some("pfx"), prefix.join("pfx"))]
    };
    let mut rejected: Option<String> = None;
    for (sub, root) in candidates {
        if let Some(sub_name) = sub {
            let sub_path = prefix.join(sub_name);
            if fs::symlink_metadata(&sub_path).is_err() {
                continue;
            }
            if let Err(e) = check_dir_inside(&sub_path, &prefix_canon) {
                rejected = Some(e);
                continue;
            }
        }
        let drive_c = root.join("drive_c");
        if fs::symlink_metadata(&drive_c).is_err() {
            continue;
        }
        match check_dir_inside(&drive_c, &prefix_canon) {
            Ok(_) => return Ok((drive_c, prefix_canon)),
            Err(e) => rejected = Some(e),
        }
    }
    Err(rejected.unwrap_or_else(|| format!("Wine prefix has no drive_c: {}", settings.wine_prefix)))
}

fn open_or_create_subdir(parent: &Path, name: &str, prefix_canon: &Path) -> Result<PathBuf, String> {
    let entries = fs::read_dir(parent).map_err(|e| format!("reading {}: {e}", parent.display()))?;
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
            let path = entry.path();
            check_dir_inside(&path, prefix_canon)?;
            return Ok(path);
        }
    }
    let target = parent.join(name);
    if let Err(e) = fs::create_dir(&target) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(format!("creating {}: {e}", target.display()));
        }
    }
    check_dir_inside(&target, prefix_canon)?;
    Ok(target)
}

fn install_in_prefix(exe: &Path, settings: &GameSettings, pin: &str) -> Result<PathBuf, String> {
    let (drive_c, prefix_canon) = prefix_drive_c(settings)?;
    let windows = open_or_create_subdir(&drive_c, "windows", &prefix_canon)?;
    let command = open_or_create_subdir(&windows, "command", &prefix_canon)?;
    let dest = command.join(EXE_NAME);
    if let Ok(meta) = fs::symlink_metadata(&dest) {
        if meta.is_dir() {
            return Err(format!("{} is a directory", dest.display()));
        }
        // Only hash a regular file: avoids hanging on FIFOs/devices or
        // accepting a symlink pointing outside the prefix.
        if meta.is_file() && sha256_of(&dest).is_ok_and(|sum| sum == pin) {
            return Ok(dest);
        }
    }
    let bytes = fs::read(exe).map_err(|e| format!("reading {}: {e}", exe.display()))?;
    heronite_data::temps::write_atomic(&dest, &bytes, None).map_err(|e| format!("writing {}: {e}", dest.display()))?;
    Ok(dest)
}

#[cfg(test)]
static TEST_PIN: Mutex<Option<String>> = Mutex::new(None);
#[cfg(test)]
static TEST_PIN_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
pub(crate) struct TestPinGuard {
    prev: Option<String>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for TestPinGuard {
    fn drop(&mut self) {
        *TEST_PIN.lock().unwrap_or_else(|e| e.into_inner()) = self.prev.take();
    }
}

#[cfg(test)]
pub(crate) fn override_pin_for_test(pin: impl Into<String>) -> TestPinGuard {
    let lock = TEST_PIN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev = TEST_PIN.lock().unwrap_or_else(|e| e.into_inner()).replace(pin.into());
    TestPinGuard { prev, _lock: lock }
}

impl Prep<'_> {
    /// Prepares `EpicGamesLauncher.exe` when `spec.fake_epic_exe` is set and returns the
    /// `LEGENDARY_WRAPPER_EXE` value to pass to `legendary`.
    pub fn fake_epic_exe(&self, spec: &PrepSpec) -> FakeEpicOutcome {
        #[cfg(test)]
        let pin = TEST_PIN.lock().unwrap_or_else(|e| e.into_inner()).clone();
        #[cfg(test)]
        let pin = pin.as_deref().unwrap_or(SHA256);
        #[cfg(not(test))]
        let pin = SHA256;
        self.fake_epic_exe_pinned(spec, pin)
    }

    pub(crate) fn fake_epic_exe_pinned(&self, spec: &PrepSpec, pin: &str) -> FakeEpicOutcome {
        if !spec.fake_epic_exe {
            return FakeEpicOutcome::Skip;
        }
        if (self.cancel)() {
            return FakeEpicOutcome::Cancelled;
        }
        let exe = match ensure_pinned(self.paths, self.net, self.cancel, pin, || {
            self.notice(Notice::info("Downloading the Epic launcher wrapper...", tr!("Downloading the Epic launcher wrapper...")));
        }) {
            Ok(p) => p,
            Err(e) if e == CANCELLED => return FakeEpicOutcome::Cancelled,
            Err(e) => {
                self.notice(Notice::warn(
                    format!("Could not set up the Epic launcher wrapper: {e}"),
                    tr!("Could not set up the Epic launcher wrapper: {error}", error = e),
                ));
                return FakeEpicOutcome::Skip;
            }
        };
        if let Some(settings) = &spec.wine {
            if let Err(e) = install_in_prefix(&exe, settings, pin) {
                self.notice(Notice::warn(
                    format!("Could not set up the Epic launcher wrapper: {e}"),
                    tr!("Could not set up the Epic launcher wrapper: {error}", error = e),
                ));
                return FakeEpicOutcome::Skip;
            }
            return FakeEpicOutcome::Use(PREFIX_WIN_PATH.to_string());
        }
        FakeEpicOutcome::Use(exe.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::FakeNet;
    #[cfg(unix)]
    use crate::settings::WineVersion;
    #[cfg(unix)]
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicBool, Ordering};

    #[cfg(unix)]
    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[cfg(unix)]
    fn wine_settings(prefix: &Path, kind: &str) -> GameSettings {
        GameSettings {
            wine_prefix: prefix.to_string_lossy().into_owned(),
            wine_version: WineVersion { kind: kind.into(), ..Default::default() },
            ..Default::default()
        }
    }

    #[test]
    fn ensure_rejects_mismatched_hash_offline_and_mid_download_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("heronite"));
        let net = FakeNet::online().with_file(&download_url(), b"tampered".to_vec());
        let err = ensure(&paths, &net, &|| false).unwrap_err();
        assert!(err.contains("not the expected file"), "{err}");
        assert!(!cached_exe(&paths).exists());
        assert!(!cached_exe(&paths).with_file_name(format!("{EXE_NAME}.part")).exists());

        struct CancelDuringDownload;
        impl Net for CancelDuringDownload {
            fn is_online(&self) -> bool {
                true
            }
            fn get_json(&self, _: &str) -> Result<serde_json::Value, String> {
                unreachable!()
            }
            fn download(&self, _: &str, dest: &Path, cancel: Cancel) -> Result<(), String> {
                fs::write(dest, b"partial").unwrap();
                assert!(cancel());
                Err(CANCELLED.into())
            }
        }
        let cancelled = AtomicBool::new(false);
        let err = ensure_pinned(&paths, &CancelDuringDownload, &|| cancelled.load(Ordering::SeqCst), SHA256, || {
            cancelled.store(true, Ordering::SeqCst)
        })
        .unwrap_err();
        assert_eq!(err, CANCELLED);
        assert!(!cached_exe(&paths).exists());
        assert!(!cached_exe(&paths).with_file_name(format!("{EXE_NAME}.part")).exists());

        let offline = FakeNet::offline();
        let err = ensure(&paths, &offline, &|| false).unwrap_err();
        assert!(err.contains("no internet"), "{err}");

        fs::create_dir_all(cached_exe(&paths).parent().unwrap()).unwrap();
        fs::write(cached_exe(&paths), b"stale").unwrap();
        let err = ensure(&paths, &offline, &|| false).unwrap_err();
        assert!(err.contains("not the release Heronite expects"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn install_in_prefix_blocks_symlink_escapes_and_replaces_linked_dest() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("EpicGamesLauncher.exe");
        let body = b"MZ-wrapper-bytes";
        let pin = sha(body);
        fs::write(&src, body).unwrap();

        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();

        let pfx1 = dir.path().join("pfx-linked-command");
        fs::create_dir_all(pfx1.join("pfx/drive_c/windows")).unwrap();
        symlink(&outside, pfx1.join("pfx/drive_c/windows/command")).unwrap();
        assert!(install_in_prefix(&src, &wine_settings(&pfx1, "proton"), &pin).is_err());
        assert!(!outside.join(EXE_NAME).exists());

        let pfx2 = dir.path().join("pfx-linked-windows");
        fs::create_dir_all(pfx2.join("pfx/drive_c")).unwrap();
        symlink(&outside, pfx2.join("pfx/drive_c/windows")).unwrap();
        assert!(install_in_prefix(&src, &wine_settings(&pfx2, "proton"), &pin).is_err());
        assert!(!outside.join("command").exists());

        let pfx3 = dir.path().join("pfx-linked-root");
        fs::create_dir_all(&pfx3).unwrap();
        fs::create_dir_all(outside.join("drive_c")).unwrap();
        symlink(&outside, pfx3.join("pfx")).unwrap();
        assert!(install_in_prefix(&src, &wine_settings(&pfx3, "proton"), &pin).is_err());

        let pfx4 = dir.path().join("pfx-linked-dest");
        fs::create_dir_all(pfx4.join("pfx/drive_c/windows/command")).unwrap();
        let linked_target = outside.join("victim.bin");
        fs::write(&linked_target, body).unwrap();
        let dest_link = pfx4.join("pfx/drive_c/windows/command/EpicGamesLauncher.exe");
        symlink(&linked_target, &dest_link).unwrap();
        let dest = install_in_prefix(&src, &wine_settings(&pfx4, "proton"), &pin).unwrap();
        let meta = fs::symlink_metadata(&dest).unwrap();
        assert!(!meta.file_type().is_symlink() && meta.is_file());
        assert_eq!(fs::read(&dest).unwrap(), body);

        let pfx5 = dir.path().join("pfx-umu-layout");
        fs::create_dir_all(pfx5.join("drive_c/windows")).unwrap();
        symlink(&pfx5, pfx5.join("pfx")).unwrap();
        let dest = install_in_prefix(&src, &wine_settings(&pfx5, "proton"), &pin).unwrap();
        assert_eq!(dest, pfx5.join("drive_c/windows/command/EpicGamesLauncher.exe"));
        assert_eq!(fs::read(&dest).unwrap(), body);
    }
}
