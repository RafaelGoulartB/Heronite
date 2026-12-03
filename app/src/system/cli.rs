//! Command line and protocol URLs (`src/backend/protocol.ts` of Heroic).
//!
//! Accepted launch forms:
//!
//! * `heronite-rs --launch <runner>_<appName>`, `--launch <runner> <appName>`,
//!   `--launch <appName>` (also `--launch=...`),
//! * `heronite://launch/<appName>`, `heronite://launch/<runner>/<appName>`,
//!   `heronite://launch?appName=..&runner=..[&arg=..][&altExe=..][&gui=false]`
//!   (Heroic's URL forms under this app's own scheme; `heroic://` stays Heroic's).
//! * `heronite://stop?appName=..&runner=..` (and the path forms) closes the
//!   game if the running instance has it running; with no instance it does
//!   nothing (Sunshine runs it when a stream's application ends).
//!   The old `heronite-rs://` scheme is still read: Steam shortcuts made
//!   before the rename keep it.
//! * `heronite://screenshot` (or `--screenshot`) captures the game the
//!   running instance has open, like the screenshot shortcut. A key bound to
//!   it in the desktop's settings stands in for that shortcut where Heronite
//!   cannot register one (a desktop without a global shortcuts portal).
//!
//! * `heronite://ext/<id>/<path>?<query>` goes to the general extension
//!   `<id>` (an OAuth callback, a link of its own) when it handles addresses;
//!   it never counts as the user's gesture: any program can open it.
//!
//! * `heronite://quick-launch` (or `--quick-launch`) opens the quick launcher,
//!   or closes it when it is open: a key bound to it in the desktop's
//!   settings stands in for its shortcut. With no instance running, one
//!   starts without its window.
//!
//! Mod links (`nxm://` from Nexus Mods' "Mod manager download", `ror2mm://`
//! from Thunderstore's "Install with mod manager") go to the mods service.
//!
//! `--open-client <id>` opens a store client (`battlenet`, `ea`, `ubisoft`,
//! `rockstar`; the shortcuts of the clients under Wine) and never shows the
//! window.
//!
//! `--no-gui` means "do not show the window". `--console` and `--fullscreen`
//! show it in console mode and/or fullscreen.
//!
//! `--safe-mode` starts without the desktop theme and without extensions
//! (both stay installed and chosen for the next start); `--theme-dev <dir>` draws
//! the theme folder `dir` and again each time it changes. `heronite-rs theme
//! new|check|pack ...` makes, checks or packs a theme and exits
//! ([`run_theme_command`]). `--ext-dev <dir>` (repeatable) runs the
//! unpacked extension in `dir`; `heronite-rs ext new|check|pack|list ...`
//! makes, checks and packs an extension, or builds a list of them on this
//! computer ([`run_ext_command`]).

use std::path::{Path, PathBuf};

use heronite_data::clients::Client;

/// Runners Heroic's protocol accepts; we also know `zoom`.
pub const RUNNERS: [&str; 6] = ["legendary", "gog", "nile", "itch", "sideload", "zoom"];

/// The URL scheme we handle.
pub const SCHEME: &str = "heronite";

/// The scheme's earlier name, still accepted.
pub const OLD_SCHEME: &str = "heronite-rs";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchRequest {
    /// `None`: search every runner (like `findGame` without a runner).
    pub runner: Option<String>,
    pub app_name: String,
    /// `arg=` parameters (extra game arguments).
    pub args: Vec<String>,
    /// `altExe=` parameter.
    pub alt_exe: Option<String>,
    /// `gui=false|0|no` in the URL.
    pub gui_false: bool,
}

/// `heronite://ext/<id>/<path>?<query>`: an address for a general extension.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtUri {
    /// A valid extension id (`heronite_package::id::valid_id`).
    pub ext_id: String,
    /// The rest of the path, without its leading `/` (`callback`, `auth/done`; may be empty).
    pub path: String,
    /// The query, decoded; a name given twice keeps its last value.
    pub query: std::collections::BTreeMap<String, String>,
}

/// The longest path and query an extension address may have.
const MAX_EXT_URI: usize = 4096;
/// The most query parameters an extension address may have.
const MAX_EXT_PARAMS: usize = 64;

/// What a `heronite://` URL asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlAction {
    Launch(LaunchRequest),
    /// Close this game if it runs (only `app_name` and `runner` are read).
    Stop(LaunchRequest),
    /// Capture the running game.
    Screenshot,
    /// Open (or close) the quick launcher.
    QuickLaunch,
    /// An address for a general extension.
    Ext(ExtUri),
    Ping,
}

/// What the command line asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cli {
    pub launch: Option<LaunchRequest>,
    /// An `nxm://` or `ror2mm://` link to install a mod from.
    pub mod_link: Option<String>,
    /// `--open-client <id>`.
    pub open_client: Option<Client>,
    /// `heronite://stop?..`: the game to close in the running instance.
    pub stop: Option<LaunchRequest>,
    /// `--screenshot` or `heronite://screenshot`: capture the game the
    /// running instance has open.
    pub screenshot: bool,
    /// `--quick-launch` or `heronite://quick-launch`: open (or close) the
    /// quick launcher.
    pub quick_launch: bool,
    /// `heronite://ext/...`: for a general extension.
    pub ext_uri: Option<ExtUri>,
    /// `--no-gui`.
    pub no_gui: bool,
    /// `--console`: switch to console mode.
    pub console: bool,
    /// `--fullscreen`: the window fills the screen.
    pub fullscreen: bool,
    /// `--handoff`: with no instance running, start one on its own (outside
    /// the caller's process group or job) and exit at once. Sunshine ends the
    /// whole group of what it started when the stream quits; the instance
    /// must not be part of it ([`HANDOFF`]).
    pub handoff: bool,
    /// `--autostart`: started with the session (the autostart entry); only
    /// then does "Start minimized" apply.
    pub autostart: bool,
    /// `--safe-mode`: no desktop theme and no general extensions for this
    /// run (the saved theme, and the installed extensions with whether each
    /// is on, stay for the next start).
    pub safe_mode: bool,
    /// `--theme-dev <dir>`: draw the theme folder `dir`, again each time it
    /// changes.
    pub theme_dev: Option<PathBuf>,
    /// `--ext-dev <dir>` (repeatable): run the unpacked general extension in
    /// `dir`, read again when it asks to be reloaded.
    pub ext_dev: Vec<PathBuf>,
    pub help: bool,
    /// Problems worth telling the user (unusable `--launch`).
    pub errors: Vec<String>,
}

