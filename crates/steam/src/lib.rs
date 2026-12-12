//! Settings of Steam games. Steam keeps launching them (`steam://rungameid`)
//! with its own Proton and prefix; this crate only reads and changes what
//! Steam stores per game:
//!
//! * the launch options ([`options`] turns the line into game settings and
//!   back; [`wrap`] is the script behind the before/after scripts),
//! * the compatibility tool (Proton build) forced for the game (Linux only:
//!   on Windows Steam starts games as they are, see [`PROTON`]).
//!
//! While Steam runs, its CEF debugging interface ([`client`]) is the only
//! way: Steam keeps the settings in memory and rewrites its files. With
//! Steam closed, the files are edited in place ([`files`], [`vdf_edit`]).
//!
//! [`library`] reads the account's library from the client and joins it to
//! the Collection. [`account`] only ends a Steam sign-in an earlier version
//! saved: Heronite no longer signs in to Steam.

pub mod account;
mod check;
pub mod client;
pub mod files;
pub mod hidden;
pub mod library;
pub mod options;
pub mod vdf_edit;
pub mod wrap;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use heronite_data::steam_roots::{is_valid_install_dir, kind_of_root, SteamKind};
use heronite_i18n::tr;
use heronite_launch::probe::SystemProbe;
use heronite_launch::procs::SystemProcs;
use heronite_launch::steam::{desktop_protocol_env, find_steam_binary, SteamLocator};
use heronite_launch::steam_launcher::{client_commands_for, steam_processes};
pub use heronite_shortcuts::steam::ClientApiFlag;
use heronite_shortcuts::steam::{client_api_flag, enable_client_api_on_next_start, is_steam_running};
pub use heronite_shortcuts::steam_client::PortOwner;
use heronite_shortcuts::steam_client::{webhelper, SteamClient};

pub use check::{LibraryAccess, LibraryCheck};

/// A compatibility tool as Steam names it: `name` is what it stores
/// (`proton_9`, `GE-Proton9-20`), `display` what it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatTool {
    pub name: String,
    pub display: String,
    /// The build's folder, when it is known from disk.
    pub path: Option<PathBuf>,
}

/// The kinds of tool, as the menu groups them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToolGroup {
    /// GE-Proton, the Wine Manager's and other builds in `compatibilitytools.d`.
    Custom,
    /// Valve's Proton.
    Valve,
    /// Steam Linux Runtime and the legacy runtime (Linux games).
    Runtime,
}

impl CompatTool {
    pub fn group(&self) -> ToolGroup {
        let n = self.name.to_ascii_lowercase();
        if n.starts_with("steamlinuxruntime") || n == "legacysteamruntime" {
            ToolGroup::Runtime
        } else if n.starts_with("proton_") {
            ToolGroup::Valve
        } else {
            ToolGroup::Custom
        }
    }
}

/// The display name of the tool Steam calls `name` (its logs and mappings
/// write some with dashes: `proton-experimental`).
fn display_of(tools: &[CompatTool], name: &str) -> Option<String> {
    let norm = |s: &str| s.to_ascii_lowercase().replace('-', "_");
    tools.iter().find(|t| norm(&t.name) == norm(name)).map(|t| t.display.clone())
}

/// Custom builds (GE-Proton, the Wine Manager's...) first, by name; then
/// Valve's Proton, Experimental and Hotfix before the newest versions; the
/// runtimes last. The client lists them in no useful order.
fn order_tools(tools: &mut [CompatTool]) {
    let version = |t: &CompatTool| -> (u32, u32) {
        let v = t.display.strip_prefix("Proton ").and_then(|r| r.split(['-', ' ']).next()).unwrap_or("");
        let mut parts = v.split('.').map(|p| p.parse().unwrap_or(0));
        (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
    };
    let rank = |t: &CompatTool| match t.name.as_str() {
        "proton_experimental" => 1,
        "proton_hotfix" => 2,
        n if n.starts_with("proton_") => 3,
        n if n.starts_with("steamlinuxruntime") => 4,
        "legacysteamruntime" => 5,
        _ => 0,
    };
    tools.sort_by_cached_key(|t| (rank(t), std::cmp::Reverse(version(t)), t.display.to_lowercase()));
}

/// How the settings can be changed right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Through the running client; changes apply at once.
    Client,
    /// Steam is closed; its files are edited.
    Files,
    /// Steam runs without its debugging interface. It was turned on for the
    /// next start; until Steam restarts or closes nothing can change.
    ReadOnly,
}

