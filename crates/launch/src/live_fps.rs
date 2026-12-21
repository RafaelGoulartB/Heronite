//! Changing a running game's FPS limit (the in-game overlay).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::fps_limit;
use crate::plan::Command;
use crate::probe::Probe;

const MANGOHUD_CONFIG: &str = "MANGOHUD_CONFIG";
const MANGOHUD_CONFIGFILE: &str = "MANGOHUD_CONFIGFILE";
const CONTAINER_RO: &str = "PRESSURE_VESSEL_FILESYSTEMS_RO";
const OURS: &str = "# Heronite: the game's FPS limit, changed by the in-game overlay";

static WRITE: Mutex<()> = Mutex::new(());

/// How a running game's limit can change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LiveFps {
    MangoHud {
        file: PathBuf,
        base: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_file: Option<PathBuf>,
        smooth: bool,
        limit: u32,
        hud: bool,
        #[serde(default = "yes")]
        limits: bool,
    },
    Gamescope {
        limit: u32,
    },
}

impl LiveFps {
    /// The limit the game started with (`0` = none).
    pub fn limit(&self) -> u32 {
        match self {
            LiveFps::MangoHud { limit, .. } | LiveFps::Gamescope { limit } => *limit,
        }
    }

    /// Whether MangoHud's HUD shows at launch; `None` when it cannot be shown or hidden from here
    /// (gamescope).
    pub fn hud(&self) -> Option<bool> {
        match self {
            LiveFps::MangoHud { hud, .. } => Some(*hud),
            LiveFps::Gamescope { .. } => None,
        }
    }

    /// Whether the limit can change while the game runs (not when DXVK / VKD3D-Proton holds it).
    pub fn changes_limit(&self) -> bool {
        match self {
            LiveFps::MangoHud { limits, .. } => *limits,
            LiveFps::Gamescope { .. } => true,
        }
    }

    pub fn is_gamescope(&self) -> bool {
        matches!(self, LiveFps::Gamescope { .. })
    }

    /// For a game picked up again: the limit and the HUD as the overlay left them (MangoHud's file
    /// has them), not as they were at launch.
    pub fn current(mut self) -> Self {
        if let LiveFps::MangoHud { file, limit, hud, limits, .. } = &mut self {
            let text = std::fs::read_to_string(&*file).unwrap_or_default();
            let Some(at) = text.rfind(OURS) else { return self };
            // No `fps_limit` line of ours: none (the user's config decides).
            if *limits {
                *limit = 0;
            }
            for line in text[at..].lines() {
                match line.split_once('=') {
                    Some(("fps_limit", v)) => *limit = v.parse().unwrap_or(*limit),
                    Some(("no_display", v)) => *hud = v == "0",
                    _ => {}
                }
            }
        }
        self
    }
}

/// Right before a game starts: when gamescope or MangoHud runs it, makes its limit changeable and
/// says how.
pub fn prepare(cmd: &mut Command, app_name: &str, game_program: Option<&str>, probe: &dyn Probe) -> Option<LiveFps> {
    // DXVK / VKD3D-Proton already limit it: a second limiter would fight theirs
    // (see `fps_limit`), and theirs cannot change. MangoHud's HUD still can.
    let dxvk_limits = crate::env::DXVK_FRAME_RATE.iter().any(|k| cmd.env.get(*k).is_some_and(|v| !v.is_empty() && v != "0"));
    let words = command_words(cmd);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    // The game command follows `--`; only the wrappers before it count.
    let wrappers = &words[..words.iter().position(|w| *w == "--").unwrap_or(words.len())];
    if let Some(i) = wrappers.iter().position(|w| is_program(w, "gamescope")) {
        if wrappers[i..].contains(&"--mangoapp") {
            mangoapp_config(cmd, game_program, probe);
        }
        // gamescope only offers its limit here, and DXVK holds the limit.
        if dxvk_limits {
            return None;
        }
        let limit = wrappers[i..].windows(2).find(|p| p[0] == "-r").and_then(|p| p[1].parse().ok()).unwrap_or(0);
        return Some(LiveFps::Gamescope { limit });
    }
    if !wrappers.iter().any(|w| is_program(w, "mangohud")) {
        return None;
    }
    // Ours, or none at all (the HUD without a limit): anything else is the
    // user's own and stays as it is.
    let (limit, smooth, hud) = match cmd.env.get(MANGOHUD_CONFIG) {
        Some(c) => fps_limit::read_mangohud_config(c).map(|(l, s, hud)| (l, s, hud == fps_limit::Hud::Shown))?,
        None if probe.env_var(MANGOHUD_CONFIG).is_some() => return None,
        None => (0, false, true),
    };
    let base_file = base_file(cmd, game_program, probe);
    let base = read_base(&base_file);
    // Ours says whether it shows from now on, so the user's choice counts first.
    let hud = hud && !hides_hud(&base);
    let file = runtime_file(app_name, probe);
    let live = LiveFps::MangoHud { file: file.clone(), base, base_file: Some(base_file), smooth, limit, hud, limits: !dxvk_limits };
    if let Err(e) = set_mangohud(&live, limit, hud) {
        log::warn!("MangoHud config for {app_name}: {e}");
        return None;
    }
    if limit > 0 || cmd.env.contains_key(MANGOHUD_CONFIG) {
        // `no_display` stays in the file: here it would win over it on every reload.
        cmd.env.insert(MANGOHUD_CONFIG.into(), "read_cfg".into());
    }
    cmd.env.insert(MANGOHUD_CONFIGFILE.into(), file.to_string_lossy().into_owned());
    share_with_container(cmd, &file, probe);
    Some(live)
}