pub const HELP: &str = "\
heronite-rs - game Collection

Usage:
  heronite-rs                         open the Collection
  heronite-rs --launch <runner>_<app> launch a game (also: --launch <runner> <app>, --launch <app>)
  heronite-rs [--no-gui] <url>        launch from heronite://launch?appName=..&runner=..
  heronite-rs <nxm://..|ror2mm://..>  install a mod from Nexus Mods or Thunderstore
  heronite-rs --open-client <client>  open battlenet, ea, ubisoft or rockstar (no window)
  heronite-rs --screenshot            capture the running game (for a key bound in the desktop's settings)
  heronite-rs --quick-launch          open or close the quick launcher (for a key bound in the desktop's settings)
  --no-gui                            do not show the window (the process exits when the game ends)
  --console                           open in console mode (it stays on until you leave it)
  --fullscreen                        open the window fullscreen (F11 switches back)
  --autostart                         started with the system (\"Start minimized\" applies)
  --handoff                           start the instance detached and exit at once (Sunshine)
  --display-probe                     print the monitors, their modes and HDR as JSON, and exit
  --safe-mode                         start without the desktop theme and extensions (they stay installed)
  --theme-dev <dir>                   draw the theme folder <dir>, again each time a file in it changes
  heronite-rs theme new <dir> [--id <id>] [--name <name>] [--author <author>]
                                      write a starter desktop theme into <dir>
  heronite-rs theme check <dir|file> [--strict]
                                      check a theme folder or package (--strict: warnings fail too)
  heronite-rs theme pack <dir> [<out.heronite-theme>]
                                      check a theme folder and pack it to share
  --ext-dev <dir>                     run the unpacked extension in <dir> (repeat for more)
  heronite-rs ext new <dir> [--id <id>] [--name <name>]
                                      write a starter extension into <dir>
  heronite-rs ext check <dir>         read an extension folder as an install does, and list what it asks for
  heronite-rs ext pack <dir> [<out-dir>]
                                      pack it to <out-dir>/<id>-<version>.heronite-ext (the same bytes each time)
  heronite-rs ext list <out-dir> <ext-dir>... [--name <list name>]
                                      build a list of extensions on this computer to add in Settings
  -h, --help                          this text
";

/// Prints what [`heronite_display::probe`] reads and exits, before anything
/// else starts (no window, no single-instance check, no data folder). Only
/// reads the displays.
pub const DISPLAY_PROBE: &str = "--display-probe";

/// Whether the command line asks for [`DISPLAY_PROBE`].
pub fn wants_display_probe<I: IntoIterator<Item = std::ffi::OsString>>(args: I) -> bool {
    args.into_iter().any(|a| a == DISPLAY_PROBE)
}

/// See [`Cli::handoff`].
pub const HANDOFF: &str = "--handoff";

/// The arguments of this process for the instance it hands off to: the same,
/// without [`HANDOFF`].
pub fn without_handoff<I: IntoIterator<Item = std::ffi::OsString>>(args: I) -> Vec<std::ffi::OsString> {
    args.into_iter().filter(|a| a != HANDOFF).collect()
}

const THEME_DEV_USAGE: &str = "--theme-dev needs a theme folder: --theme-dev <dir>";
const EXT_DEV_USAGE: &str = "--ext-dev needs an extension folder: --ext-dev <dir>";

/// The subcommand of [`run_theme_command`].
pub const THEME_COMMAND: &str = "theme";

/// Whether the command line is `theme ...` ([`run_theme_command`]).
pub fn wants_theme_command(args: &[String]) -> bool {
    args.first().is_some_and(|a| a == THEME_COMMAND)
}

const THEME_USAGE: &str = "\
usage: heronite-rs theme new <dir> [--id <id>] [--name <name>] [--author <author>]
       heronite-rs theme check <dir|file> [--strict]
       heronite-rs theme pack <dir> [<out.heronite-theme>]
A folder with a console-theme.json is a console theme: check and pack
read it as one (pack writes <id>-<version>.heronite-console-theme).
";

/// `--name value` or `--name=value` among `args`.
fn flag_value(args: &[String], name: &str) -> Option<String> {
    let eq = format!("{name}=");
    args.iter().enumerate().find_map(|(i, a)| match a.strip_prefix(&eq) {
        Some(v) => Some(v.to_owned()),
        None if a == name => args.get(i + 1).cloned(),
        None => None,
    })
}

/// The arguments that are not flags (nor a flag's value) among `args`.
fn positional<'a>(args: &'a [String], with_value: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args {
        if std::mem::take(&mut skip) {
            continue;
        }
        if with_value.contains(&a.as_str()) {
            skip = true;
        } else if !a.starts_with("--") {
            out.push(a.as_str());
        }
    }
    out
}

/// `My cool-theme` → `my-cool-theme`: an id from a folder's name.
fn id_from(name: &str) -> String {
    let mut id = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            id.push(c.to_ascii_lowercase());
        } else if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
    }
    id.trim_end_matches('-').to_owned()
}

/// `my-cool-theme` → `My Cool Theme`.
fn name_from(id: &str) -> String {
    id.split('-')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Prints what a package says of itself and its warnings; returns the
/// warning count.
fn report(pkg: &heronite_themes::ThemePackage) -> usize {
    let m = &pkg.manifest;
    println!(
        "{} ({}) {}: {} layout(s), {} icon(s), {} font file(s)",
        m.name,
        m.id,
        m.version,
        pkg.layouts.len(),
        pkg.icons.len(),
        pkg.fonts.len()
    );
    println!("sha256 {}", pkg.sha256);
    for w in &pkg.warnings {
        println!("warning: {w}");
    }
    pkg.warnings.len()
}

/// Prints what a console theme package says of itself.
fn report_console(pkg: &heronite_themes::console::ConsolePackage) {
    let t = &pkg.theme;
    let pictures = pkg.files.iter().filter(|(n, _)| n.starts_with("images/")).count();
    println!("{} ({}) {}: {} tab(s) ({}), {} picture(s)", t.name, t.id, pkg.version, t.tabs.len(), pkg.layouts().join(", "), pictures);
    println!("sha256 {}", pkg.sha256);
}

fn default_console_pack_out(path: &Path, id: &str, version: &semver::Version) -> PathBuf {
    let folder = if path.file_name().is_some_and(|n| n == heronite_themes::console::MANIFEST) {
        path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
    } else {
        path
    };
    let file = format!("{id}-{version}{}", heronite_themes::console::SUFFIX);
    folder.parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| PathBuf::from(&file), |p| p.join(&file))
}