/// What Steam has for one game.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub launch_options: String,
    /// `""`: Steam's default.
    pub compat_tool: String,
    /// The tools to pick from (always includes `compat_tool`).
    pub tools: Vec<CompatTool>,
    /// What "Steam's default" runs the game with (display name), when known.
    pub default_tool: Option<String>,
    /// `name` of the tool whose build last ran the game (from the prefix).
    pub last_ran: Option<String>,
    /// Tools in `compatibilitytools.d` the running Steam has not read: it
    /// lists them only after it restarts.
    pub unseen: Vec<CompatTool>,
    pub access: Access,
    /// `None` until Steam runs the game through Proton once.
    pub prefix: Option<files::Prefix>,
    /// Steam's Flatpak: programs outside its sandbox (our script, a
    /// gamescope or MangoHud of the system) are not visible to it.
    pub flatpak: bool,
}

impl Snapshot {
    /// Only the launch options: Windows, where Steam runs games as they are.
    fn line_only() -> Self {
        Self {
            launch_options: String::new(),
            compat_tool: String::new(),
            tools: Vec::new(),
            default_tool: None,
            last_ran: None,
            unseen: Vec::new(),
            access: Access::Files,
            prefix: None,
            flatpak: false,
        }
    }
}

/// Whether Steam runs games through a compatibility tool here (Proton, on
/// Linux only). Elsewhere it starts them as they are: of a game's settings
/// only the launch options are Steam's.
pub const PROTON: bool = cfg!(target_os = "linux");

/// A change to one game; `None` leaves that setting alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    pub launch_options: Option<String>,
    /// `Some("")`: back to Steam's default.
    pub compat_tool: Option<String>,
}

/// The Steam install whose settings are read and changed.
#[derive(Debug, Clone)]
pub struct Steam {
    pub locator: SteamLocator,
    pub client: SteamClient,
}

/// Shown when another program holds the port of Steam's debugging interface.
pub fn port_taken_message(owner: &PortOwner) -> String {
    match &owner.name {
        Some(name) => tr!(
            "Another program on this PC, {program}, uses port {port}, which Steam needs to let Heronite read your library. Close {program} or change its port, then restart Steam.",
            program = name,
            port = owner.port
        ),
        None => tr!(
            "Another program on this PC uses port {port}, which Steam needs to let Heronite read your library. Close the program that uses it (a torrent client or a development server, for example) or change its port, then restart Steam.",
            port = owner.port
        ),
    }
}

/// Whether [`Steam::restart`] can be offered: not in a gamescope session
/// (Steam Deck's game mode), where Steam is the session itself.
pub fn can_restart() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").as_deref() != Ok("gamescope")
}

/// Shown when Steam runs without its debugging interface.
pub fn read_only_message() -> &'static str {
    tr!("Steam is running without the access Heronite needs to change its settings. It is turned on for Steam's next start: restart Steam once, or close it, to change these settings.")
}

/// Shown when Steam runs without its debugging interface and another tool
/// holds the place of the flag file ([`ClientApiFlag::Blocked`]): a restart
/// does not open it.
pub fn blocked_message() -> &'static str {
    tr!("Another tool on this PC (Millennium, for example) keeps closed the access Heronite needs, so restarting Steam does not help. Let that tool open Steam's debugging interface or, if you no longer use it, remove .cef-enable-remote-debugging from the Steam folder; then restart Steam.")
}

