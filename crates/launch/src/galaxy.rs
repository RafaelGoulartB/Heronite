//! GOG Galaxy's communication service for GOG games.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use heronite_data::DataPaths;
use heronite_i18n::tr;

use crate::net::{Cancel, Net};
use crate::plan::{Command, PlanContext};
use crate::prepare::{run_wait, Notice, Prep};
use crate::settings::GameSettings;
use crate::store_tools::COMET;
use crate::wine_tools::wine_command;

/// The port the SDK connects to.
pub const PORT: u16 = 9977;
/// The Windows service the SDK looks for.
pub const SERVICE_NAME: &str = "GalaxyCommunication";
/// Where GOG Galaxy keeps the service, in a Wine prefix (on Windows, under `%ProgramData%`).
pub const SERVICE_EXE: &str = r"C:\ProgramData\GOG.com\Galaxy\redists\GalaxyCommunication.exe";
const DUMMY_FILES: [&str; 2] = ["GalaxyCommunication.exe", "update-permissions.exe"];
const REGISTER_SCRIPT: &str = "@echo off\r
set \"target=%ProgramData%\\GOG.com\\Galaxy\\redists\"\r
if not exist \"%target%\" mkdir \"%target%\" || exit /b 1\r
icacls \"%target%\" /setowner *S-1-5-32-544 /T >nul || exit /b 1\r
icacls \"%target%\" /reset /T >nul\r
icacls \"%target%\" /inheritance:r /grant:r *S-1-5-18:(OI)(CI)F *S-1-5-32-544:(OI)(CI)F *S-1-5-32-545:(OI)(CI)RX >nul || exit /b 1\r
copy /y \"%~dp0GalaxyCommunication.exe\" \"%target%\\GalaxyCommunication.exe\" >nul || exit /b 1\r
sc create GalaxyCommunication binPath= \"\\\"%target%\\GalaxyCommunication.exe\\\"\" obj= \"NT AUTHORITY\\LocalService\" password= \"\" >nul\r
\"%~dp0update-permissions.exe\"\r
";
const REGISTER_SCRIPT_NAME: &str = "register-galaxy-service.bat";
const DUMMY_ASSET: &str = "dummy-service.zip";
const DUMMY_ZIP_SHA256: &str = "e89e837fb33d11e4757fe4ff46255ea35d95e1ed32750ef804a28bee8ef7de53";
const DUMMY_SHA256: [&str; 2] = [
    "9c834cfbc106bbab314c78ce3ca8b66807fa3e2f59efee62c2a5b0728ea8d1e3",
    "431d952ebb1d082dcf5dcb8b1db6e117d6bbf8ad0755fb4d448952c5edd45921",
];
const WINE_TIMEOUT: Duration = Duration::from_secs(45);
/// How long a launch waits for [`GalaxyAccount::login`] (gogdl refreshes the tokens in a second or
/// two; a bad network may hang it).
pub const LOGIN_LIMIT: Duration = Duration::from_secs(30);
/// How long a launch waits for Comet's first download (about 15 MB); past it the game starts
/// without Comet, and the download goes on for the next launch.
pub const DOWNLOAD_LIMIT: Duration = Duration::from_secs(60);

/// The GOG account Comet signs in with.
#[derive(Clone, PartialEq, Eq)]
pub struct GalaxyLogin {
    pub access_token: String,
    pub refresh_token: String,
    /// The Galaxy user id (`galaxyUserId`).
    pub user_id: String,
    pub username: String,
}

impl std::fmt::Debug for GalaxyLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GalaxyLogin").field("user_id", &self.user_id).field("username", &self.username).finish_non_exhaustive()
    }
}

/// What Comet needs from the GOG side, implemented by the app because the store crates depend on
/// this one.
pub trait GalaxyAccount: Send + Sync {
    /// The signed-in account with fresh tokens; `Ok(None)` when Comet is turned off or nobody is
    /// signed in to GOG.
    fn login(&self) -> Result<Option<GalaxyLogin>, String>;
}

/// Comet serving `login`'s account until it is stopped.
pub fn comet_command(bin: &str, login: &GalaxyLogin) -> Command {
    let args = [
        "--access-token",
        &login.access_token,
        "--refresh-token",
        &login.refresh_token,
        "--user-id",
        &login.user_id,
        "--username",
        &login.username,
    ];
    Command { program: bin.to_string(), args: args.map(String::from).to_vec(), ..Default::default() }
}

/// The command of [`comet_command`] for the logs, without the tokens.
pub fn log_line(bin: &str, login: &GalaxyLogin) -> String {
    format!("{bin} --access-token <hidden> --refresh-token <hidden> --user-id {} --username {}", login.user_id, login.username)
}

