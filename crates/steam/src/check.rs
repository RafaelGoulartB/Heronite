//! Whether the account's library can be read from the Steam client now
//! ([`Steam::library_check`]), and the read itself.

use heronite_i18n::tr;
use heronite_launch::probe::SystemProbe;
use heronite_launch::procs::SystemProcs;
use heronite_launch::steam::{find_steam_binary, installed_app_ids};
use heronite_shortcuts::steam::ClientApiFlag;
use heronite_shortcuts::steam_client::{is_not_steam, port_taken, webhelper, PortOwner, Webhelper};

use crate::{blocked_message, library, port_taken_message, Steam};

/// The end of [`Steam::library_check`]'s why when the client answers but
/// has not loaded the library yet.
const STILL_LOADING: &str = "it answers but is still loading the library";

/// Whether the library can be read from the client now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryAccess {
    Ready,
    /// Steam is not running.
    Closed,
    /// Steam runs and its client will answer: it is still starting,
    /// updating, waiting for the user to sign in, or loading the library.
    Starting,
    /// Steam runs without its debugging interface: it started before the
    /// flag file was there (it is now, for its next start).
    NeedsRestart,
    /// Another program holds the port Steam's debugging interface needs
    /// ([`LibraryCheck::taken`]): Steam cannot open it, and that program
    /// answers instead. Restarting Steam alone does not help.
    PortTaken,
    /// No Steam install was found.
    NotInstalled,
}

/// What [`Steam::library_check`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryCheck {
    pub access: LibraryAccess,
    /// Why the client does not answer, for the log (technical).
    pub why: Option<String>,
    /// The program holding the debugger's port ([`LibraryAccess::PortTaken`]).
    pub taken: Option<PortOwner>,
}

impl LibraryCheck {
    fn new(access: LibraryAccess) -> Self {
        Self { access, why: None, taken: None }
    }
}

/// Whether the Steam client runs, as far as this process can see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunningState {
    Running,
    Closed,
    /// Not seen running from inside Heronite's own Flatpak, whose sandbox
    /// hides the host's processes: only the client's answer tells.
    Unknown,
}

impl Steam {
    fn running_state(&self, helper: Option<&Webhelper>) -> RunningState {
        if helper.is_some() || self.locator.client_running(&SystemProcs) {
            RunningState::Running
        } else if heronite_platform::flatpak::active() {
            RunningState::Unknown
        } else {
            RunningState::Closed
        }
    }

    /// Whether [`read_library`](Self::read_library) can work now. Blocking
    /// (asks the client, a few milliseconds).
    pub fn library_access(&self) -> LibraryAccess {
        self.library_check().access
    }

    /// [`library_access`](Self::library_access), with why the client does
    /// not answer when Steam runs (for the log): whether its interface
    /// process runs with debugging, and what the client's addresses said.
    pub fn library_check(&self) -> LibraryCheck {
        let helper = webhelper();
        let running = self.running_state(helper.as_ref());
        self.library_check_with(running, helper, || find_steam_binary(&SystemProbe).is_some())
    }

    /// [`library_check`](Self::library_check) with what the system says
    /// given: whether Steam runs, its interface process (`helper`), and
    /// whether the `steam` command is there (`has_binary`, asked only when
    /// nothing else shows a Steam).
    ///
    /// Steam is missing only when nothing shows it: no folder with its
    /// files, no installed game, no command and no client. An empty
    /// `~/.steam/steam` beside the Flatpak's Steam is not a missing Steam.
    pub(crate) fn library_check_with(
        &self,
        running: RunningState,
        helper: Option<Webhelper>,
        has_binary: impl Fn() -> bool,
    ) -> LibraryCheck {
        // Before every answer but "not installed" (where it finds no folder
        // to write to): the flag has to be there when Steam next starts.
        self.prepare_access_for(helper.as_ref().and_then(|w| w.steam_root.clone()));
        let found = || !self.locator.installs().is_empty() || !installed_app_ids(&self.locator).is_empty() || has_binary();
        match running {
            RunningState::Running => self.running_check(helper),
            RunningState::Closed if found() => LibraryCheck::new(LibraryAccess::Closed),
            RunningState::Closed => LibraryCheck::new(LibraryAccess::NotInstalled),
            RunningState::Unknown => {
                let check = self.sandboxed_check();
                let answers = matches!(check.access, LibraryAccess::Ready | LibraryAccess::Starting);
                if answers || found() {
                    check
                } else {
                    LibraryCheck::new(LibraryAccess::NotInstalled)
                }
            }
        }
    }

