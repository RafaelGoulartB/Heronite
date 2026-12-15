//! Whether the account's library can be read from the Steam client now ([`Steam::library_check`]), and the read itself.

use heronite_i18n::tr;
use heronite_launch::probe::SystemProbe;
use heronite_launch::procs::SystemProcs;
use heronite_launch::steam::{find_steam_binary, installed_app_ids};
use heronite_shortcuts::steam::ClientApiFlag;
use heronite_shortcuts::steam_client::{is_not_steam, port_taken, webhelper, PortOwner, Webhelper};

use crate::{blocked_message, library, port_taken_message, Steam};

/// The end of [`Steam::library_check`]'s why when the client answers but has not loaded the library yet.
const STILL_LOADING: &str = "it answers but is still loading the library";

/// Whether the library can be read from the client now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryAccess {
    Ready,
    /// Steam is not running.
    Closed,
    /// Steam runs and its client will answer: it is still starting, updating, waiting for the user to sign in, or loading the library.
    Starting,
    /// Steam runs without its debugging interface: it started before the flag file was there (it is now, for its next start).
    NeedsRestart,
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
    /// Not seen running from inside Heronite's own Flatpak, whose sandbox hides the host's processes: only the client's answer tells.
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

    /// Whether [`read_library`](Self::read_library) can work now.
    pub fn library_access(&self) -> LibraryAccess {
        self.library_check().access
    }

    pub fn library_check(&self) -> LibraryCheck {
        let helper = webhelper();
        let running = self.running_state(helper.as_ref());
        self.library_check_with(running, helper, || find_steam_binary(&SystemProbe).is_some())
    }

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

    /// What the client says when Steam's processes cannot be seen.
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

    /// The account's games and the ones its Steam Family shares, from the running client.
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

    use heronite_data::steam_roots::flatpak_steam_root;
    use heronite_shortcuts::steam_client::testing::{start, FakeSteam};
    use heronite_shortcuts::steam_client::FLAG_FILE;
    use serde_json::json;

    use super::*;
    use crate::tests::{install, steam_in};

    fn nobody() -> String {
        "127.0.0.1:1".to_string()
    }

    fn answering(loaded: bool) -> FakeSteam {
        start(Box::new(move |_: &str| json!(loaded)))
    }

    fn other_program() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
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

    fn flag(root: &Path) -> PathBuf {
        root.join(FLAG_FILE)
    }

    fn decoy_beside_the_flatpak(home: &Path) -> (PathBuf, PathBuf) {
        let (decoy, flatpak) = (home.join(".steam/steam"), flatpak_steam_root(home));
        fs::create_dir_all(&decoy).unwrap();
        install(&flatpak);
        (decoy, flatpak)
    }

    const NO_COMMAND: fn() -> bool = || false;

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

        let closed = unseen(&nobody());
        assert_eq!((closed.access, closed.taken.clone()), (LibraryAccess::Closed, None));
        assert!(closed.why.as_deref().is_some_and(|w| w.starts_with("sandboxed; client: ")), "{closed:?}");

        let other = other_program();
        let closed_other = unseen(&other);
        assert_eq!((closed_other.access, closed_other.taken.clone()), (LibraryAccess::Closed, None));
        assert!(
            closed_other.why.as_deref().is_some_and(|w| w.starts_with("sandboxed; client: ") && w.contains("404 Not Found")),
            "{closed_other:?}"
        );
    }
}