/// Whether something already listens on [`PORT`] (GOG Galaxy, a Comet of another launcher, or ours
/// still finishing).
pub fn port_taken() -> bool {
    std::net::TcpListener::bind(("127.0.0.1", PORT)).is_err()
}

/// Waits up to `wait` for the port to be free.
pub fn wait_for_port(wait: Duration, cancel: Cancel) -> bool {
    let until = Instant::now() + wait;
    loop {
        if !port_taken() {
            return true;
        }
        if Instant::now() >= until || cancel() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// `<data>/tools/comet/dummy-service`: the files of [`DUMMY_FILES`].
pub fn dummy_service_dir(paths: &DataPaths) -> PathBuf {
    paths.tools_dir().join("comet").join("dummy-service")
}

/// The folder with Comet's dummy service, downloaded the first time (and again when its files are
/// not the pinned ones).
pub fn ensure_dummy_service(paths: &DataPaths, net: &dyn Net, cancel: Cancel) -> Result<PathBuf, String> {
    ensure_dummy_service_pinned(paths, net, cancel, DUMMY_ZIP_SHA256, &DUMMY_SHA256)
}

fn ensure_dummy_service_pinned(
    paths: &DataPaths,
    net: &dyn Net,
    cancel: Cancel,
    zip_pin: &str,
    pins: &[&str; 2],
) -> Result<PathBuf, String> {
    static BUSY: Mutex<()> = Mutex::new(());
    let _guard = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let dir = dummy_service_dir(paths);
    let pinned = |name: &str, pin: &str| crate::legendary_install::sha256_of(&dir.join(name)).is_ok_and(|sum| sum == pin);
    if DUMMY_FILES.iter().zip(pins).all(|(f, pin)| pinned(f, pin)) {
        return Ok(dir);
    }
    if !net.is_online() {
        if DUMMY_FILES.iter().any(|f| dir.join(f).exists()) {
            return Err("Comet's dummy service in Heronite's data folder is not the release Heronite expects, and there is no internet connection to download it again".into());
        }
        return Err("Comet's dummy service is not downloaded and there is no internet connection".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let zip = dir.join(format!("{DUMMY_ASSET}.part"));
    let result = net.download(&COMET.download_url(DUMMY_ASSET), &zip, cancel).and_then(|()| {
        let sum = crate::legendary_install::sha256_of(&zip).map_err(|e| format!("{}: {e}", zip.display()))?;
        if sum != zip_pin {
            return Err(format!("{DUMMY_ASSET} is not the expected file (SHA-256 {sum})"));
        }
        extract(&zip, &dir, pins)
    });
    let _ = std::fs::remove_file(&zip);
    result.map(|()| dir).map_err(|e| format!("getting Comet's dummy service: {e}"))
}

fn extract(zip: &Path, dir: &Path, pins: &[&str; 2]) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let file = std::fs::File::open(zip).map_err(|e| format!("{}: {e}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("{}: {e}", zip.display()))?;
    let mut files = Vec::with_capacity(DUMMY_FILES.len());
    for (name, pin) in DUMMY_FILES.iter().zip(pins) {
        let mut entry = archive.by_name(name).map_err(|e| format!("{name} in {}: {e}", zip.display()))?;
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| format!("{name}: {e}"))?;
        let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        if sum != *pin {
            return Err(format!("{name} in {DUMMY_ASSET} is not the expected file (SHA-256 {sum})"));
        }
        files.push((name, bytes));
    }
    for (name, bytes) in files {
        let dest = dir.join(name);
        heronite_data::temps::write_atomic(&dest, &bytes, None).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    Ok(())
}

fn prefix_root(settings: &GameSettings) -> Option<PathBuf> {
    let prefix = Path::new(settings.wine_prefix.trim());
    if prefix.as_os_str().is_empty() {
        return None;
    }
    [prefix.join("pfx"), prefix.to_path_buf()].into_iter().find(|p| p.join("drive_c").is_dir())
}

fn service_in_prefix(root: &Path) -> PathBuf {
    root.join("drive_c/ProgramData/GOG.com/Galaxy/redists/GalaxyCommunication.exe")
}

impl Prep<'_> {
    /// Puts Comet's dummy service (`dir`, from [`ensure_dummy_service`]) into the game's prefix and
    /// registers it, once per prefix (`prepareWineLaunch` with `cometSupport`).
    pub(crate) fn galaxy_service_in_prefix(&self, settings: &GameSettings, dir: &Path) {
        let Some(root) = prefix_root(settings) else { return };
        let target = service_in_prefix(&root);
        if target.is_file() {
            return;
        }
        self.notice(Notice::info(
            "Setting up GOG Galaxy's service in the prefix...",
            tr!("Setting up GOG Galaxy's service in the prefix..."),
        ));
        let ctx = PlanContext::load(self.paths);
        let binpath = format!("binpath={SERVICE_EXE}");
        let commands: [Vec<&str>; 2] = [
            vec!["sc", "create", SERVICE_NAME, &binpath],
            // Some SDK versions read where GOG Galaxy is installed.
            vec![
                "reg",
                "add",
                r"HKLM\SOFTWARE\WOW6432Node\GOG.com\GalaxyClient\paths",
                "/v",
                "client",
                "/t",
                "REG_SZ",
                "/d",
                r"C:\Program Files\GOG Galaxy",
                "/f",
            ],
        ];
        let mut done = true;
        for (i, parts) in commands.into_iter().enumerate() {
            let parts: Vec<String> = parts.into_iter().map(String::from).collect();
            let ok = match wine_command(&ctx, self.probe, settings, parts.clone()) {
                Ok(cmd) => run_wait(self.spawner, &cmd, WINE_TIMEOUT, self.cancel),
                Err(e) => {
                    log::warn!("{e}");
                    false
                }
            };
            if !ok {
                log::warn!("`{}` in the prefix did not succeed", parts.join(" "));
                // `sc create` also fails for a service the prefix already
                // has: `reg add` (which overwrites) decides.
                done &= i == 0;
            }
        }
        if !done || (self.cancel)() {
            return;
        }
        // The service's file marks the prefix as set up: copied last, so a
        // setup cut short runs again at the next launch.
        let copied = target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::copy(dir.join(DUMMY_FILES[0]), &target).map(drop));
        if let Err(e) = copied {
            log::warn!("copying GOG Galaxy's dummy service to {}: {e}", target.display());
        }
    }
}

/// Whether the service is registered on this Windows (GOG Galaxy's, or Comet's dummy one).
pub fn windows_service_registered() -> bool {
    #[cfg(windows)]
    {
        use heronite_platform::registry::{values, Hive};
        values(Hive::LocalMachine, &format!(r"SYSTEM\CurrentControlSet\Services\{SERVICE_NAME}")).is_some()
    }
    #[cfg(not(windows))]
    true
}

/// Registers Comet's dummy service on Windows ([`REGISTER_SCRIPT`]), run as administrator (Windows
/// asks the user).
pub fn install_windows_service(paths: &DataPaths, net: &dyn Net) -> Result<(), String> {
    let dir = ensure_dummy_service(paths, net, &|| false)?;
    let script = dir.join(REGISTER_SCRIPT_NAME);
    heronite_data::temps::write_atomic(&script, REGISTER_SCRIPT.as_bytes(), None).map_err(|e| format!("{}: {e}", script.display()))?;
    match heronite_platform::shell::run_elevated(&script, &[] as &[&str], Some(&dir)) {
        Ok(_) if windows_service_registered() => Ok(()),
        Ok(code) => Err(tr!("The service was not registered (the script ended with {code})", code)),
        Err(heronite_platform::shell::ElevatedError::Declined) => Err(tr!("Windows did not get the administrator's permission").into()),
        Err(heronite_platform::shell::ElevatedError::Failed(e)) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login() -> GalaxyLogin {
        GalaxyLogin { access_token: "acc".into(), refresh_token: "ref".into(), user_id: "4242".into(), username: "player".into() }
    }

    #[test]
    fn comet_signs_in_with_the_account_and_the_log_hides_the_tokens() {
        let cmd = comet_command("/hr/tools/bin/comet", &login());
        assert_eq!(cmd.program, "/hr/tools/bin/comet");
        assert_eq!(cmd.args, ["--access-token", "acc", "--refresh-token", "ref", "--user-id", "4242", "--username", "player"]);
        let line = log_line(&cmd.program, &login());
        assert!(!line.contains("acc ") && !line.contains("ref ") && line.contains("player"), "{line}");
        let debug = format!("{:?}", login());
        assert!(!debug.contains("acc") && !debug.contains("ref"), "{debug}");
    }

    #[test]
    fn the_windows_script_quotes_its_paths() {
        assert!(REGISTER_SCRIPT.contains(r#"copy /y "%~dp0GalaxyCommunication.exe" "%target%\GalaxyCommunication.exe""#));
        assert!(
            REGISTER_SCRIPT.contains(r#"binPath= "\"%target%\GalaxyCommunication.exe\"""#),
            "sc.exe wants a space after binPath=, and the path quoted inside"
        );
        assert!(REGISTER_SCRIPT.contains(r#"obj= "NT AUTHORITY\LocalService""#), "not SYSTEM");
        assert!(REGISTER_SCRIPT.contains("/inheritance:r"), "users may not add files next to it");
        assert!(REGISTER_SCRIPT.contains("/setowner *S-1-5-32-544"), "nor own a folder they made before");
        assert!(REGISTER_SCRIPT.split_inclusive('\n').all(|l| l.ends_with("\r\n")), "a batch file with CRLF line ends");
    }
}