/// `theme check` / `theme pack` of a console theme (`path` holds a
/// `console-theme.json`); `out` for pack.
fn run_console_theme(sub: &str, path: &Path, out: Option<PathBuf>) -> i32 {
    use heronite_themes::console;
    let pkg = match console::read(path) {
        Ok(pkg) => pkg,
        Err(e) => {
            eprintln!("heronite-rs theme: {e}");
            return 1;
        }
    };
    report_console(&pkg);
    if sub == "check" {
        println!("ok");
        return 0;
    }
    let out = out.unwrap_or_else(|| default_console_pack_out(path, pkg.id(), &pkg.version));
    match console::pack_folder(path, &out) {
        Ok(sha) => {
            println!("packed {} (sha256 {sha})", out.display());
            0
        }
        Err(e) => {
            eprintln!("heronite-rs theme: {e}");
            1
        }
    }
}

/// `heronite-rs theme <new|check|pack> ...` (`args` without `theme`):
/// prints what it did or why it could not, and gives the exit code.
pub fn run_theme_command(args: &[String]) -> i32 {
    use heronite_themes::package;
    let fail = |e: &dyn std::fmt::Display| {
        eprintln!("heronite-rs theme: {e}");
        1
    };
    let sub = args.first().map(String::as_str);
    let rest = args.get(1..).unwrap_or_default();
    match sub {
        Some("new") => {
            let [dir] = positional(rest, &["--id", "--name", "--author"])[..] else {
                eprint!("{THEME_USAGE}");
                return 2;
            };
            let dir = Path::new(dir);
            let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let id = flag_value(rest, "--id").unwrap_or_else(|| id_from(&folder));
            let name = flag_value(rest, "--name").unwrap_or_else(|| name_from(&id));
            let author = flag_value(rest, "--author").unwrap_or_else(|| "Unknown".to_owned());
            match package::scaffold_new(dir, &id, &name, &author, None) {
                Ok(()) => {
                    println!("wrote the theme \"{name}\" ({id}) into {}", dir.display());
                    println!("try it: heronite-rs --theme-dev {}", dir.display());
                    0
                }
                Err(e) => fail(&e),
            }
        }
        Some("check") => {
            let [path] = positional(rest, &[])[..] else {
                eprint!("{THEME_USAGE}");
                return 2;
            };
            if heronite_themes::console::is_console_package(Path::new(path)) {
                return run_console_theme("check", Path::new(path), None);
            }
            match package::read(Path::new(path)) {
                Ok(pkg) => {
                    let warnings = report(&pkg);
                    if !pkg.manifest.supported() {
                        return fail(&format!("it needs a later Heronite (theme api {})", pkg.manifest.api));
                    }
                    if warnings > 0 && rest.iter().any(|a| a == "--strict") {
                        return fail(&format!("{warnings} warning(s)"));
                    }
                    println!("ok");
                    0
                }
                Err(e) => fail(&e),
            }
        }
        Some("pack") => {
            let (dir, out) = match positional(rest, &[])[..] {
                [dir] => (dir, None),
                [dir, out] => (dir, Some(PathBuf::from(out))),
                _ => {
                    eprint!("{THEME_USAGE}");
                    return 2;
                }
            };
            let dir = Path::new(dir);
            if heronite_themes::console::is_console_package(dir) {
                return run_console_theme("pack", dir, out);
            }
            let pkg = match package::read(dir) {
                Ok(pkg) => pkg,
                Err(e) => return fail(&e),
            };
            report(&pkg);
            let out = out.unwrap_or_else(|| {
                let file = format!("{}-{}{}", pkg.manifest.id, pkg.manifest.version, package::SUFFIX);
                dir.parent().map_or_else(|| PathBuf::from(&file), |p| p.join(&file))
            });
            match package::pack_folder(dir, &out) {
                Ok(sha) => {
                    println!("packed {} (sha256 {sha})", out.display());
                    0
                }
                Err(e) => fail(&e),
            }
        }
        _ => {
            eprint!("{THEME_USAGE}");
            2
        }
    }
}

/// The subcommand of [`run_ext_command`].
pub const EXT_COMMAND: &str = "ext";

/// Whether the command line is `ext ...` ([`run_ext_command`]).
pub fn wants_ext_command(args: &[String]) -> bool {
    args.first().is_some_and(|a| a == EXT_COMMAND)
}

const EXT_USAGE: &str = "\
usage: heronite-rs ext new <dir> [--id <id>] [--name <name>]
       heronite-rs ext check <dir>
       heronite-rs ext pack <dir> [<out-dir>]
       heronite-rs ext list <out-dir> <ext-dir>... [--name <list name>]
";