    /// What the client says when Steam's processes cannot be seen. Any error
    /// counts as closed: inside a sandbox we cannot tell a Steam that is
    /// closed from another program answering on the fallback port 8080 (modern
    /// Linux Steam picks an ephemeral port).
    fn sandboxed_check(&self) -> LibraryCheck {
        let err = match self.client.probe().and_then(|()| library::library_loaded(&self.client)) {
            Ok(true) => return LibraryCheck::new(LibraryAccess::Ready),
            Ok(false) => {
                let why = Some(format!("sandboxed; client: {STILL_LOADING}"));
                return LibraryCheck { access: LibraryAccess::Starting, why, taken: None };
            }
            Err(e) => e,
        };
        LibraryCheck { access: LibraryAccess::Closed, why: Some(format!("sandboxed; client: {err:#}")), taken: None }
    }

    /// What the client and its interface process (`helper`) say while Steam runs.
    fn running_check(&self, helper: Option<Webhelper>) -> LibraryCheck {
        // An answer is not enough: until the client has the library loaded,
        // a read finds it empty. Still starting, so the checks follow closely.
        // `failed`: the client did not answer (not: answered, still loading).
        let (probe, failed, not_steam) = match self.client.probe().and_then(|()| library::library_loaded(&self.client)) {
            Ok(true) => return LibraryCheck::new(LibraryAccess::Ready),
            Ok(false) => (STILL_LOADING.to_string(), false, false),
            Err(e) => (format!("{e:#}"), true, is_not_steam(&e)),
        };
        // Until its interface process starts, Steam is updating or starting;
        // once it has, its command line says whether the client will answer.
        let taken = helper.as_ref().filter(|w| failed && w.debugging).and_then(|w| port_taken(self.client.addr(), w, not_steam));
        let access = match &helper {
            _ if taken.is_some() => LibraryAccess::PortTaken,
            Some(w) if !w.debugging => LibraryAccess::NeedsRestart,
            _ => LibraryAccess::Starting,
        };
        let helper = match helper {
            None => "not running".to_string(),
            Some(w) if !w.debugging => "running, debugging off".to_string(),
            Some(w) => format!("running, debugging on (port {} asked)", w.asked_port.map_or("none".into(), |p| p.to_string())),
        };
        let owner = match &taken {
            Some(PortOwner { name: Some(name), pid: Some(pid), .. }) => format!("; port held by {name} (pid {pid})"),
            Some(PortOwner { pid: Some(pid), .. }) => format!("; port held by pid {pid}"),
            Some(_) => "; port held by another program".to_string(),
            None => String::new(),
        };
        LibraryCheck { access, why: Some(format!("steamwebhelper {helper}; client: {probe}{owner}")), taken }
    }