/// gamescope draws MangoHud through mangoapp, which looks for its config like a game would
/// (`/etc/MangoHud.conf` first, then `mangoapp.conf`): it reads the user's, the file a game started
/// with MangoHud would, and follows its changes while the game runs.
fn mangoapp_config(cmd: &mut Command, game_program: Option<&str>, probe: &dyn Probe) {
    let ours_or_none = match cmd.env.get(MANGOHUD_CONFIG) {
        Some(c) => fps_limit::read_mangohud_config(c).is_some(),
        None => probe.env_var(MANGOHUD_CONFIG).is_none(),
    };
    // The user's own `MANGOHUD_CONFIG` or `MANGOHUD_CONFIGFILE` decides.
    if !ours_or_none || cmd.env.contains_key(MANGOHUD_CONFIGFILE) || probe.env_var(MANGOHUD_CONFIGFILE).is_some() {
        return;
    }
    let file = user_config(game_program, probe);
    cmd.env.insert(MANGOHUD_CONFIGFILE.into(), file.to_string_lossy().into_owned());
}

/// The config the game's MangoHud would read: one named for it, else the user's.
fn base_file(cmd: &Command, game_program: Option<&str>, probe: &dyn Probe) -> PathBuf {
    cmd.env
        .get(MANGOHUD_CONFIGFILE)
        .cloned()
        .or_else(|| probe.env_var(MANGOHUD_CONFIGFILE))
        .map(PathBuf::from)
        .unwrap_or_else(|| user_config(game_program, probe))
}

/// The user's config without what the in-game overlay put in it for a game it did not start
/// (removed when that game ends; left behind if Heronite stopped first).
fn read_base(path: &Path) -> String {
    crate::mangohud::conf::without_blocks(&std::fs::read_to_string(path).unwrap_or_default())
}