/// `heronite-rs ext <new|check|pack|list> ...` (`args` without `ext`): an
/// extension author's tools ([`heronite_ext::devtools`]). Prints what it did
/// or why it could not, and gives the exit code.
pub fn run_ext_command(args: &[String]) -> i32 {
    use heronite_ext::devtools;
    let fail = |e: &dyn std::fmt::Display| {
        eprintln!("heronite-rs ext: {e}");
        1
    };
    let sub = args.first().map(String::as_str);
    let rest = args.get(1..).unwrap_or_default();
    match sub {
        Some("new") => {
            let [dir] = positional(rest, &["--id", "--name"])[..] else {
                eprint!("{EXT_USAGE}");
                return 2;
            };
            let dir = Path::new(dir);
            let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let id = flag_value(rest, "--id").unwrap_or_else(|| id_from(&folder));
            let name = flag_value(rest, "--name").unwrap_or_else(|| name_from(&id));
            match devtools::new_extension(dir, &id, &name) {
                Ok(_) => {
                    println!("wrote the extension \"{name}\" ({id}) into {}", dir.display());
                    println!("check it: heronite-rs ext check {}", dir.display());
                    println!("run it:   heronite-rs --ext-dev {}", dir.display());
                    0
                }
                Err(e) => fail(&e),
            }
        }
        Some("check") => {
            let [dir] = positional(rest, &[])[..] else {
                eprint!("{EXT_USAGE}");
                return 2;
            };
            let report = devtools::check(Path::new(dir));
            print!("{}", report.render());
            i32::from(!report.ok())
        }
        Some("pack") => {
            let (dir, out) = match positional(rest, &[])[..] {
                [dir] => (dir, PathBuf::from(".")),
                [dir, out] => (dir, PathBuf::from(out)),
                _ => {
                    eprint!("{EXT_USAGE}");
                    return 2;
                }
            };
            let report = devtools::check(Path::new(dir));
            if !report.ok() {
                print!("{}", report.render());
                return 1;
            }
            match devtools::pack(Path::new(dir), &out) {
                Ok(file) => {
                    let sha = std::fs::read(&file).map(|b| heronite_package::id::sha256_hex(&b)).unwrap_or_default();
                    println!("packed {} (sha256 {sha})", file.display());
                    0
                }
                Err(e) => fail(&e),
            }
        }
        Some("list") => {
            let pos = positional(rest, &["--name"]);
            let [out, dirs @ ..] = &pos[..] else {
                eprint!("{EXT_USAGE}");
                return 2;
            };
            if dirs.is_empty() {
                eprint!("{EXT_USAGE}");
                return 2;
            }
            let name = flag_value(rest, "--name").unwrap_or_else(|| "My extensions".to_owned());
            let dirs: Vec<PathBuf> = dirs.iter().map(PathBuf::from).collect();
            match devtools::write_local_list(Path::new(out), &dirs, &name) {
                Ok(index) => {
                    println!("wrote the list \"{name}\" with {} extension(s): {}", dirs.len(), index.display());
                    println!("add it: menu > Extensions > Lists... > Add an extension list, then paste");
                    println!("        {}", index.display());
                    println!("or start Heronite with it as its own list:");
                    println!("        HERONITE_GENERAL_EXTENSIONS_INDEX={} heronite-rs", index.display());
                    0
                }
                Err(e) => fail(&e),
            }
        }
        _ => {
            eprint!("{EXT_USAGE}");
            2
        }
    }
}

const OPEN_CLIENT_USAGE: &str = "--open-client needs a store client: battlenet, ea, ubisoft or rockstar";

fn is_runner(s: &str) -> bool {
    RUNNERS.contains(&s)
}

/// `legendary_Quail` -> (`legendary`, `Quail`); anything else is just an
/// app name.
pub fn split_key(s: &str) -> (Option<String>, String) {
    for r in RUNNERS {
        if let Some(rest) = s.strip_prefix(r).and_then(|x| x.strip_prefix('_')) {
            if !rest.is_empty() {
                return (Some(r.to_string()), rest.to_string());
            }
        }
    }
    (None, s.to_string())
}

fn percent_decode(s: &str) -> String {
    heronite_data::paths::percent_decode(&s.replace('+', " "))
}

fn gui_false(v: &str) -> bool {
    matches!(v, "false" | "0" | "no")
}

/// A full path on this computer: `/…`, or on Windows one on a drive
/// (`C:\…`); never a network share (`\\server\share`), which a link from a
/// web page could name.
fn local_full_path(p: &str) -> bool {
    use std::path::{Component, Path, Prefix};
    let path = Path::new(p);
    match path.components().next() {
        Some(Component::Prefix(d)) => path.is_absolute() && matches!(d.kind(), Prefix::Disk(_)),
        // `//server/share` names a share on Windows too.
        _ => p.starts_with('/') && !(cfg!(windows) && p[1..].starts_with(['/', '\\'])),
    }
}

/// Parses `heronite://...` (or `heronite-rs://...`); `None` for other
/// strings, other schemes and unknown hosts.
pub fn parse_url(url: &str) -> Option<UrlAction> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case(SCHEME) && !scheme.eq_ignore_ascii_case(OLD_SCHEME) {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or(rest);
    let (before_query, query) = match rest.split_once('?') {
        Some((a, b)) => (a, b),
        None => (rest, ""),
    };
    let (host, path) = match before_query.find('/') {
        Some(i) => (&before_query[..i], &before_query[i..]),
        None => (before_query, ""),
    };
    let params: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(p), String::new()),
        })
        .collect();
    let param = |name: &str| params.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());

    match host.to_ascii_lowercase().as_str() {
        "ping" => Some(UrlAction::Ping),
        "ext" => parse_ext_uri(path, query).map(UrlAction::Ext),
        "screenshot" => Some(UrlAction::Screenshot),
        "quick-launch" => Some(UrlAction::QuickLaunch),
        host @ ("launch" | "stop") => {
            let mut req = LaunchRequest { gui_false: param("gui").is_some_and(|g| gui_false(&g)), ..Default::default() };
            let (app_name, runner);
            // Windows adds a trailing / to shortcuts: "/" means "no path".
            if !path.is_empty() && path != "/" {
                let mut segs: Vec<String> = path.split('/').filter(|s| !s.is_empty()).map(percent_decode).collect();
                app_name = segs.pop();
                runner = segs.pop();
            } else {
                app_name = param("appName");
                runner = param("runner");
                req.args = params.iter().filter(|(k, _)| k == "arg").map(|(_, v)| v.clone()).collect();
                req.alt_exe = param("altExe").filter(|p| local_full_path(p));
            }
            req.app_name = app_name.filter(|a| !a.is_empty())?;
            req.runner = runner.filter(|r| is_runner(r));
            Some(if host == "stop" { UrlAction::Stop(req) } else { UrlAction::Launch(req) })
        }
        _ => None,
    }
}