    /// The account's games and the ones its Steam Family shares, from the
    /// running client.
    pub fn read_library(&self) -> Result<library::LibraryRead, String> {
        let LibraryCheck { access, why, taken } = self.library_check();
        match access {
            LibraryAccess::Ready => library::read_library(&self.client).map_err(|e| format!("{e:#}")),
            LibraryAccess::Closed => Err(tr!("Steam is not running. Open Steam to read your library.").to_string()),
            LibraryAccess::Starting if why.as_deref().is_some_and(|w| w.ends_with(STILL_LOADING)) => {
                Err(tr!("Steam is still loading your library. It is read by itself as soon as Steam has it.").to_string())
            }
            // The why is technical, but it is what tells a stuck client apart.
            LibraryAccess::Starting => Err(tr!(
                "Steam is running but does not answer Heronite yet ({why}). If it is updating or asking you to sign in, finish that; otherwise restart Steam once.",
                why = why.unwrap_or_default()
            )),
            LibraryAccess::PortTaken => Err(taken.as_ref().map(port_taken_message).unwrap_or_default()),
            LibraryAccess::NeedsRestart if self.access_flag() == ClientApiFlag::Blocked => Err(blocked_message().to_string()),
            LibraryAccess::NeedsRestart => Err(tr!("Steam is running without the access Heronite needs to read your library. It is turned on for Steam's next start: restart Steam once.").to_string()),
            LibraryAccess::NotInstalled => Err(tr!("Steam was not found on this PC. Install Steam and sign in, then open it to read your library.").to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::path::{Path, PathBuf};

    use heronite_data::steam_roots::{flatpak_steam_root, snap_steam_root};
    use heronite_shortcuts::steam_client::testing::{start, FakeSteam};
    use heronite_shortcuts::steam_client::FLAG_FILE;
    use serde_json::json;

    use super::*;
    use crate::tests::{install, steam_in};

    /// Nothing listens on port 1: avoids binding/dropping an ephemeral port
    /// that a parallel test's fake server could reuse.
    fn nobody() -> String {
        "127.0.0.1:1".to_string()
    }

    /// A client that answers, with its library loaded or not.
    fn answering(loaded: bool) -> FakeSteam {
        start(Box::new(move |_: &str| json!(loaded)))
    }

    /// A web server that is not Steam: 404 for everything.
    fn other_program() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                // The whole request, so closing does not reset the connection.
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 0) && !line.trim().is_empty() {
                    line.clear();
                }
                let mut writer = stream;
                let _ = write!(writer, "HTTP/1.1 404 Not Found\r\nServer: qBittorrent\r\nContent-Length: 9\r\n\r\nNot Found");
            }
        });
        addr
    }

    /// The interface process of the Steam in `root`.
    fn helper_of(root: &Path, debugging: bool) -> Webhelper {
        Webhelper { debugging, steam_root: Some(root.to_path_buf()), asked_port: None, pids: vec![4242] }
    }

    fn flag(root: &Path) -> PathBuf {
        root.join(FLAG_FILE)
    }

    /// `~/.steam/steam` left empty (no `config`) beside the Flatpak's Steam.
    fn decoy_beside_the_flatpak(home: &Path) -> (PathBuf, PathBuf) {
        let (decoy, flatpak) = (home.join(".steam/steam"), flatpak_steam_root(home));
        fs::create_dir_all(&decoy).unwrap();
        install(&flatpak);
        (decoy, flatpak)
    }

    const NO_COMMAND: fn() -> bool = || false;

    #[test]
    fn an_empty_steam_folder_beside_the_flatpak_is_a_closed_steam_not_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let (decoy, flatpak) = decoy_beside_the_flatpak(home);
        // Whichever folder was chosen, the empty one too.
        for chosen in [&decoy, &flatpak] {
            let steam = steam_in(home, chosen.clone(), &nobody());
            let check = steam.library_check_with(RunningState::Closed, None, NO_COMMAND);
            assert_eq!(check, LibraryCheck::new(LibraryAccess::Closed), "{}", chosen.display());
            assert!(flag(&flatpak).is_file(), "the access is on for the next start of the Flatpak's Steam");
            assert!(!flag(&decoy).exists(), "nothing is written into a folder that is not Steam's");
            fs::remove_file(flag(&flatpak)).unwrap();
        }
    }

    #[test]
    fn an_empty_steam_folder_beside_a_running_flatpak_steam_does_not_hide_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let (decoy, flatpak) = decoy_beside_the_flatpak(home);

        // Started before the flag was there: a restart away, and the flag is written.
        let steam = steam_in(home, decoy.clone(), &nobody());
        let check = steam.library_check_with(RunningState::Running, Some(helper_of(&flatpak, false)), NO_COMMAND);
        assert_eq!(check.access, LibraryAccess::NeedsRestart);
        assert_eq!(check.why.as_deref().map(|w| w.starts_with("steamwebhelper running, debugging off; client: ")), Some(true));
        assert!(flag(&flatpak).is_file());
        assert!(!flag(&decoy).exists());

        // Its interface process is not up yet: starting.
        let check = steam.library_check_with(RunningState::Running, None, NO_COMMAND);
        assert_eq!(check.access, LibraryAccess::Starting);

        // The client answers: still loading, then ready.
        let loading = answering(false);
        let check = steam_in(home, decoy.clone(), &loading.addr).library_check_with(RunningState::Running, None, NO_COMMAND);
        assert_eq!((check.access, check.why.as_deref().is_some_and(|w| w.ends_with(STILL_LOADING))), (LibraryAccess::Starting, true));
        let ready = answering(true);
        let check =
            steam_in(home, decoy, &ready.addr).library_check_with(RunningState::Running, Some(helper_of(&flatpak, true)), NO_COMMAND);
        assert_eq!(check, LibraryCheck::new(LibraryAccess::Ready));
    }

    #[test]
    fn steam_is_missing_only_when_nothing_shows_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let chosen = home.join(".steam/steam");
        let steam = steam_in(home, chosen.clone(), &nobody());
        let closed = |steam: &Steam, has_command: bool| steam.library_check_with(RunningState::Closed, None, move || has_command).access;
        assert_eq!(closed(&steam, false), LibraryAccess::NotInstalled);
        // An empty folder is no Steam either.
        fs::create_dir_all(&chosen).unwrap();
        assert_eq!(closed(&steam, false), LibraryAccess::NotInstalled);
        assert!(!flag(&chosen).exists());

        // The command alone (installed, never opened); a client that runs.
        assert_eq!(closed(&steam, true), LibraryAccess::Closed);
        assert_eq!(steam.library_check_with(RunningState::Running, None, NO_COMMAND).access, LibraryAccess::Starting);

        // A folder with Steam's files, the Snap's here.
        install(&snap_steam_root(home));
        assert_eq!(closed(&steam, false), LibraryAccess::Closed);
        assert!(flag(&snap_steam_root(home)).is_file());
    }

    #[test]
    fn an_installed_game_shows_a_steam_whose_folder_has_no_config() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let chosen = home.join(".steam/steam");
        let steamapps = chosen.join("steamapps");
        fs::create_dir_all(steamapps.join("common/Portal 2")).unwrap();
        let steam = steam_in(home, chosen, &nobody());
        assert_eq!(steam.library_check_with(RunningState::Closed, None, NO_COMMAND).access, LibraryAccess::NotInstalled);
        let manifest = "\"AppState\" { \"appid\" \"620\" \"name\" \"Portal 2\" \"StateFlags\" \"4\" \"installdir\" \"Portal 2\" }";
        fs::write(steamapps.join("appmanifest_620.acf"), manifest).unwrap();
        assert!(steam.locator.installs().is_empty());
        assert_eq!(steam.library_check_with(RunningState::Closed, None, NO_COMMAND), LibraryCheck::new(LibraryAccess::Closed));
    }

    #[test]
    fn unseen_from_a_sandbox_the_client_s_answer_tells_whether_steam_runs() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let (decoy, flatpak) = decoy_beside_the_flatpak(home);
        let unseen = |addr: &str| steam_in(home, decoy.clone(), addr).library_check_with(RunningState::Unknown, None, NO_COMMAND);

        assert_eq!(unseen(&answering(true).addr), LibraryCheck::new(LibraryAccess::Ready));
        assert!(flag(&flatpak).is_file());
        let loading = unseen(&answering(false).addr);
        assert_eq!(loading.access, LibraryAccess::Starting);
        assert_eq!(loading.why.as_deref(), Some("sandboxed; client: it answers but is still loading the library"));

        // Nothing answers: closed (not "starting" for ever), and never missing.
        let closed = unseen(&nobody());
        assert_eq!((closed.access, closed.taken.clone()), (LibraryAccess::Closed, None));
        assert!(closed.why.as_deref().is_some_and(|w| w.starts_with("sandboxed; client: ")), "{closed:?}");

        // Another program on the fallback port: stays closed (not a false PortTaken
        // alarm while Steam is closed).
        let other = other_program();
        let closed_other = unseen(&other);
        assert_eq!((closed_other.access, closed_other.taken.clone()), (LibraryAccess::Closed, None));
        assert!(
            closed_other.why.as_deref().is_some_and(|w| w.starts_with("sandboxed; client: ") && w.contains("404 Not Found")),
            "{closed_other:?}"
        );
    }

    #[test]
    fn unseen_from_a_sandbox_without_any_folder_only_an_answering_client_is_a_steam() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let unseen = |addr: &str, has_command: bool| {
            steam_in(home, home.join(".steam/steam"), addr).library_check_with(RunningState::Unknown, None, move || has_command).access
        };
        assert_eq!(unseen(&nobody(), false), LibraryAccess::NotInstalled);
        assert_eq!(unseen(&other_program(), false), LibraryAccess::NotInstalled);
        assert_eq!(unseen(&nobody(), true), LibraryAccess::Closed);
        assert_eq!(unseen(&answering(true).addr, false), LibraryAccess::Ready);
        assert_eq!(unseen(&answering(false).addr, false), LibraryAccess::Starting);
    }

    #[test]
    fn the_access_is_turned_on_in_every_install_and_in_the_running_one() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let (native, flatpak, elsewhere) = (home.join(".local/share/Steam"), flatpak_steam_root(home), dir.path().join("mnt/Steam"));
        install(&native);
        install(&flatpak);
        fs::create_dir_all(&elsewhere).unwrap();
        let steam = steam_in(home, native.clone(), &nobody());
        steam.library_check_with(RunningState::Running, Some(helper_of(&elsewhere, false)), NO_COMMAND);
        for root in [&native, &flatpak, &elsewhere] {
            assert!(flag(root).is_file(), "{}", root.display());
        }
    }
}