/// The file of ours MangoHud reads for the game while it runs.
fn runtime_file(app_name: &str, probe: &dyn Probe) -> PathBuf {
    let dir = probe.env_var("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).unwrap_or_else(|| "/tmp".into());
    Path::new(&dir).join("heronite/mangohud").join(format!("{}.conf", file_name(app_name)))
}

/// Sets the limit of a game MangoHud limits (`0` = none of ours: the user's config decides) and
/// whether its HUD shows: it rereads the file a moment later.
pub fn set_mangohud(live: &LiveFps, limit: u32, hud: bool) -> Result<(), String> {
    let LiveFps::MangoHud { file, smooth, limits, .. } = live else { return Err("not MangoHud".into()) };
    let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Written in place: MangoHud watches this path for changes.
    let limit = limits.then_some(limit);
    std::fs::write(file, config_text(&base_now(live), limit, *smooth, hud)).map_err(|e| e.to_string())
}

/// While the game runs: copies a change of the user's config (GOverlay saved it) into MangoHud's
/// file, which MangoHud watches; ours stays as the overlay left it.
pub fn follow_user_config(live: &LiveFps) {
    let LiveFps::MangoHud { file, base_file: Some(_), .. } = live else { return };
    let _one = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(text) = std::fs::read_to_string(file) else { return };
    let Some(at) = text.rfind(OURS) else { return };
    let now = with_ours(&base_now(live), &text[at..]);
    if now != text {
        if let Err(e) = std::fs::write(file, now) {
            log::warn!("MangoHud config {}: {e}", file.display());
        }
    }
}

fn base_now(live: &LiveFps) -> String {
    match live {
        LiveFps::MangoHud { base_file: Some(f), .. } => read_base(f),
        LiveFps::MangoHud { base, .. } => base.clone(),
        LiveFps::Gamescope { .. } => String::new(),
    }
}

fn user_config(game_program: Option<&str>, probe: &dyn Probe) -> PathBuf {
    let dir = crate::mangohud::conf::config_dir(probe).join("MangoHud");
    let shared = dir.join("MangoHud.conf");
    let mut paths = Vec::new();
    if let Some(program) = game_program.filter(|p| !p.is_empty()) {
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
        if name.to_ascii_lowercase().ends_with(".exe") {
            // MangoHud names a Wine program by its `.exe` without the extension.
            paths.push(dir.join(format!("wine-{}.conf", &name[..name.len() - 4])));
        } else if !name.is_empty() {
            if let Some(folder) = Path::new(program).parent().filter(|f| !f.as_os_str().is_empty()) {
                paths.push(folder.join("MangoHud.conf"));
            }
            paths.push(dir.join(format!("{name}.conf")));
        }
    }
    paths.push(shared.clone());
    paths.push(PathBuf::from("/etc/MangoHud.conf"));
    paths.into_iter().find(|p| p.is_file()).unwrap_or(shared)
}

fn command_words(cmd: &Command) -> Vec<String> {
    let mut words = vec![cmd.program.clone()];
    let mut args = cmd.args.iter();
    let mut game = false;
    while let Some(a) = args.next() {
        words.push(a.clone());
        game |= a == "--";
        if a == "--wrapper" && !game {
            if let Some(w) = args.next() {
                words.extend(shlex::split(w).unwrap_or_else(|| vec![w.clone()]));
            }
        }
    }
    words
}

fn share_with_container(cmd: &mut Command, file: &Path, probe: &dyn Probe) {
    let Some(dir) = file.parent().map(|d| d.to_string_lossy().into_owned()) else { return };
    let existing = [cmd.env.get(CONTAINER_RO).cloned().or_else(|| probe.env_var(CONTAINER_RO))];
    if let Some(v) = crate::shared_folders::container_env(&[dir], &existing) {
        cmd.env.insert(CONTAINER_RO.into(), v);
    }
}

fn yes() -> bool {
    true
}

fn config_text(base: &str, limit: Option<u32>, smooth: bool, hud: bool) -> String {
    let mut ours = format!("{OURS}\n");
    // No limit of ours: the user's `fps_limit` (and method) stay.
    if let Some(limit) = limit.filter(|l| *l > 0) {
        ours.push_str(&format!("fps_limit={limit}\n"));
        if smooth {
            ours.push_str("fps_limit_method=early\n");
        }
    }
    ours.push_str(&format!("no_display={}\n", u8::from(!hud)));
    with_ours(base, &ours)
}

fn with_ours(base: &str, ours: &str) -> String {
    let mut text = base.trim_end().to_string();
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(ours);
    text
}

fn hides_hud(config: &str) -> bool {
    config
        .lines()
        .rev()
        .find_map(|l| {
            let (key, value) = l.split_once('=').map_or((l, None), |(k, v)| (k, Some(v)));
            (key.trim() == "no_display").then(|| value.is_none_or(|v| v.trim() != "0"))
        })
        .unwrap_or(false)
}

fn is_program(word: &str, name: &str) -> bool {
    Path::new(word).file_name().is_some_and(|f| f == name)
}

fn file_name(app_name: &str) -> String {
    app_name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;

    fn cmd(program: &str, args: &[&str], env: &[(&str, &str)]) -> Command {
        Command {
            program: program.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            cwd: None,
        }
    }

    fn probe(dir: &Path) -> FakeProbe {
        FakeProbe::new(&dir.join("home").to_string_lossy()).with_env("XDG_RUNTIME_DIR", &dir.join("run").to_string_lossy())
    }

    #[cfg(unix)]
    #[test]
    fn mangohud_limit_moves_into_a_file_with_the_users_config() {
        let tmp = tempfile::tempdir().unwrap();
        let p = probe(tmp.path());
        let user = tmp.path().join("home/.config/MangoHud");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::write(user.join("MangoHud.conf"), "fps\ncpu_temp\nfps_limit=144\n").unwrap();
        let mut c = cmd(
            "/usr/bin/mangohud",
            &["--dlsym", "/games/run.sh"],
            &[("MANGOHUD_CONFIG", "read_cfg,no_display,fps_limit=60,fps_limit_method=early")],
        );
        let live = prepare(&mut c, "steam_400/x", None, &p).unwrap();
        assert_eq!(live.limit(), 60);
        assert_eq!(c.env["MANGOHUD_CONFIG"], "read_cfg", "the limit and no_display leave the variable");
        assert_eq!(live.hud(), Some(false));
        let file = tmp.path().join("run/heronite/mangohud/steam_400_x.conf");
        assert_eq!(c.env["MANGOHUD_CONFIGFILE"], file.to_string_lossy());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("fps\ncpu_temp\nfps_limit=144\n"), "the user's look stays");
        assert!(text.ends_with("fps_limit=60\nfps_limit_method=early\nno_display=1\n"), "ours comes last and wins");

        set_mangohud(&live, 30, false).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().ends_with("fps_limit=30\nfps_limit_method=early\nno_display=1\n"));
        set_mangohud(&live, 0, false).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.ends_with(&format!("fps_limit=144\n{OURS}\nno_display=1\n")), "0 = no limit of ours: the user's counts");
        set_mangohud(&live, 30, true).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.ends_with("fps_limit=30\nfps_limit_method=early\nno_display=0\n"), "shown again, same limit");
    }

    #[cfg(unix)]
    #[test]
    fn mangoapp_in_gamescope_reads_the_users_config_as_it_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let p = probe(tmp.path());
        let user = tmp.path().join("home/.config/MangoHud/MangoHud.conf");
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, "fps\ngpu_temp\n").unwrap();
        let mut c =
            cmd("/usr/bin/gamescope", &["-r", "60", "--mangoapp", "--", "/games/run.sh"], &[("MANGOHUD_CONFIG", "read_cfg,no_display=1")]);
        let live = prepare(&mut c, "g", None, &p).unwrap();
        assert_eq!(live, LiveFps::Gamescope { limit: 60 });
        assert_eq!(c.env["MANGOHUD_CONFIGFILE"], user.to_string_lossy(), "the user's own file, not /etc/MangoHud.conf nor mangoapp.conf");
        assert_eq!(c.env["MANGOHUD_CONFIG"], "read_cfg,no_display=1", "starting hidden stays");

        let mut plain = cmd("/usr/bin/gamescope", &["-r", "60", "--", "/games/run.sh"], &[]);
        prepare(&mut plain, "h", None, &p).unwrap();
        assert!(!plain.env.contains_key("MANGOHUD_CONFIGFILE"), "no mangoapp, no MangoHud");
        let mut own = cmd("/usr/bin/gamescope", &["--mangoapp", "--", "/games/run.sh"], &[("MANGOHUD_CONFIG", "fps,ram")]);
        prepare(&mut own, "i", None, &p).unwrap();
        assert!(!own.env.contains_key("MANGOHUD_CONFIGFILE"), "the user's own variable decides");
    }

    #[test]
    fn what_the_overlay_left_in_the_users_config_does_not_hide_the_next_game() {
        let tmp = tempfile::tempdir().unwrap();
        let p = probe(tmp.path());
        let user = tmp.path().join("home/.config/MangoHud/MangoHud.conf");
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        let block = "# Heronite: HUD shown or hidden by the in-game overlay (removed when the game ends)\nno_display=1\n";
        std::fs::write(&user, format!("fps\n{block}ram\n")).unwrap();
        let mut c = cmd("/usr/bin/mangohud", &["/games/run.sh"], &[]);
        let live = prepare(&mut c, "g", None, &p).unwrap();
        assert_eq!(live.hud(), Some(true));
        let LiveFps::MangoHud { file, .. } = &live else { unreachable!() };
        assert_eq!(std::fs::read_to_string(file).unwrap(), format!("fps\nram\n{OURS}\nno_display=0\n"));
    }

    #[test]
    fn a_change_to_the_users_config_reaches_the_running_game() {
        let tmp = tempfile::tempdir().unwrap();
        let p = probe(tmp.path());
        let user = tmp.path().join("home/.config/MangoHud/MangoHud.conf");
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, "fps\n").unwrap();
        let mut c = cmd("/usr/bin/mangohud", &["/games/run.sh"], &[("MANGOHUD_CONFIG", "read_cfg,fps_limit=60")]);
        let live = prepare(&mut c, "g", None, &p).unwrap();
        let LiveFps::MangoHud { file, .. } = &live else { unreachable!() };
        set_mangohud(&live, 90, false).unwrap();
        let ours = format!("{OURS}\nfps_limit=90\nno_display=1\n");
        std::fs::write(&user, "fps\ncpu_temp\n").unwrap();
        follow_user_config(&live);
        assert_eq!(std::fs::read_to_string(file).unwrap(), format!("fps\ncpu_temp\n{ours}"), "the overlay's choice stays");
        let modified = std::fs::metadata(file).unwrap().modified().unwrap();
        follow_user_config(&live);
        assert_eq!(std::fs::metadata(file).unwrap().modified().unwrap(), modified, "unchanged: not written again");
        set_mangohud(&live, 30, true).unwrap();
        assert!(std::fs::read_to_string(file).unwrap().starts_with("fps\ncpu_temp\n"));
        std::fs::remove_file(file).unwrap();
        follow_user_config(&live);
        assert!(!file.exists());
    }
}