/// The program that starts Steam, and its first arguments. `steam_bin` is
/// the one when it is somebody's choice (`HERONITE_STEAM_BIN`): not the
/// plain `steam`, and not `usual`, the command found on this system. Else
/// the first of `found`, the launchers of the Steam in use: `usual` can be
/// a native `steam` left beside the Flatpak or the Snap, and would start a
/// second client.
fn launcher_of(steam_bin: &str, usual: Option<&str>, found: Vec<Vec<String>>) -> (String, Vec<String>) {
    let chosen = steam_bin != "steam" && usual != Some(steam_bin);
    let mut launcher = found.into_iter().next().filter(|_| !chosen).unwrap_or_default().into_iter();
    match launcher.next() {
        Some(program) => (program, launcher.collect()),
        None => (steam_bin.to_string(), Vec::new()),
    }
}

impl Steam {
    pub fn new(locator: SteamLocator, client: SteamClient) -> Self {
        Self { locator, client }
    }

    fn root(&self) -> &Path {
        &self.locator.steam_path
    }

    /// The folder whose settings are read and changed: the chosen one when
    /// it holds Steam's files, else the first install found. The chosen one
    /// can be an empty `~/.steam/steam` beside the Flatpak's or the Snap's
    /// Steam; with no install anywhere it stands.
    fn effective_root(&self) -> PathBuf {
        let chosen = self.root();
        if is_valid_install_dir(chosen) {
            return chosen.to_path_buf();
        }
        self.locator.installs().into_iter().next().unwrap_or_else(|| chosen.to_path_buf())
    }

    /// Whether a Steam client process runs: checked through the process table
    /// (and name-checked pid files on Linux), not by `steamwebhelper`, which
    /// can outlive a crashed client.
    fn running(&self) -> bool {
        self.locator.client_running(&SystemProcs)
    }

    /// Where a `steam.pid` can sit: in a Steam folder or next to it.
    fn pid_dirs(&self) -> [PathBuf; 5] {
        let home = &self.locator.home;
        [
            self.effective_root(),
            self.root().to_path_buf(),
            home.join(".steam/steam"),
            home.join(".var/app/com.valvesoftware.Steam/.steam/steam"),
            home.join("snap/steam/common/.steam/steam"),
        ]
    }

    /// Turns the debugging interface on for the next start of every Steam
    /// install found, and of the one running: Steam reads the flag file
    /// only when it starts, so having it there before Steam opens is what
    /// spares the user a restart. Cheap (a few file checks).
    pub fn prepare_access(&self) {
        self.prepare_access_for(webhelper().and_then(|w| w.steam_root));
    }

    /// [`prepare_access`](Self::prepare_access), with `running` the folder
    /// of the Steam that runs.
    fn prepare_access_for(&self, running: Option<PathBuf>) {
        for root in self.locator.installs().into_iter().chain(running) {
            enable_client_api_on_next_start(&root);
        }
    }

    /// Whether Steam's folder has the flag that opens its debugging
    /// interface, or another tool holds its place. Cheap (a few file checks).
    pub fn access_flag(&self) -> ClientApiFlag {
        self.access_flag_for(webhelper().and_then(|w| w.steam_root))
    }

    /// [`access_flag`](Self::access_flag), with `running` the folder of the
    /// Steam that runs: checks the running install when known, else the
    /// effective install, so a stale install blocked by another tool does not
    /// mask a working Flatpak or Snap Steam.
    fn access_flag_for(&self, running: Option<PathBuf>) -> ClientApiFlag {
        let root = running.unwrap_or_else(|| self.effective_root());
        client_api_flag(&root)
    }

    fn access(&self) -> Access {
        if !self.running() {
            if heronite_platform::flatpak::active() && self.client.is_available() {
                return Access::Client;
            }
            return Access::Files;
        }
        if self.client.is_available() {
            return Access::Client;
        }
        self.prepare_access();
        Access::ReadOnly
    }

    fn user(&self) -> Result<String, String> {
        files::current_user(&self.effective_root(), &self.locator.home)
            .ok_or_else(|| tr!("Could not tell which Steam account to use.").to_string())
    }