/// The extension address `/<id>/<path>` with `query`: `None` when the id is
/// not one, the path leaves its folder or holds a control character, or it
/// is too long.
fn parse_ext_uri(path: &str, query: &str) -> Option<ExtUri> {
    if path.len() + query.len() > MAX_EXT_URI {
        return None;
    }
    let rest = path.strip_prefix('/')?;
    let (id, sub) = rest.split_once('/').unwrap_or((rest, ""));
    let id = percent_decode(id);
    if !heronite_package::id::valid_id(&id) {
        return None;
    }
    let segs: Vec<String> = sub.split('/').filter(|s| !s.is_empty()).map(heronite_data::paths::percent_decode).collect();
    if segs.iter().any(|s| s == "." || s == ".." || s.contains('/') || s.chars().any(char::is_control)) {
        return None;
    }
    let mut params = std::collections::BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (percent_decode(k), percent_decode(v));
        if k.is_empty() || k.chars().chain(v.chars()).any(char::is_control) {
            return None;
        }
        params.insert(k, v);
        if params.len() > MAX_EXT_PARAMS {
            return None;
        }
    }
    Some(ExtUri { ext_id: id, path: segs.join("/"), query: params })
}

/// `nxm://…` (Nexus Mods) or `ror2mm://…` (Thunderstore).
pub fn is_mod_link(arg: &str) -> bool {
    arg.split_once("://").is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("nxm") || scheme.eq_ignore_ascii_case("ror2mm"))
}

/// Parses the arguments after the program name.
pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Cli {
    let args: Vec<String> = args.into_iter().collect();
    let mut cli = Cli::default();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "--no-gui" => cli.no_gui = true,
            "--console" => cli.console = true,
            "--fullscreen" => cli.fullscreen = true,
            HANDOFF => cli.handoff = true,
            "--autostart" => cli.autostart = true,
            "--screenshot" => cli.screenshot = true,
            "--quick-launch" => cli.quick_launch = true,
            "--safe-mode" => cli.safe_mode = true,
            "--theme-dev" => match args.get(i + 1).filter(|s| !s.starts_with("--")) {
                Some(dir) => {
                    cli.theme_dev = Some(PathBuf::from(dir));
                    i += 1;
                }
                None => cli.errors.push(THEME_DEV_USAGE.into()),
            },
            _ if a.starts_with("--theme-dev=") => match &a["--theme-dev=".len()..] {
                "" => cli.errors.push(THEME_DEV_USAGE.into()),
                dir => cli.theme_dev = Some(PathBuf::from(dir)),
            },
            "--ext-dev" => match args.get(i + 1).filter(|s| !s.starts_with("--")) {
                Some(dir) => {
                    cli.ext_dev.push(PathBuf::from(dir));
                    i += 1;
                }
                None => cli.errors.push(EXT_DEV_USAGE.into()),
            },
            _ if a.starts_with("--ext-dev=") => match &a["--ext-dev=".len()..] {
                "" => cli.errors.push(EXT_DEV_USAGE.into()),
                dir => cli.ext_dev.push(PathBuf::from(dir)),
            },
            "-h" | "--help" => cli.help = true,
            "--launch" => {
                let first = args.get(i + 1).filter(|s| !s.starts_with("--"));
                match first {
                    None => cli.errors.push("--launch needs a game: --launch <runner>_<appName>".into()),
                    Some(first) => {
                        let second = args.get(i + 2).filter(|s| !s.starts_with('-') && !s.contains("://"));
                        let req = match second {
                            Some(app) if is_runner(first) => {
                                i += 1;
                                LaunchRequest { runner: Some(first.clone()), app_name: app.clone(), ..Default::default() }
                            }
                            _ => {
                                let (runner, app_name) = split_key(first);
                                LaunchRequest { runner, app_name, ..Default::default() }
                            }
                        };
                        i += 1;
                        cli.launch = Some(req);
                    }
                }
            }
            "--open-client" => {
                let id = args.get(i + 1).filter(|s| !s.starts_with("--"));
                match id.and_then(|id| Client::from_id(id)) {
                    Some(client) => cli.open_client = Some(client),
                    None => cli.errors.push(OPEN_CLIENT_USAGE.into()),
                }
                if id.is_some() {
                    i += 1;
                }
            }
            _ if a.starts_with("--open-client=") => match Client::from_id(&a["--open-client=".len()..]) {
                Some(client) => cli.open_client = Some(client),
                None => cli.errors.push(OPEN_CLIENT_USAGE.into()),
            },
            _ if a.starts_with("--launch=") => {
                let (runner, app_name) = split_key(&a["--launch=".len()..]);
                if app_name.is_empty() {
                    cli.errors.push("--launch needs a game: --launch=<runner>_<appName>".into());
                } else {
                    cli.launch = Some(LaunchRequest { runner, app_name, ..Default::default() });
                }
            }
            _ if is_mod_link(a) => cli.mod_link = Some(a.clone()),
            _ => {
                match parse_url(a) {
                    // `--launch X` already seen wins over nothing; a URL fills in when absent.
                    Some(UrlAction::Launch(req)) if cli.launch.is_none() => cli.launch = Some(req),
                    Some(UrlAction::Stop(req)) => cli.stop = Some(req),
                    Some(UrlAction::Screenshot) => cli.screenshot = true,
                    Some(UrlAction::QuickLaunch) => cli.quick_launch = true,
                    Some(UrlAction::Ext(uri)) => cli.ext_uri = Some(uri),
                    _ => {}
                }
            }
        }
        i += 1;
    }
    cli
}

impl Cli {
    /// Should this launch keep the window hidden? (`--no-gui`, `gui=false`, or
    /// the `hideWindowOnProtocolLaunch` setting.) Opening a store client
    /// never shows it.
    pub fn hide_window(&self, hide_setting: bool) -> bool {
        if self.open_client.is_some() {
            return true;
        }
        match &self.launch {
            Some(req) => self.no_gui || req.gui_false || hide_setting,
            None => self.no_gui,
        }
    }

