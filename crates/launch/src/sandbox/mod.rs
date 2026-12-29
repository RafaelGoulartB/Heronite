//! Bubblewrap (`bwrap`) sandboxing for games and Wine prefixes (`heroniteSandbox`).

pub mod filesystem;
mod host;
mod mounts;
mod script;

use serde_json::{json, Map, Value};

use heronite_data::DataPaths;
use heronite_i18n::tr;

use crate::env::Env;
use crate::plan::{Command, PlanContext, StopSpec};
use crate::probe::Probe;
use crate::settings::GameSettings;

pub use host::{detect, find_sandbox, join, Bwrap, OVERLAY_VERSION};
pub use mounts::Mounts;
pub(crate) use mounts::{clean, inside};

pub const KEY: &str = "heroniteSandbox";
pub const ENV_INSIDE: &str = "HERONITE_SANDBOX";
pub const FOUND_WITHIN: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Exception {
    Network,
    /// Read/write access to the game folder (read-only by default).
    GameFolder,
    SharedFolders,
    /// Full `/dev` access beyond GPU and controllers.
    Devices,
}

impl Exception {
    pub const ALL: [Exception; 4] = [Exception::Network, Exception::GameFolder, Exception::SharedFolders, Exception::Devices];

    pub fn key(self) -> &'static str {
        match self {
            Exception::Network => "network",
            Exception::GameFolder => "gameFolder",
            Exception::SharedFolders => "sharedFolders",
            Exception::Devices => "devices",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sandbox {
    pub enabled: bool,
    pub network: bool,
    pub game_folder: bool,
    pub shared_folders: bool,
    pub devices: bool,
    /// Bind host `$HOME` read/write instead of the private game home.
    pub system_home: bool,
}

/// Whether this build can offer game isolation. Missing bubblewrap on a
/// supported host is a launch error, never a reason to run outside the sandbox.
pub fn supported() -> bool {
    cfg!(target_os = "linux") && !heronite_platform::flatpak::active() && heronite_platform::supported(heronite_platform::Feature::Sandbox)
}

impl Sandbox {
    pub fn from_map(m: &Map<String, Value>) -> Self {
        Self::from_value(m.get(KEY))
    }

    pub fn from_value(v: Option<&Value>) -> Self {
        let Some(Value::Object(o)) = v else { return Self::default() };
        let b = |k: &str| o.get(k).and_then(Value::as_bool).unwrap_or(false);
        Self {
            enabled: b("enabled"),
            network: b(Exception::Network.key()),
            game_folder: b(Exception::GameFolder.key()),
            shared_folders: b(Exception::SharedFolders.key()),
            devices: b(Exception::Devices.key()),
            system_home: b("systemHome"),
        }
    }

    pub fn to_value(self) -> Value {
        let mut o = json!({ "enabled": self.enabled, "systemHome": self.system_home });
        for e in Exception::ALL {
            o[e.key()] = Value::Bool(self.allows(e));
        }
        o
    }

    pub fn allows(self, e: Exception) -> bool {
        match e {
            Exception::Network => self.network,
            Exception::GameFolder => self.game_folder,
            Exception::SharedFolders => self.shared_folders,
            Exception::Devices => self.devices,
        }
    }

    pub fn with(mut self, e: Exception, on: bool) -> Self {
        match e {
            Exception::Network => self.network = on,
            Exception::GameFolder => self.game_folder = on,
            Exception::SharedFolders => self.shared_folders = on,
            Exception::Devices => self.devices = on,
        }
        self
    }
}

/// Store only a changed switch when adding a game. A manual install can
/// already have per-game exceptions, which must survive an opt-out.
pub fn enabled_override(global: &Map<String, Value>, local: &Map<String, Value>, enabled: bool) -> Option<Value> {
    let mut overrides = local.get(KEY).and_then(Value::as_object).cloned().unwrap_or_default();
    let current = overrides.get("enabled").and_then(Value::as_bool).unwrap_or_else(|| Sandbox::from_map(global).enabled);
    if current == enabled {
        return None;
    }
    overrides.insert("enabled".into(), Value::Bool(enabled));
    Some(Value::Object(overrides))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner<'a> {
    Prefix(&'a str),
    Game(&'a str),
}

pub fn private_home(paths: &DataPaths, owner: Owner) -> String {
    let dir = match owner {
        Owner::Prefix(prefix) => paths.sandbox_home_of_prefix(prefix),
        Owner::Game(app) => paths.sandbox_home_of_game(app),
    };
    dir.to_string_lossy().into_owned()
}

#[derive(Debug, Clone, Default)]
pub struct Request<'a> {
    pub folder: Option<&'a str>,
    pub read: Vec<String>,
    pub env: Option<&'a Env>,
}

/// Returns a user-facing reason if bubblewrap sandboxing cannot run here, or `None` when available.
pub fn unavailable(probe: &dyn Probe) -> Option<String> {
    if heronite_platform::flatpak::active() {
        return Some(tr!("The sandbox does not run inside the Flatpak of Heronite, which keeps its games in its own sandbox. Turn it off for this game, or use the AppImage.").into());
    }
    match probe.bwrap() {
        None => Some(tr!("The sandbox needs bubblewrap (bwrap), which is not installed. Install the bubblewrap package, or turn the sandbox off for this game.").into()),
        Some(b) if !b.supported() => Some(tr!(
            "bubblewrap {version} is too old for the sandbox (0.5 or newer is needed). Update it, or turn the sandbox off for this game.",
            version = b.version_text()
        )),
        Some(b) => b.error.clone().map(|e| {
            tr!("bubblewrap cannot create a sandbox on this system ({error}). Turn the sandbox off for this game, or allow unprivileged user namespaces.", error = e)
        }),
    }
}

pub fn prelude(
    ctx: &PlanContext,
    probe: &dyn Probe,
    settings: &GameSettings,
    owner: Owner,
    req: &Request,
) -> Result<Option<Vec<String>>, String> {
    // Inside the Flatpak bubblewrap cannot run, and Windows has no sandbox
    // (settings brought from Linux): the setting is ignored.
    if !settings.sandbox.enabled || !supported() {
        return Ok(None);
    }
    if let Some(why) = unavailable(probe) {
        return Err(why);
    }
    let bwrap = probe.bwrap().expect("checked by unavailable");
    let mounts = Mounts::build(ctx, probe, settings, owner, req, &bwrap)?;
    script::prelude(probe, &bwrap, &settings.sandbox, &mounts).map(Some)
}

pub fn wrap(cmd: Command, prelude: &[String]) -> Command {
    let Some((program, rest)) = prelude.split_first() else { return cmd };
    let mut args = rest.to_vec();
    args.push(cmd.program);
    args.extend(cmd.args);
    Command { program: program.clone(), args, env: cmd.env, cwd: cmd.cwd }
}

pub fn wrap_in_prefix(
    ctx: &PlanContext,
    probe: &dyn Probe,
    settings: &GameSettings,
    cmd: Command,
    req: Request,
) -> Result<Command, String> {
    let env = cmd.env.clone();
    let req = Request { env: Some(&env), ..req };
    match prelude(ctx, probe, settings, Owner::Prefix(&settings.wine_prefix), &req)? {
        Some(p) => Ok(wrap(cmd, &p)),
        None => Ok(cmd),
    }
}

/// Wraps `pre_commands` in the sandbox and drops `wait_after_exit` / `stop.commands` (the sandbox
/// stays alive until its last process exits, and stop commands would spawn a separate wineserver).
pub fn confine(
    prelude: Option<&[String]>,
    pre_commands: Vec<Command>,
    wait_after_exit: Option<Command>,
    stop: StopSpec,
) -> (Vec<Command>, Option<Command>, StopSpec) {
    match prelude {
        None => (pre_commands, wait_after_exit, stop),
        Some(p) => (pre_commands.into_iter().map(|c| wrap(c, p)).collect(), None, StopSpec { commands: Vec::new(), ..stop }),
    }
}

pub fn without_umu() -> String {
    tr!("In the sandbox, Proton runs directly, without umu's Steam runtime container").into()
}

pub fn inner(cmd: &Command) -> Option<Command> {
    if !is_wrapped(cmd) {
        return None;
    }
    let (program, args) = cmd.args[script::ARGS..].split_first()?;
    Some(Command { program: program.clone(), args: args.to_vec(), env: cmd.env.clone(), cwd: cmd.cwd.clone() })
}

/// Runs a prefix tool inside an already-running sandbox for `prefix` so it shares the same wineserver.
pub fn into_running(cmd: Command, prefix: &str, file: Option<&str>) -> Result<Command, String> {
    // Linux programs start a sandbox of their own: no wineserver to share.
    if !cmd.env.contains_key("WINEPREFIX") {
        return Ok(cmd);
    }
    let Some(inner) = inner(&cmd) else { return Ok(cmd) };
    let Some(pid) = host::running_in_prefix(prefix) else { return Ok(cmd) };
    if let Some(path) = file.filter(|p| !host::visible_in(pid, p)) {
        return Err(tr!("The game is running in its sandbox, which cannot see {path}. Close the game to run it.", path));
    }
    Ok(join(&inner, pid))
}

pub fn is_wrapped(cmd: &Command) -> bool {
    script::starts_with_prelude(&cmd.program, &cmd.args)
}

#[cfg(test)]
mod tests;