    /// Reads the game's settings. Blocking (the client may take seconds).
    pub fn read(&self, app_id: &str) -> Result<Snapshot, String> {
        let root = self.effective_root();
        if !is_valid_install_dir(&root) {
            return Err(tr!("Steam was not found in {path}.", path = root.display()));
        }
        let mut access = self.access();
        let mut from_client = None;
        if access == Access::Client {
            match client::read(&self.client, app_id) {
                Ok(app) => from_client = Some(app),
                Err(e) => {
                    log::warn!("Reading Steam app {app_id} through the client failed: {e:#}");
                    access = Access::ReadOnly;
                }
            }
        }
        if !PROTON {
            let launch_options = match from_client {
                Some(app) => app.launch_options,
                None => files::read_launch_options(&root, &self.user()?, app_id)?,
            };
            return Ok(Snapshot { launch_options, access, ..Snapshot::line_only() });
        }
        let on_disk = files::compat_tools(&self.locator);
        let (launch_options, compat_tool, automatic, mut tools) = match from_client {
            Some(app) => (app.launch_options, app.compat_tool, app.automatic, app.tools.unwrap_or_else(|| on_disk.clone())),
            None => {
                (files::read_launch_options(&root, &self.user()?, app_id)?, files::read_compat_tool(&root, app_id), None, on_disk.clone())
            }
        };
        for t in tools.iter_mut().filter(|t| t.path.is_none()) {
            t.path = on_disk.iter().find(|d| d.name == t.name).and_then(|d| d.path.clone());
        }
        if !compat_tool.is_empty() && !tools.iter().any(|t| t.name == compat_tool) {
            tools.push(CompatTool { name: compat_tool.clone(), display: compat_tool.clone(), path: None });
        }
        order_tools(&mut tools);
        let default_tool = automatic.or_else(|| {
            let name = files::automatic_tool(&root, app_id)?;
            Some(display_of(&tools, &name).unwrap_or(name))
        });
        let prefix = files::prefix(&self.locator, app_id);
        let last_ran = prefix.as_ref().and_then(|p| p.proton.as_deref()).and_then(|dir| {
            let dir = std::fs::canonicalize(dir).ok()?;
            let same = |p: &Path| std::fs::canonicalize(p).is_ok_and(|p| p == dir);
            tools.iter().find(|t| t.path.as_deref().is_some_and(same)).map(|t| t.name.clone())
        });
        let unseen = match access {
            Access::Files => Vec::new(),
            _ => files::unseen_tools(&self.locator, self.started_at()),
        };
        Ok(Snapshot { launch_options, compat_tool, tools, default_tool, last_ran, unseen, access, prefix, flatpak: self.flatpak() })
    }

    /// Through links, and in either folder the Flatpak keeps Steam in.
    fn flatpak(&self) -> bool {
        kind_of_root(&self.effective_root()) == SteamKind::Flatpak
    }

    /// When the running Steam started: the time of its pid file.
    fn started_at(&self) -> Option<SystemTime> {
        self.pid_dirs().iter().filter(|dir| is_steam_running(dir)).find_map(|dir| {
            let files = [dir.parent().map(|p| p.join("steam.pid")), Some(dir.join("steam.pid"))];
            files.into_iter().flatten().filter_map(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok()).max()
        })
    }

    /// Whether Steam runs, and whether its client answers (Heronite can
    /// read and change settings through it). Blocking, a few milliseconds.
    pub fn status(&self) -> (bool, bool) {
        let running = self.running();
        let available = (running || heronite_platform::flatpak::active()) && self.client.is_available();
        (running || available, available)
    }