    /// `--console` / `--fullscreen` ask for the window (over "start
    /// minimized"); hiding it still wins.
    pub fn wants_window(&self) -> bool {
        self.console || self.fullscreen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Cli {
        parse(args.iter().map(|s| s.to_string()))
    }

    fn req(runner: Option<&str>, app: &str) -> LaunchRequest {
        LaunchRequest { runner: runner.map(str::to_string), app_name: app.into(), ..Default::default() }
    }

    #[test]
    fn extension_addresses() {
        let Some(UrlAction::Ext(uri)) = parse_url("heronite://ext/backloggd/callback?code=123") else { panic!() };
        assert_eq!(uri.ext_id, "backloggd");
        assert_eq!(uri.path, "callback");
        assert_eq!(uri.query.get("code").map(String::as_str), Some("123"));
        assert_eq!(p(&["heronite://ext/backloggd/callback?code=123"]).ext_uri, Some(uri));

        let Some(UrlAction::Ext(deep)) = parse_url("heronite://ext/romm-sync/auth/done/?state=a%20b&x") else { panic!() };
        assert_eq!((deep.path.as_str(), deep.query["state"].as_str(), deep.query["x"].as_str()), ("auth/done", "a b", ""));
        let Some(UrlAction::Ext(bare)) = parse_url("heronite://ext/aniki") else { panic!() };
        assert!(bare.path.is_empty() && bare.query.is_empty());

        for bad in [
            "heronite://ext/",
            "heronite://ext",
            "heronite://ext/Bad_Id/callback",
            "heronite://ext/../etc/passwd",
            "heronite://ext/backloggd/../../x",
            "heronite://ext/backloggd/%2e%2e/x",
            "heronite://ext/backloggd/a%2Fb",
            "heronite://ext/backloggd/cb?=1",
            "heronite://ext/backloggd/cb?code=%0a",
        ] {
            assert_eq!(parse_url(bad), None, "{bad}");
        }
        let long = format!("heronite://ext/backloggd/cb?code={}", "x".repeat(MAX_EXT_URI));
        assert_eq!(parse_url(&long), None);
        assert_eq!(p(&["heronite://ext/../x"]).ext_uri, None);
    }

    #[test]
    fn safe_mode_and_a_theme_folder() {
        let c = p(&["--safe-mode", "--theme-dev", "/work/my-theme"]);
        assert!(c.safe_mode);
        assert_eq!(c.theme_dev, Some(PathBuf::from("/work/my-theme")));
        assert!(c.errors.is_empty());
        assert_eq!(p(&["--theme-dev=themes/neon"]).theme_dev, Some(PathBuf::from("themes/neon")));
        assert_eq!(p(&["--theme-dev"]).errors.len(), 1);
        assert_eq!(p(&["--theme-dev", "--console"]).errors.len(), 1);
        assert!(!p(&[]).safe_mode);
    }

    #[test]
    fn safe_mode_goes_with_any_start() {
        let c = p(&["--console", "--safe-mode", "--launch", "legendary_Fortnite"]);
        assert!(c.safe_mode && c.console && c.errors.is_empty());
        assert_eq!(c.launch, Some(req(Some("legendary"), "Fortnite")));
        assert!(p(&["--safe-mode", "--no-gui"]).safe_mode);
        // It is a flag, not a URL's: a heronite:// address never turns it on.
        assert!(!p(&["heronite://launch/Fortnite?safe-mode=1"]).safe_mode);
        assert!(HELP.contains("--safe-mode") && HELP.contains("without the desktop theme and extensions"));
    }

    #[test]
    fn extension_folders_for_development() {
        let c = p(&["--ext-dev", "/work/a", "--safe-mode", "--ext-dev=b/c"]);
        assert_eq!(c.ext_dev, [PathBuf::from("/work/a"), PathBuf::from("b/c")]);
        assert!(c.safe_mode && c.errors.is_empty());
        assert!(p(&[]).ext_dev.is_empty());
        assert_eq!(p(&["--ext-dev"]).errors.len(), 1);
        assert_eq!(p(&["--ext-dev", "--console"]).errors.len(), 1);
        assert_eq!(p(&["--ext-dev="]).errors.len(), 1);
        assert!(HELP.contains("--ext-dev <dir>") && HELP.contains("ext list <out-dir>"));
    }

    #[test]
    fn the_ext_subcommand_makes_checks_packs_and_lists() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(wants_ext_command(&args(&["ext", "check", "x"])));
        assert!(!wants_ext_command(&args(&["theme", "check", "x"])));
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("Demo Ext");
        let path = |p: &Path| p.display().to_string();
        assert_eq!(run_ext_command(&args(&["new", &path(&ext)])), 0);
        assert!(ext.join("extension.toml").is_file());
        assert_eq!(run_ext_command(&args(&["new", &path(&ext)])), 1, "not over what is there");
        assert_eq!(run_ext_command(&args(&["check", &path(&ext)])), 0);
        let dist = dir.path().join("dist");
        assert_eq!(run_ext_command(&args(&["pack", &path(&ext), &path(&dist)])), 0);
        assert!(dist.join("demo-ext-0.1.0.heronite-ext").is_file());
        let list = dir.path().join("list");
        assert_eq!(run_ext_command(&args(&["list", &path(&list), &path(&ext), "--name", "Mine"])), 0);
        assert!(list.join("index.json").is_file());
        assert_eq!(run_ext_command(&args(&["list", &path(&list)])), 2, "a list needs a folder");
        assert_eq!(run_ext_command(&args(&["check"])), 2);
        assert_eq!(run_ext_command(&args(&["nope"])), 2);
        assert_eq!(run_ext_command(&args(&["check", &path(&dir.path().join("missing"))])), 1);
    }