    /// The `steam` command with `args`, for the client that runs, else for
    /// this install: its own launcher, whether it is native, the Flatpak or
    /// the Snap ([`launcher_of`]).
    fn command(&self, steam_bin: &str, args: &[&str]) -> std::process::Command {
        use std::process::{Command, Stdio};
        let found = client_commands_for(&SystemProbe, &steam_processes(), Some(&self.effective_root()));
        let (program, first_args) = launcher_of(steam_bin, find_steam_binary(&SystemProbe).as_deref(), found);
        let mut c = Command::new(program);
        c.args(first_args).args(args);
        if heronite_platform::flatpak::active() {
            // Steam is the host's when Heronite runs as a Flatpak: the host
            // starts it with the session's own environment. Detached, so
            // closing Heronite does not take Steam and its games with it.
            c = heronite_platform::flatpak::host_detached(c);
        } else {
            // Not this app's environment: when Steam started Heronite it holds
            // Steam's overlay preload, its runtime and the AppImage's paths.
            c.env_clear().envs(desktop_protocol_env(std::env::vars()));
        }
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    /// Starts Steam with the access Heronite needs already turned on.
    /// `steam_bin` is the `steam` command. Returns at once.
    pub fn open(&self, steam_bin: &str) -> Result<(), String> {
        self.prepare_access();
        let mut start = self.command(steam_bin, &[]);
        heronite_platform::process::new_group(&mut start);
        let mut child = start.spawn().map_err(|e| tr!("Could not run Steam: {error}", error = e.to_string()))?;
        // Reaped when it exits; Steam keeps running after Heronite closes.
        std::thread::spawn(move || child.wait());
        Ok(())
    }

    /// Closes Steam and starts it again (so it lists new tools and opens
    /// the access Heronite needs). `steam_bin` is the `steam` command.
    /// Blocking: waits up to a minute for Steam to close.
    pub fn restart(&self, steam_bin: &str) -> Result<(), String> {
        if !can_restart() {
            return Err(tr!("Steam cannot be restarted from here in game mode.").to_string());
        }
        let active = || self.running() || (heronite_platform::flatpak::active() && self.client.is_available());
        if active() {
            let fail = |e: std::io::Error| tr!("Could not run Steam: {error}", error = e.to_string());
            self.command(steam_bin, &["-shutdown"]).status().map_err(fail)?;
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            while active() {
                if std::time::Instant::now() > deadline {
                    return Err(tr!("Steam did not close within a minute.").to_string());
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        self.open(steam_bin)
    }

    /// Applies `change`; the access used. Blocking.
    pub fn apply(&self, app_id: &str, change: &Change) -> Result<Access, String> {
        let access = self.access();
        match access {
            Access::Client => {
                let fail = |e: anyhow::Error| tr!("Steam did not take the change: {error}", error = format!("{e:#}"));
                if let Some(line) = &change.launch_options {
                    client::set_launch_options(&self.client, app_id, line).map_err(fail)?;
                }
                if let Some(tool) = change.compat_tool.as_ref().filter(|_| PROTON) {
                    client::set_compat_tool(&self.client, app_id, tool).map_err(fail)?;
                }
            }
            Access::Files => {
                let root = self.effective_root();
                if let Some(line) = &change.launch_options {
                    files::write_launch_options(&root, &self.user()?, app_id, line)?;
                }
                if let Some(tool) = change.compat_tool.as_ref().filter(|_| PROTON) {
                    files::write_compat_tool(&root, app_id, tool)?;
                }
            }
            Access::ReadOnly => return Err(read_only_message().to_string()),
        }
        Ok(access)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::steam_roots::{flatpak_steam_root, linux_candidates, snap_steam_root};
    use heronite_shortcuts::steam_client::FLAG_FILE;
    use std::fs;

    /// A Steam install at `root`.
    pub(crate) fn install(root: &Path) {
        fs::create_dir_all(root.join("config")).unwrap();
    }

    /// The Steam of a home of the test's own, with `chosen` the folder in
    /// use and its client at `addr`.
    pub(crate) fn steam_in(home: &Path, chosen: PathBuf, addr: &str) -> Steam {
        let locator = SteamLocator {
            home: home.to_path_buf(),
            steam_path: chosen,
            system_roots: Vec::new(),
            platform_roots: linux_candidates(home, None),
        };
        Steam::new(locator, SteamClient::new(addr))
    }

    /// No client is asked in these tests.
    const NO_CLIENT: &str = "127.0.0.1:1";

    #[test]
    fn an_empty_chosen_folder_gives_way_to_the_install_found() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let decoy = home.join(".steam/steam");
        let steam = steam_in(home, decoy.clone(), NO_CLIENT);
        // No Steam anywhere: the chosen folder stands, there or not.
        assert_eq!(steam.effective_root(), decoy);
        fs::create_dir_all(&decoy).unwrap();
        assert_eq!(steam.effective_root(), decoy);
        assert!(steam.read("620").is_err());

        install(&snap_steam_root(home));
        assert_eq!(steam.effective_root(), snap_steam_root(home));
        // The first install, in the order of the candidates.
        install(&flatpak_steam_root(home));
        assert_eq!(steam.effective_root(), flatpak_steam_root(home));
        assert_eq!(steam.pid_dirs()[..2], [flatpak_steam_root(home), decoy.clone()]);
        // A chosen folder with Steam's files is the one, whatever else is there.
        fs::write(decoy.join(if cfg!(windows) { "steam.exe" } else { "steam.sh" }), "").unwrap();
        assert_eq!(steam.effective_root(), decoy);
        let chosen = steam_in(home, snap_steam_root(home), NO_CLIENT);
        assert_eq!(chosen.effective_root(), snap_steam_root(home));
    }

    #[test]
    fn the_account_is_the_one_of_the_install_found() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        fs::create_dir_all(home.join(".steam/steam")).unwrap();
        let flatpak = flatpak_steam_root(home);
        install(&flatpak);
        fs::create_dir_all(flatpak.join("userdata/314512607/config")).unwrap();
        assert_eq!(steam_in(home, home.join(".steam/steam"), NO_CLIENT).user().as_deref(), Ok("314512607"));
    }

    // Windows has one kind of Steam.
    #[cfg(not(windows))]
    #[test]
    fn the_flatpak_is_told_in_either_of_its_folders_and_through_links() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let flatpak_home = home.join(".var/app/com.valvesoftware.Steam");
        let is_flatpak = |chosen: PathBuf| steam_in(home, chosen, NO_CLIENT).flatpak();

        install(&home.join(".local/share/Steam"));
        assert!(!is_flatpak(home.join(".local/share/Steam")));
        install(&snap_steam_root(home));
        assert!(!is_flatpak(snap_steam_root(home)));

        install(&flatpak_home.join("data/Steam"));
        assert!(is_flatpak(flatpak_home.join("data/Steam")));
        install(&flatpak_steam_root(home));
        assert!(is_flatpak(flatpak_steam_root(home)));

        // `~/.steam/steam` linked into the Flatpak's data is the Flatpak's.
        let other = tempfile::tempdir().unwrap();
        let home = other.path();
        install(&flatpak_steam_root(home));
        fs::create_dir_all(home.join(".steam")).unwrap();
        std::os::unix::fs::symlink(flatpak_steam_root(home), home.join(".steam/steam")).unwrap();
        assert!(steam_in(home, home.join(".steam/steam"), NO_CLIENT).flatpak());
        // An empty chosen folder beside it: the install found tells.
        let third = tempfile::tempdir().unwrap();
        let home = third.path();
        fs::create_dir_all(home.join(".steam/steam")).unwrap();
        install(&flatpak_steam_root(home));
        assert!(steam_in(home, home.join(".steam/steam"), NO_CLIENT).flatpak());
    }

    #[test]
    fn the_launcher_is_the_one_of_the_steam_in_use_unless_one_was_chosen() {
        let cmd = |parts: &[&str]| parts.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        let flatpak = || vec![cmd(&["flatpak", "run", "com.valvesoftware.Steam"]), cmd(&["/usr/bin/steam"])];
        let run = |program: &str, args: &[&str]| (program.to_string(), cmd(args));
        // The plain command, or the one found here: this Steam's own launcher.
        assert_eq!(launcher_of("steam", None, flatpak()), run("flatpak", &["run", "com.valvesoftware.Steam"]));
        assert_eq!(launcher_of("/usr/bin/steam", Some("/usr/bin/steam"), flatpak()), run("flatpak", &["run", "com.valvesoftware.Steam"]));
        assert_eq!(launcher_of("steam", Some("/usr/bin/steam"), vec![cmd(&["/snap/bin/steam"])]), run("/snap/bin/steam", &[]));
        // A command somebody chose stays.
        assert_eq!(launcher_of("/tmp/fake-steam", Some("/usr/bin/steam"), flatpak()), run("/tmp/fake-steam", &[]));
        assert_eq!(launcher_of("/tmp/fake-steam", None, flatpak()), run("/tmp/fake-steam", &[]));
        // No launcher found: the command as given.
        assert_eq!(launcher_of("steam", None, Vec::new()), run("steam", &[]));
        assert_eq!(launcher_of("/usr/bin/steam", Some("/usr/bin/steam"), vec![Vec::new()]), run("/usr/bin/steam", &[]));
    }

    #[test]
    fn the_flag_is_read_where_steam_is() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let (decoy, flatpak) = (home.join(".steam/steam"), flatpak_steam_root(home));
        fs::create_dir_all(&decoy).unwrap();
        install(&flatpak);
        let steam = steam_in(home, decoy.clone(), NO_CLIENT);
        assert_eq!(steam.access_flag_for(None), ClientApiFlag::Missing);
        // A flag in the empty folder opens nothing.
        fs::write(decoy.join(FLAG_FILE), "").unwrap();
        assert_eq!(steam.access_flag_for(None), ClientApiFlag::Missing);
        steam.prepare_access_for(None);
        assert_eq!(steam.access_flag_for(None), ClientApiFlag::On);

        // A stale install blocked by another tool does not mask the active
        // Flatpak install when Flatpak is the one running (or chosen).
        let native = home.join(".local/share/Steam");
        install(&native);
        fs::create_dir(native.join(FLAG_FILE)).unwrap();
        assert_eq!(steam.access_flag_for(Some(flatpak.clone())), ClientApiFlag::On);
        assert_eq!(steam.access_flag_for(None), ClientApiFlag::Blocked, "without a running client, the first install is checked");
        fs::remove_dir(native.join(FLAG_FILE)).unwrap();
        assert_eq!(steam.access_flag_for(None), ClientApiFlag::Missing, "the native install is the first one now");
        let elsewhere = dir.path().join("mnt/Steam");
        fs::create_dir_all(elsewhere.join(FLAG_FILE)).unwrap();
        assert_eq!(steam.access_flag_for(Some(elsewhere)), ClientApiFlag::Blocked);
    }

    #[test]
    fn custom_builds_first_then_valve_newest_first() {
        let t = |name: &str, display: &str| CompatTool { name: name.into(), display: display.into(), path: None };
        let mut tools = vec![
            t("steamlinuxruntime", "Steam Linux Runtime 1.0"),
            t("proton_63", "Proton 6.3-8"),
            t("proton_experimental", "Proton Experimental"),
            t("proton_9", "Proton 9.0-4"),
            t("legacysteamruntime", "Legacy Steam Runtime"),
            t("proton_11", "Proton 11.0-2"),
            t("proton_hotfix", "Proton Hotfix"),
            t("proton_7", "Proton 7.0-6"),
            t("dwproton", "dwproton-11.0-14"),
            t("GE-Proton11-6", "GE-Proton11-6"),
        ];
        order_tools(&mut tools);
        let names: Vec<_> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "dwproton",
                "GE-Proton11-6",
                "proton_experimental",
                "proton_hotfix",
                "proton_11",
                "proton_9",
                "proton_7",
                "proton_63",
                "steamlinuxruntime",
                "legacysteamruntime"
            ]
        );
    }
}