    #[test]
    fn the_theme_subcommand() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(wants_theme_command(&args(&["theme", "check", "x"])));
        assert!(!wants_theme_command(&args(&["--theme-dev", "x"])));
        assert!(!wants_theme_command(&args(&[])));
        assert_eq!(id_from("My cool_Theme 2"), "my-cool-theme-2");
        assert_eq!(name_from("my-cool-theme"), "My Cool Theme");
        assert_eq!(positional(&args(&["dir", "--id", "x", "--name=y"]), &["--id"]), ["dir"]);
        assert_eq!(flag_value(&args(&["--id", "x"]), "--id").as_deref(), Some("x"));
        assert_eq!(flag_value(&args(&["--name=Neon Arcade"]), "--name").as_deref(), Some("Neon Arcade"));
        let v = semver::Version::new(1, 0, 0);
        assert_eq!(
            default_console_pack_out(Path::new("my-theme"), "night-shelf", &v),
            PathBuf::from("night-shelf-1.0.0.heronite-console-theme")
        );
        assert_eq!(
            default_console_pack_out(Path::new("my-theme/console-theme.json"), "night-shelf", &v),
            PathBuf::from("night-shelf-1.0.0.heronite-console-theme")
        );
        assert_eq!(
            default_console_pack_out(Path::new("a/b/my-theme/console-theme.json"), "night-shelf", &v),
            Path::new("a").join("b").join("night-shelf-1.0.0.heronite-console-theme")
        );
        assert_eq!(
            default_console_pack_out(Path::new("console-theme.json"), "night-shelf", &v),
            PathBuf::from("night-shelf-1.0.0.heronite-console-theme")
        );
    }

    #[test]
    fn launch_flag_forms() {
        assert_eq!(p(&["--launch", "legendary_Quail"]).launch, Some(req(Some("legendary"), "Quail")));
        assert_eq!(p(&["--launch", "legendary", "Quail"]).launch, Some(req(Some("legendary"), "Quail")));
        assert_eq!(p(&["--launch", "Quail"]).launch, Some(req(None, "Quail")));
        assert_eq!(p(&["--launch=sideload_abc_def"]).launch, Some(req(Some("sideload"), "abc_def")));
        // app names with underscores keep them
        assert_eq!(p(&["--launch", "gog_1207658930"]).launch, Some(req(Some("gog"), "1207658930")));
        // unknown prefix is part of the app name
        assert_eq!(p(&["--launch", "epic_x"]).launch, Some(req(None, "epic_x")));
        // a runner alone is an app name candidate, not a pair
        assert_eq!(p(&["--launch", "gog", "--no-gui"]).launch, Some(req(None, "gog")));
        assert!(p(&["--launch"]).launch.is_none());
        assert!(!p(&["--launch"]).errors.is_empty());
        assert!(!p(&["--launch", "--no-gui"]).errors.is_empty());
    }

    #[test]
    fn no_gui_and_help() {
        let c = p(&["--no-gui", "--launch", "gog_1"]);
        assert!(c.no_gui);
        assert!(c.hide_window(false));
        assert!(p(&["--help"]).help && p(&["-h"]).help);
        assert!(!p(&[]).no_gui);
        assert!(!p(&[]).hide_window(true), "the setting only applies to launches");
        assert!(p(&["--launch", "gog_1"]).hide_window(true));
        assert!(!p(&["--launch", "gog_1"]).hide_window(false));
    }

    #[test]
    fn display_probe_is_spotted_anywhere_and_ignored_by_parse() {
        let os = |args: &[&str]| args.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert!(wants_display_probe(os(&["--display-probe"])));
        assert!(wants_display_probe(os(&["--no-gui", "--display-probe"])));
        assert!(!wants_display_probe(os(&["--launch", "gog_1"])));
        assert!(!wants_display_probe(os(&["--display-probe=x"])));
        // Never mistaken for a launch or an error.
        let c = p(&["--display-probe"]);
        assert!(c.launch.is_none() && c.errors.is_empty());
    }

    #[test]
    fn handoff_is_read_and_left_out_of_the_new_instance() {
        let c = p(&["--no-gui", "--handoff", "heronite://launch?appName=1&runner=gog"]);
        assert!(c.handoff && c.no_gui);
        assert_eq!(c.launch.map(|r| r.app_name).as_deref(), Some("1"));
        assert!(c.errors.is_empty());
        assert!(!p(&["--no-gui"]).handoff);
        let args = ["--no-gui", "--handoff", "heronite://launch?appName=1&runner=gog"].map(std::ffi::OsString::from);
        assert_eq!(without_handoff(args), ["--no-gui", "heronite://launch?appName=1&runner=gog"].map(std::ffi::OsString::from));
    }

    #[test]
    fn console_and_fullscreen() {
        let c = p(&["--console", "--fullscreen"]);
        assert!(c.console && c.fullscreen && c.wants_window());
        assert!(!p(&[]).wants_window());
        assert!(p(&["--autostart"]).autostart && !p(&[]).autostart);
        assert!(p(&["--fullscreen"]).wants_window());
        // they mix with a launch and do not eat its arguments
        let c = p(&["--console", "--launch", "gog", "1"]);
        assert!(c.console);
        assert_eq!(c.launch, Some(req(Some("gog"), "1")));
        let c = p(&["--launch", "gog_1", "--fullscreen"]);
        assert!(c.fullscreen);
        assert_eq!(c.launch, Some(req(Some("gog"), "1")));
    }

    #[test]
    fn url_path_forms() {
        let l = |u: &str| match parse_url(u) {
            Some(UrlAction::Launch(r)) => r,
            other => panic!("{u}: {other:?}"),
        };
        assert_eq!(l("heronite://launch/Quail"), req(None, "Quail"));
        assert_eq!(l("heronite://launch/legendary/Quail"), req(Some("legendary"), "Quail"));
        assert_eq!(l("heronite://launch/gog/123"), req(Some("gog"), "123"));
        assert_eq!(l("HERONITE://launch/gog/123/"), req(Some("gog"), "123"));
        // unknown runner is ignored (findGame searches all runners)
        assert_eq!(l("heronite://launch/steam/123"), req(None, "123"));
        assert_eq!(l("heronite://launch/My%20Game"), req(None, "My Game"));
    }

    #[test]
    fn old_scheme_still_launches() {
        // Steam shortcuts made before the rename
        let c = p(&["--no-gui", "heronite-rs://launch?appName=Quail&runner=legendary"]);
        assert_eq!(c.launch, Some(req(Some("legendary"), "Quail")));
        assert_eq!(parse_url("HERONITE-RS://ping"), Some(UrlAction::Ping));
    }

    #[test]
    fn url_query_forms() {
        let l = |u: &str| match parse_url(u) {
            Some(UrlAction::Launch(r)) => r,
            other => panic!("{u}: {other:?}"),
        };
        assert_eq!(l("heronite://launch?appName=Quail&runner=legendary"), req(Some("legendary"), "Quail"));
        assert_eq!(l("heronite://launch/?appName=Quail&runner=nile"), req(Some("nile"), "Quail"));
        let r = l("heronite://launch?appName=Quail&runner=sideload&arg=--fast&arg=a%20b&altExe=%2Fgames%2Fx.exe&gui=false");
        assert_eq!(r.runner.as_deref(), Some("sideload"));
        assert_eq!(r.args, vec!["--fast", "a b"]);
        assert_eq!(r.alt_exe.as_deref(), Some("/games/x.exe"));
        assert!(r.gui_false);
        // gui=0 / gui=no
        assert!(l("heronite://launch?appName=a&gui=0").gui_false);
        assert!(l("heronite://launch?appName=a&gui=no").gui_false);
        assert!(!l("heronite://launch?appName=a&gui=true").gui_false);
        // relative altExe is refused
        assert!(l("heronite://launch?appName=a&altExe=x.exe").alt_exe.is_none());
        // a Windows drive's path is kept there, a network share never
        let drive = l("heronite://launch?appName=a&altExe=C%3A%5CGames%5Cx.exe").alt_exe;
        assert_eq!(drive.as_deref(), cfg!(windows).then_some(r"C:\Games\x.exe"));
        assert!(l("heronite://launch?appName=a&altExe=%5C%5Cserver%5Cshare%5Cx.exe").alt_exe.is_none());
        let slashes = l("heronite://launch?appName=a&altExe=%2F%2Fserver%2Fshare%2Fx.exe").alt_exe;
        assert_eq!(slashes.is_some(), !cfg!(windows), "a share on Windows, a path on Linux");
        // fragment is ignored
        assert_eq!(l("heronite://launch?appName=a#frag").app_name, "a");
    }

    #[test]
    fn mod_links() {
        let c = p(&["nxm://skyrimspecialedition/mods/12604/files/35407?key=a&expires=1&user_id=2"]);
        assert_eq!(c.mod_link.as_deref(), Some("nxm://skyrimspecialedition/mods/12604/files/35407?key=a&expires=1&user_id=2"));
        assert!(c.launch.is_none());
        assert!(p(&["ROR2MM://v1/install/thunderstore.io/a/b/1.0.0/"]).mod_link.is_some());
        assert!(p(&["heronite://launch/Quail"]).mod_link.is_none());
        assert!(!is_mod_link("nxm:/broken"));
    }

    #[test]
    fn stop_urls() {
        assert_eq!(parse_url("heronite://stop?appName=Quail&runner=legendary"), Some(UrlAction::Stop(req(Some("legendary"), "Quail"))));
        assert_eq!(parse_url("heronite://stop/gog/1"), Some(UrlAction::Stop(req(Some("gog"), "1"))));
        let c = p(&["heronite://stop?appName=My%20Game&runner=sideload"]);
        assert_eq!(c.stop, Some(req(Some("sideload"), "My Game")));
        assert!(c.launch.is_none());
    }

    #[test]
    fn screenshot_requests() {
        assert_eq!(parse_url("heronite://screenshot"), Some(UrlAction::Screenshot));
        assert_eq!(parse_url("heronite://screenshot/"), Some(UrlAction::Screenshot));
        assert!(p(&["heronite://screenshot"]).screenshot);
        let c = p(&["--screenshot"]);
        assert!(c.screenshot && c.launch.is_none() && c.errors.is_empty());
        assert!(!p(&["--no-gui"]).screenshot);
        // It does not eat a launch that comes with it.
        let c = p(&["--screenshot", "--launch", "gog_1"]);
        assert!(c.screenshot);
        assert_eq!(c.launch, Some(req(Some("gog"), "1")));
    }

    #[test]
    fn quick_launch_requests() {
        assert_eq!(parse_url("heronite://quick-launch"), Some(UrlAction::QuickLaunch));
        assert_eq!(parse_url("heronite://quick-launch/"), Some(UrlAction::QuickLaunch));
        assert!(p(&["heronite://quick-launch"]).quick_launch);
        let c = p(&["--quick-launch"]);
        assert!(c.quick_launch && c.launch.is_none() && c.errors.is_empty());
        assert!(!p(&[]).quick_launch);
    }

    #[test]
    fn url_rejections() {
        assert_eq!(parse_url("heronite://ping"), Some(UrlAction::Ping));
        assert_eq!(parse_url("heronite://ping?x=1"), Some(UrlAction::Ping));
        assert_eq!(parse_url("heronite://launch"), None, "no appName");
        assert_eq!(parse_url("heronite://launch?runner=gog"), None);
        assert_eq!(parse_url("heronite://other/thing"), None);
        assert_eq!(parse_url("heronite://stop"), None, "no appName");
        assert_eq!(parse_url("https://launch/x"), None);
        assert_eq!(parse_url("heroic://launch/Quail"), None, "Heroic's own links are not ours");
        assert_eq!(parse_url("heronitex://launch/Quail"), None);
        assert_eq!(parse_url("not a url"), None);
    }

    #[test]
    fn url_as_argument() {
        let c = p(&["--no-gui", "heronite://launch?appName=Quail&runner=legendary"]);
        assert_eq!(c.launch, Some(req(Some("legendary"), "Quail")));
        assert!(c.no_gui);
        // gui=false in the URL hides the window even without the flag
        let c = p(&["heronite://launch/Quail?gui=false"]);
        assert!(c.hide_window(false));
        // Electron-style leftovers are ignored
        let c = p(&["--no-sandbox", "heronite://launch/gog/1"]);
        assert_eq!(c.launch, Some(req(Some("gog"), "1")));
    }

    #[test]
    fn open_client_forms() {
        assert_eq!(p(&["--open-client", "battlenet"]).open_client, Some(Client::BattleNet));
        assert_eq!(p(&["--open-client=ea"]).open_client, Some(Client::Ea));
        let cli = p(&["--open-client", "rockstar", "--console"]);
        assert_eq!((cli.open_client, cli.console), (Some(Client::Rockstar), true));
        // It never shows the window, whatever the setting says.
        assert!(cli.hide_window(false));
        for bad in [&["--open-client"][..], &["--open-client", "steam"], &["--open-client", "--console"], &["--open-client="]] {
            let cli = p(bad);
            assert_eq!(cli.open_client, None, "{bad:?}");
            assert_eq!(cli.errors.len(), 1, "{bad:?}");
        }
        assert!(p(&["--open-client", "--console"]).console, "the next flag is not eaten");
    }
}
