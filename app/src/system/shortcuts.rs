use std::path::{Path, PathBuf};

use heronite_data::cover_family::CoverFamily;
use heronite_data::game_config::load_global;
use heronite_data::steam_roots::{kind_of_root, SteamKind, FLATPAK_STEAM_ID};
use heronite_data::{art, AppPaths, ArtContext, CollectionGame, DataPaths, Library};
use heronite_i18n::tr;
use heronite_launch::procs::SystemProcs;
use heronite_launch::settings::GlobalSettings;
use heronite_launch::steam::SteamLocator;
use heronite_launch::{Probe, SystemProbe};
use heronite_platform::flatpak_app;
use heronite_shortcuts::menu::{self, Roots};
use heronite_shortcuts::steam::{self, ArtFiles, ShortcutSpec};
use heronite_shortcuts::steam_client::{debugger_addr_for, SteamClient};
use heronite_shortcuts::steam_running::{self, UrlHandler};
use heronite_shortcuts::GameId;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    pub error: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub messages: Vec<Message>,
}

impl Outcome {
    fn ok(&mut self, text: impl Into<String>) {
        self.messages.push(Message { text: text.into(), error: false });
    }

    fn err(&mut self, text: impl Into<String>) {
        self.messages.push(Message { text: text.into(), error: true });
    }

    /// All messages as one toast (`error` when any failed).
    pub fn summary(&self) -> Option<Message> {
        if self.messages.is_empty() {
            return None;
        }
        Some(Message {
            text: self.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>().join("\n"),
            error: self.messages.iter().any(|m| m.error),
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AutoSettings {
    pub desktop: bool,
    pub menu: bool,
    pub steam: bool,
}

impl AutoSettings {
    pub fn load(data_paths: &DataPaths) -> Self {
        let g = load_global(data_paths, &home());
        let flag = |k: &str| g.get(k).and_then(Value::as_bool).unwrap_or(false);
        Self { desktop: flag("addDesktopShortcuts"), menu: flag("addStartMenuShortcuts"), steam: flag("addSteamShortcuts") }
    }

    pub fn any(self) -> bool {
        self.desktop || self.menu || self.steam
    }
}

fn home() -> String {
    dirs::home_dir().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The Steam that "Add to Steam" works on.
struct SteamTarget {
    locator: SteamLocator,
    /// The folder with Steam's users: `HERONITE_STEAM_DIR`, else the one among the Steam folders found ([`users_root`]).
    dir: PathBuf,
    /// `HERONITE_STEAM_DIR` names the folder: a test's or a fixture's, which the Steam that runs on this machine says nothing about.
    redirected: bool,
}

impl SteamTarget {
    fn find(data_paths: &DataPaths) -> Self {
        let locator = SteamLocator::detect(&GlobalSettings::load(data_paths), &SystemProbe);
        match crate::env::value("HERONITE_STEAM_DIR") {
            Some(dir) => Self { locator, dir: PathBuf::from(dir), redirected: true },
            None => Self { dir: users_root(&locator), locator, redirected: false },
        }
    }

    fn running(&self) -> bool {
        let same_root = |a: &Path, b: &Path| {
            let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            canon(a) == canon(b)
        };
        let other_running =
            cfg!(not(windows)) && !self.redirected && SystemProbe.running_steam_root().is_some_and(|root| !same_root(&root, &self.dir));
        let seen = cfg!(not(windows)) && !self.redirected && !other_running && self.locator.client_running(&SystemProcs);
        seen || steam::is_steam_running(&self.dir)
            || (!self.redirected && heronite_platform::flatpak::active() && self.client().is_available())
    }

    /// The running Steam's debugger ([`steam_client_for`]).
    fn client(&self) -> SteamClient {
        steam_client_for(&self.locator).0
    }

    fn is_flatpak(&self) -> bool {
        kind_of_root(&self.dir) == SteamKind::Flatpak
    }

    /// Whether this Steam starts Heronite: a Flatpak's only with a permission it does not have by itself.
    fn starts_heronite(&self) -> bool {
        !self.is_flatpak() || flatpak_app::permissions(FLATPAK_STEAM_ID).is_none_or(|p| p.talks_to("org.freedesktop.Flatpak"))
    }
}

/// What lets Steam's Flatpak start a program of the system.
const FLATPAK_STEAM_PERMISSION: &str = "flatpak override --user --talk-name=org.freedesktop.Flatpak com.valvesoftware.Steam";

/// Where Steam keeps its users among the folders of `locator`: the folder in use when it has `userdata`, else the first install that has one (the Flatpak's or the Snap's beside an empty `~/.steam/steam`), else what `steam::steam_root` makes of the folder in use.
fn users_root(locator: &SteamLocator) -> PathBuf {
    let has_users = |root: &PathBuf| root.join("userdata").is_dir();
    if has_users(&locator.steam_path) {
        return locator.steam_path.clone();
    }
    locator.installs().into_iter().find(has_users).unwrap_or_else(|| steam::steam_root(locator.steam_path.clone()))
}

/// The executable shortcuts (and the autostart entry) point at.
pub(crate) fn own_exe() -> PathBuf {
    // In an AppImage the executable lives in a mount that is gone after the app quits; the AppImage file itself is what shortcuts must start.
    if let Some(appimage) = super::own_exe::own_appimage() {
        return appimage;
    }
    // A Flatpak's executable is only inside its sandbox: the host starts it through the launcher Flatpak exports.
    if let Some(launcher) = heronite_platform::flatpak::launcher() {
        return launcher;
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("heronite-rs"));
    // Scoop deletes old version folders: its `current` junction follows every update.
    #[cfg(windows)]
    if let Some(current) = heronite_platform::scoop::current(&exe) {
        return current;
    }
    // A replaced binary shows up as ".../heronite-rs (deleted)".
    let s = exe.to_string_lossy();
    let exe = PathBuf::from(s.strip_suffix(" (deleted)").unwrap_or(&s).to_string());
    nix_exe(&exe, std::env::var_os("PATH").as_deref()).unwrap_or(exe)
}

fn nix_exe(exe: &Path, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    if heronite_update::Package::detect(exe) != Some(heronite_update::Package::Nix) {
        return None;
    }
    // Links are kept as they are.
    let on_path = path
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute() && !dir.starts_with("/nix/store"))
        .map(|dir| dir.join("heronite-rs"))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| heronite_platform::fs::is_executable(p, &m))
                && std::fs::canonicalize(p)
                    .ok()
                    .is_some_and(|r| heronite_update::Package::detect(&r) == Some(heronite_update::Package::Nix))
        });
    if on_path.is_some() {
        return on_path;
    }
    let wrapper = exe.with_file_name("heronite-rs");
    (exe.file_name()? == ".heronite-rs-wrapped" && wrapper.is_file()).then_some(wrapper)
}

fn find_game(data_paths: &DataPaths, runner: &str, app_name: &str) -> Result<(Library, std::sync::Arc<CollectionGame>), String> {
    let lib = Library::load(data_paths).map_err(|e| tr!("Could not read the library: {error}", error = format!("{e:#}")))?;
    let game = lib
        .games
        .iter()
        .find(|g| g.app_name == app_name && (runner.is_empty() || g.runner == runner))
        .cloned()
        .ok_or_else(|| tr!("Game {name} was not found in the library", name = app_name))?;
    Ok((lib, game))
}

fn is_dlc(game: &CollectionGame) -> bool {
    game.game.install.is_dlc == Some(true)
}

fn game_id(game: &CollectionGame) -> GameId {
    GameId { runner: game.runner.clone(), app_name: game.app_name.clone(), title: game.title.clone() }
}

pub(crate) fn image_opts(data_paths: &DataPaths) -> heronite_images::Opts {
    heronite_images::Opts {
        // A cover may be a video (an animated one).
        video_still: Some(heronite_media::stills::video_still),
        ..heronite_images::Opts::new(data_paths.images_cache_dir(), Some(AppPaths::for_data(data_paths).thumbs_dir()))
    }
}

/// Writes the first loadable image of `chain` as a `w`x`h` file (`cover` crop).
pub(crate) fn render(
    chain: &[heronite_data::ImageRef],
    w: u32,
    h: u32,
    dest: &Path,
    png: bool,
    opts: &heronite_images::Opts,
) -> Option<PathBuf> {
    let chain = crate::images::to_chain(chain);
    if chain.is_empty() {
        return None;
    }
    let decoded = match heronite_images::load_cover(&chain, w, h, opts) {
        Ok(d) => d,
        Err(e) => {
            log::warn!("shortcut artwork {}: {e}", dest.display());
            return None;
        }
    };
    let (width, height) = (decoded.width, decoded.height);
    let mut buf = decoded.bgra;
    heronite_images::fx::swap_rb(&mut buf);
    let img = image::RgbaImage::from_raw(width, height, buf)?;
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).ok()?;
    }
    let tmp = dest.with_extension("tmp");
    let written = (|| -> Result<(), String> {
        let file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut file = std::io::BufWriter::new(file);
        if png {
            img.write_to(&mut file, image::ImageFormat::Png).map_err(|e| e.to_string())
        } else {
            let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 90).encode_image(&rgb).map_err(|e| e.to_string())
        }
    })();
    match written.and_then(|_| std::fs::rename(&tmp, dest).map_err(|e| e.to_string())) {
        Ok(()) => Some(dest.to_path_buf()),
        Err(e) => {
            log::warn!("writing {}: {e}", dest.display());
            let _ = std::fs::remove_file(&tmp);
            None
        }
    }
}

/// Icon for the `.desktop` files and Steam: Heroic's `icons/<appName>.(jpg|png)` when it exists, else a 256x256 PNG made from the cover and kept there.
pub fn icon_file(data_paths: &DataPaths, lib: &Library, game: &CollectionGame) -> Option<PathBuf> {
    let dir = data_paths.icons_dir();
    for ext in ["jpg", "png"] {
        let p = dir.join(format!("{}.{ext}", game.app_name));
        if p.exists() {
            return Some(p);
        }
    }
    let shots = (!lib.settings.screenshots.folder.is_empty()).then(|| PathBuf::from(&lib.settings.screenshots.folder));
    let ctx = ArtContext::new(data_paths, shots.as_deref());
    render(&art::card_cover(&ctx, game), 256, 256, &dir.join(format!("{}.png", game.app_name)), true, &image_opts(data_paths))
}

/// Grid artwork for Steam, generated into the app cache.
fn steam_art(data_paths: &DataPaths, lib: &Library, game: &CollectionGame) -> ArtFiles {
    let shots = (!lib.settings.screenshots.folder.is_empty()).then(|| PathBuf::from(&lib.settings.screenshots.folder));
    let ctx = ArtContext::new(data_paths, shots.as_deref());
    let opts = image_opts(data_paths);
    let dir = AppPaths::for_data(data_paths).cache.join("steam-art").join(format!("{}_{}", game.runner, game.app_name));
    let cover_chain = art::card_cover(&ctx, game);
    let stage_chain = art::stage_art(&ctx, game);
    // Steam's header is the wide cover family (the game's own wide cover, else the background, else the cover); its hero the background, else the cover.
    let header = art::family_cover(&ctx, game, CoverFamily::Wide).chain;
    let wide = if stage_chain.is_empty() { &cover_chain } else { &stage_chain };
    ArtFiles {
        cover: render(&cover_chain, 600, 900, &dir.join("cover.jpg"), false, &opts),
        header: render(&header, 920, 430, &dir.join("header.jpg"), false, &opts),
        hero: render(wide, 1920, 620, &dir.join("hero.jpg"), false, &opts),
        logo: None,
    }
}

/// Icon for the `.lnk` files, which take only `.ico`: `icons/<appName>.ico`, made once from [`icon_file`]'s picture (fitted into 256x256, the rest transparent).
#[cfg(windows)]
fn lnk_icon(data_paths: &DataPaths, lib: &Library, game: &CollectionGame) -> Option<PathBuf> {
    let ico = data_paths.icons_dir().join(format!("{}.ico", game.app_name));
    if ico.is_file() {
        return Some(ico);
    }
    let picture = icon_file(data_paths, lib, game)?;
    let made = (|| -> Result<(), String> {
        let img = image::open(&picture).map_err(|e| e.to_string())?;
        let fitted = img.resize(256, 256, image::imageops::FilterType::Lanczos3).to_rgba8();
        let mut square = image::RgbaImage::new(256, 256);
        let (x, y) = ((256 - fitted.width()) / 2, (256 - fitted.height()) / 2);
        image::imageops::overlay(&mut square, &fitted, x.into(), y.into());
        let mut png = Vec::new();
        square.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
        let bytes = heronite_shortcuts::ico::from_png(&png).ok_or("not an icon")?;
        heronite_data::temps::write_atomic(&ico, &bytes, None).map_err(|e| e.to_string())
    })();
    match made {
        Ok(()) => Some(ico),
        Err(e) => {
            log::warn!("shortcut icon {} from {}: {e}", ico.display(), picture.display());
            None
        }
    }
}

/// Whether the desktop and menu shortcuts with the title of `game` are
/// Heronite's to write and delete: the ones of a software tool are the
/// program's own.
pub fn manages_shortcuts(game: &CollectionGame) -> bool {
    !game.is_software()
}

/// Desktop and menu shortcuts (`addShortcuts` without Steam).
fn write_desktop(data_paths: &DataPaths, lib: &Library, game: &CollectionGame, desktop: bool, menu: bool, out: &mut Outcome) {
    let roots = Roots::detect();
    #[cfg(windows)]
    let icon = lnk_icon(data_paths, lib, game);
    #[cfg(not(windows))]
    let icon = icon_file(data_paths, lib, game);
    match menu::add(&roots, &game_id(game), &own_exe(), icon.as_deref(), desktop, menu) {
        Ok(w) => match (w.desktop.is_some(), w.menu.is_some()) {
            (true, true) => out.ok(tr!("Shortcuts were created on Desktop and Start Menu")),
            (true, false) => out.ok(tr!("Shortcuts were created on Desktop")),
            (false, true) => out.ok(tr!("Shortcuts were created on Start Menu")),
            (false, false) => {}
        },
        Err(e) => out.err(tr!("Could not create the shortcuts for {title}: {error}", title = game.title, error = format!("{e:#}"))),
    }
}

/// Context-menu "Add shortcuts": Desktop and application menu, whatever the automatic settings say (Heroic's `fromMenu`).
pub fn add_shortcuts(data_paths: &DataPaths, runner: &str, app_name: &str) -> Outcome {
    let mut out = Outcome::default();
    match find_game(data_paths, runner, app_name) {
        Ok((lib, game)) => {
            if !is_dlc(&game) && manages_shortcuts(&game) {
                write_desktop(data_paths, &lib, &game, true, true, &mut out);
            }
        }
        Err(e) => out.err(e),
    }
    out
}

/// Context-menu "Remove shortcuts".
pub fn remove_shortcuts(data_paths: &DataPaths, runner: &str, app_name: &str) -> Outcome {
    remove_in(&Roots::detect(), data_paths, runner, app_name)
}

fn remove_in(roots: &Roots, data_paths: &DataPaths, runner: &str, app_name: &str) -> Outcome {
    let mut out = Outcome::default();
    match find_game(data_paths, runner, app_name) {
        Ok((_, game)) if !manages_shortcuts(&game) => {}
        Ok((_, game)) => match menu::remove(roots, &game.title) {
            Ok(_) => out.ok(tr!("Shortcuts were removed from Desktop and Start Menu")),
            Err(e) => out.err(tr!("Could not remove the shortcuts of {title}: {error}", title = game.title, error = format!("{e:#}"))),
        },
        Err(e) => out.err(e),
    }
    out
}

/// `shortcutsExists`: for the menu label.
pub fn shortcuts_exist(data_paths: &DataPaths, runner: &str, app_name: &str) -> bool {
    find_game(data_paths, runner, app_name).is_ok_and(|(_, g)| manages_shortcuts(&g) && menu::exists(&Roots::detect(), &g.title))
}

fn last_play_secs(game: &CollectionGame) -> Option<u32> {
    let ts = game.last_played.as_deref()?;
    chrono::DateTime::parse_from_rfc3339(ts).ok().map(|d| d.timestamp().clamp(0, u32::MAX as i64) as u32)
}

/// `flatpak`: for a Steam in a Flatpak, whose sandbox does not have Heronite.
fn steam_spec(game: &CollectionGame, icon: Option<&Path>, flatpak: bool) -> ShortcutSpec {
    let options = format!("--no-gui \"{}\"", heronite_shortcuts::launch_url(crate::system::cli::SCHEME, &game.runner, &game.app_name));
    let (exe, start_dir, launch_options) = steam_command(&own_exe(), options, flatpak.then(home));
    ShortcutSpec {
        exe: format!("\"{exe}\""),
        start_dir: format!("\"{start_dir}\""),
        launch_options,
        icon: icon.map(|p| p.to_string_lossy().into_owned()),
        last_play_time: last_play_secs(game),
    }
}

/// The program, its folder and its arguments a Steam shortcut starts Heronite (`exe`) with. In a Flatpak's sandbox (`sandbox_home`: the user's home, a folder both sides have) that is the sandbox's own `flatpak-spawn`, which asks for `exe` on the system.
fn steam_command(exe: &Path, options: String, sandbox_home: Option<String>) -> (String, String, String) {
    match sandbox_home {
        Some(home) => ("/usr/bin/flatpak-spawn".into(), home, format!("--host \"{}\" {options}", exe.display())),
        None => (exe.display().to_string(), exe.parent().unwrap_or(Path::new("")).display().to_string(), options),
    }
}

/// The running Steam's debugger, and what told its address (for the log): `HERONITE_STEAM_CEF` (`host:port`, tests against a fake), else Steam's own address, looked for in the folders of `locator` too (a Flatpak's Steam, or Heronite in a Flatpak, where Steam's processes are not seen).
pub fn steam_client_for(locator: &SteamLocator) -> (SteamClient, String) {
    let (addr, told_by) = match crate::env::value("HERONITE_STEAM_CEF") {
        Some(addr) => (addr, "HERONITE_STEAM_CEF".to_string()),
        None => debugger_addr_for(&locator.installs(), &locator.home),
    };
    (SteamClient::new(addr), told_by)
}

/// Where `.desktop` wrappers for the `steam://addnonsteamgame` fallback live (Linux).
fn wrapper_dir() -> PathBuf {
    Roots::detect().applications.join(steam::WRAPPER_DIR)
}

/// The `steam` command: `HERONITE_STEAM_BIN` (tests), `steam` on the PATH.
fn url_handler() -> UrlHandler {
    UrlHandler::new(crate::env::value("HERONITE_STEAM_BIN").unwrap_or_else(|| "steam".into()), wrapper_dir())
}

fn steam_running() -> &'static str {
    tr!("Steam is running. Close Steam and try again, or restart Steam once to let Heronite manage shortcuts while Steam is running.")
}

/// `done`, or what is still missing for the shortcut of `title` to start.
fn added(out: &mut Outcome, target: &SteamTarget, done: String, title: &str) {
    if target.starts_heronite() {
        return out.ok(done);
    }
    // The message goes away: the log keeps the command.
    log::warn!("Steam's Flatpak cannot start the shortcut of {title} until: {FLATPAK_STEAM_PERMISSION}");
    out.err(tr!(
        "{title} was added to Steam, but Steam is a Flatpak and is not allowed to start Heronite. To let Steam start programs outside its sandbox, run this and restart Steam: {command}",
        title,
        command = FLATPAK_STEAM_PERMISSION
    ));
}

/// "Add to Steam".
pub fn add_to_steam(data_paths: &DataPaths, runner: &str, app_name: &str) -> Outcome {
    let mut out = Outcome::default();
    let (lib, game) = match find_game(data_paths, runner, app_name) {
        Ok(v) => v,
        Err(e) => {
            out.err(e);
            return out;
        }
    };
    if is_dlc(&game) {
        return out;
    }
    let target = SteamTarget::find(data_paths);
    let steam_dir = target.dir.clone();
    let running = target.running();
    let client = target.client();
    let live = running && client.is_available();
    if running && !live {
        steam::enable_client_api_on_next_start(&steam_dir);
        if steam::is_added(&steam_dir, &game_id(&game)) {
            added(&mut out, &target, tr!("{title} was successfully added to Steam.", title = game.title), &game.title);
            return out;
        }
    }
    let icon = icon_file(data_paths, &lib, &game);
    let art = steam_art(data_paths, &lib, &game);
    let spec = steam_spec(&game, icon.as_deref(), target.is_flatpak());
    if live {
        match steam_running::add_with_client(&client, &steam_dir, &game_id(&game), &spec, &art) {
            Ok(_) => added(&mut out, &target, tr!("{title} was successfully added to Steam.", title = game.title), &game.title),
            Err(e) => out.err(tr!("Adding {title} to Steam failed with:\n{error}", title = game.title, error = format!("{e:#}"))),
        }
        return out;
    }
    // Windows' Steam has no `.desktop` wrapper to add, and `steam` may be another than the Flatpak: the next Steam start opens the debugging interface (asked for above).
    if running && (cfg!(windows) || target.is_flatpak()) {
        out.err(steam_running());
        return out;
    }
    if running {
        match steam_running::add_with_url_handler(&url_handler(), &steam_dir, &game_id(&game), &spec, &art) {
            Ok(_) => out.ok(tr!("{title} was successfully added to Steam.", title = game.title)),
            Err(e) => {
                log::error!("Failed to add {} to Steam via the url handler with: {e:#}", game.title);
                out.err(steam_running());
            }
        }
        return out;
    }
    match steam::add_game(&steam_dir, &game_id(&game), &spec, &art) {
        Ok(report) if report.errors.is_empty() => {
            let done = tr!(
                "{title} was successfully added to Steam. A restart of Steam is required for changes to take effect.",
                title = game.title
            );
            added(&mut out, &target, done, &game.title);
        }
        Ok(report) => {
            for e in &report.errors {
                log::error!("{e}");
            }
            out.ok(tr!(
                "{title} could not be added to all found Steam users. See logs for more info. A restart of Steam is required for changes to take effect.",
                title = game.title
            ));
        }
        Err(e) => out.err(tr!("Adding {title} to Steam failed with:\n{error}", title = game.title, error = format!("{e:#}"))),
    }
    out
}

/// "Remove from Steam": the file with Steam closed, the debugging interface with Steam running (the URL handler cannot remove).
pub fn remove_from_steam(data_paths: &DataPaths, runner: &str, app_name: &str) -> Outcome {
    let mut out = Outcome::default();
    let (_, game) = match find_game(data_paths, runner, app_name) {
        Ok(v) => v,
        Err(e) => {
            out.err(e);
            return out;
        }
    };
    let target = SteamTarget::find(data_paths);
    let steam_dir = target.dir.clone();
    if target.running() {
        let client = target.client();
        if !client.is_available() {
            steam::enable_client_api_on_next_start(&steam_dir);
            log::error!("Can't remove \"{}\" from Steam while Steam is running.", game.title);
            out.err(steam_running());
            return out;
        }
        match steam_running::remove_with_client(&client, &steam_dir, &game_id(&game), &wrapper_dir()) {
            Ok(true) => out.ok(tr!("{title} was successfully removed from Steam.", title = game.title)),
            Ok(false) => {}
            Err(e) => out.err(tr!("Removing {title} from Steam failed with:\n{error}", title = game.title, error = format!("{e:#}"))),
        }
        return out;
    }
    match steam::remove_game(&steam_dir, &game_id(&game)) {
        Ok(report) if report.errors.is_empty() => {
            if !report.users_done.is_empty() {
                out.ok(tr!(
                    "{title} was successfully removed from Steam. A restart of Steam is required for changes to take effect.",
                    title = game.title
                ));
            }
        }
        Ok(report) => {
            for e in &report.errors {
                log::error!("{e}");
            }
            out.err(tr!(
                "{title} could not be removed from all found Steam users. See logs for more info. A restart of Steam is required for changes to take effect.",
                title = game.title
            ));
        }
        Err(e) => out.err(tr!("Removing {title} from Steam failed with:\n{error}", title = game.title, error = format!("{e:#}"))),
    }
    out
}

/// `isAddedToSteam`: for the menu label.
pub fn is_added_to_steam(data_paths: &DataPaths, runner: &str, app_name: &str) -> bool {
    let Ok((_, game)) = find_game(data_paths, runner, app_name) else { return false };
    let target = SteamTarget::find(data_paths);
    let steam_dir = target.dir.clone();
    if target.running() {
        let client = target.client();
        if client.is_available() {
            match steam_running::is_added_with_client(&client, &game_id(&game)) {
                Ok(added) => return added,
                Err(e) => log::warn!("Failed to list Steam shortcuts with: {e:#}"),
            }
        }
    }
    steam::is_added(&steam_dir, &game_id(&game))
}

/// Heroic's `addShortcuts(game)` after a game was installed or added: the automatic settings decide what is created (Desktop, application menu, Steam).
pub fn on_game_added(data_paths: &DataPaths, runner: &str, app_name: &str) -> Outcome {
    let settings = AutoSettings::load(data_paths);
    let mut out = Outcome::default();
    if !settings.any() {
        return out;
    }
    // DLC and add-ons are not in the library: nothing to do, nothing to report.
    let (lib, game) = match find_game(data_paths, runner, app_name) {
        Ok(v) => v,
        Err(e) => {
            log::info!("no shortcuts: {e}");
            return out;
        }
    };
    if is_dlc(&game) {
        return out;
    }
    log::info!("adding shortcuts for {}", game.title);
    if settings.steam {
        out.messages.extend(add_to_steam(data_paths, runner, app_name).messages);
    }
    if settings.desktop || settings.menu {
        write_desktop(data_paths, &lib, &game, settings.desktop, settings.menu, &mut out);
    }
    out
}

/// [`on_game_added`] on a background thread; `done` runs on the UI thread with the outcome (usually: show `outcome.summary()` as a toast).
pub fn spawn_on_game_added<T: 'static>(
    cx: &mut gpui_kit::Context<T>,
    data_paths: &DataPaths,
    runner: &str,
    app_name: &str,
    done: impl FnOnce(&mut T, Outcome, &mut gpui_kit::Context<T>) + 'static,
) {
    let (data_paths, runner, app_name) = (data_paths.clone(), runner.to_string(), app_name.to_string());
    use gpui_kit::AppContext as _;
    cx.spawn(async move |this, cx| {
        let outcome = cx.background_spawn(async move { on_game_added(&data_paths, &runner, &app_name) }).await;
        if !outcome.messages.is_empty() {
            this.update(cx, |this, cx| done(this, outcome, cx)).ok();
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(unix)]
    fn nix_copy(root: &Path) -> PathBuf {
        let bin = root.join("store/bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in [".heronite-rs-wrapped", "heronite-rs"] {
            std::fs::write(bin.join(name), "").unwrap();
            heronite_platform::fs::make_executable(&bin.join(name)).unwrap();
        }
        let marker = root.join("store").join(heronite_update::Package::MARKER);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(marker, "nix\n").unwrap();
        bin.join(".heronite-rs-wrapped")
    }

    #[cfg(unix)]
    #[test]
    fn a_nix_copy_is_started_through_its_profile_link_else_its_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        let exe = nix_copy(dir.path());
        let dev = dir.path().join("cargo/bin");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(dev.join("heronite-rs"), "").unwrap();
        heronite_platform::fs::make_executable(&dev.join("heronite-rs")).unwrap();
        let profile = dir.path().join("profile/bin");
        std::fs::create_dir_all(&profile).unwrap();
        std::os::unix::fs::symlink(exe.with_file_name("heronite-rs"), profile.join("heronite-rs")).unwrap();
        let path = std::env::join_paths([&dev, &profile]).unwrap();
        assert_eq!(nix_exe(&exe, Some(&path)), Some(profile.join("heronite-rs")), "the link, not where it points");

        let dev_only = std::env::join_paths([&dev]).unwrap();
        assert_eq!(nix_exe(&exe, Some(&dev_only)), Some(exe.with_file_name("heronite-rs")));
        let empty = std::env::join_paths([dir.path().join("empty")]).unwrap();
        assert_eq!(nix_exe(&exe, Some(&empty)), Some(exe.with_file_name("heronite-rs")));
        assert_eq!(nix_exe(&exe, None), Some(exe.with_file_name("heronite-rs")));
    }

    fn locator(home: &Path, chosen: PathBuf) -> SteamLocator {
        let platform_roots = heronite_data::steam_roots::linux_candidates(home, None);
        SteamLocator { home: home.to_path_buf(), steam_path: chosen, system_roots: Vec::new(), platform_roots }
    }

    #[test]
    fn steam_s_users_are_found_in_the_flatpak_and_the_snap() {
        use heronite_data::steam_roots::{flatpak_steam_root, snap_steam_root};
        for sandboxed in [flatpak_steam_root, snap_steam_root] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let (decoy, real) = (home.join(".steam/steam"), sandboxed(home));
            fs::create_dir_all(&decoy).unwrap();
            fs::create_dir_all(real.join("config")).unwrap();
            fs::create_dir_all(real.join("userdata/4242/config")).unwrap();
            assert_eq!(users_root(&locator(home, decoy.clone())), real);
            assert_eq!(users_root(&locator(home, real.clone())), real);
            fs::create_dir_all(decoy.join("userdata/7/config")).unwrap();
            assert_eq!(users_root(&locator(home, decoy.clone())), decoy);
        }
    }

    #[test]
    fn a_flatpak_steam_starts_heronite_through_flatpak() {
        let options = || "--no-gui \"heronite://launch?appName=A&runner=gog\"".to_string();
        let exe = Path::new("/opt/heronite/heronite-rs");
        assert_eq!(steam_command(exe, options(), None), ("/opt/heronite/heronite-rs".into(), "/opt/heronite".into(), options()));
        let (program, folder, args) = steam_command(exe, options(), Some("/home/u".into()));
        assert_eq!((program.as_str(), folder.as_str()), ("/usr/bin/flatpak-spawn", "/home/u"));
        assert_eq!(args, "--host \"/opt/heronite/heronite-rs\" --no-gui \"heronite://launch?appName=A&runner=gog\"");
        let game = GameId { runner: "gog".into(), app_name: "A".into(), title: "A".into() };
        assert!(steam::matches_shortcut(&program, "", &args, &game), "found again, to remove it");
    }

    #[test]
    fn the_shortcuts_of_a_software_tool_are_the_programs_own() {
        use heronite_data::software::{sync_library, Launch, SoftwareFile};
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let roots = Roots { desktop: Some(dir.path().join("Desktop")), applications: dir.path().join("menu") };
        let mut tool = String::new();
        SoftwareFile::update(&paths, |f| {
            tool = f.add("Cursor", Launch { target: "cursor".into(), ..Default::default() });
            f.in_library = true;
        })
        .unwrap();
        sync_library(&paths, |_| None).unwrap();
        let (desktop, menu_file) = menu::shortcut_files(&roots, "Cursor");
        for file in [desktop.clone().unwrap(), menu_file.clone()] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "the program's").unwrap();
        }
        assert!(remove_in(&roots, &paths, "sideload", &tool).messages.is_empty());
        assert!(desktop.unwrap().exists() && menu_file.exists());
        assert!(add_shortcuts(&paths, "sideload", &tool).messages.is_empty());
        assert!(!shortcuts_exist(&paths, "sideload", &tool));
    }

    #[test]
    fn end_to_end_on_a_fixture_library() {
        let Some(fixture) = crate::env::value("HERONITE_FIXTURE_SYSTEM").map(PathBuf::from) else {
            eprintln!("HERONITE_FIXTURE_SYSTEM not set; skipping");
            return;
        };
        let work = tempfile::tempdir().unwrap();
        let heroic_dir = work.path().join("heroic");
        fn copy(from: &Path, to: &Path) {
            fs::create_dir_all(to).unwrap();
            for e in fs::read_dir(from).unwrap().flatten() {
                let (src, dst) = (e.path(), to.join(e.file_name()));
                if src.is_dir() {
                    copy(&src, &dst);
                } else {
                    fs::copy(&src, &dst).unwrap();
                }
            }
        }
        copy(&fixture, &heroic_dir);
        let data_paths = DataPaths::at(&heroic_dir);
        let steam = work.path().join("Steam");
        fs::create_dir_all(steam.join("userdata/4242/config")).unwrap();
        std::env::set_var("HERONITE_DESKTOP_DIR", work.path().join("Desktop"));
        std::env::set_var("HERONITE_APPLICATIONS_DIR", work.path().join("apps"));
        std::env::set_var("HERONITE_STEAM_DIR", &steam);
        std::env::set_var("XDG_CACHE_HOME", work.path().join("cache"));

        let lib = Library::load(&data_paths).unwrap();
        let game = lib.games.iter().find(|g| g.installed && g.runner == "sideload").expect("an installed game").clone();
        let (runner, app) = (game.runner.clone(), game.app_name.clone());

        let out = add_shortcuts(&data_paths, &runner, &app);
        assert_eq!(out.messages.len(), 1, "{out:?}");
        assert!(!out.messages[0].error, "{out:?}");
        assert!(shortcuts_exist(&data_paths, &runner, &app));
        let (desktop_file, file) = menu::shortcut_files(&Roots::detect(), &game.title);
        assert_eq!(file.parent(), Some(work.path().join("apps").as_path()));
        #[cfg(not(windows))]
        {
            let text = fs::read_to_string(&file).unwrap();
            assert!(text.contains(&format!("--launch {runner} ")), "{text}");
        }
        #[cfg(windows)]
        {
            use heronite_platform::shortcut;
            let link = shortcut::read(&file).unwrap();
            assert_eq!(link.target, own_exe());
            assert_eq!(shortcut::split_args(&link.arguments), ["--launch", runner.as_str(), app.as_str()]);
            assert_eq!(link.working_dir.as_deref(), own_exe().parent());
            assert_eq!(link.description, game.title);
            let (icon, _) = link.icon.unwrap();
            assert!(icon == own_exe() || (icon.extension() == Some("ico".as_ref()) && icon.is_file()), "{}", icon.display());
        }
        assert_eq!(desktop_file.unwrap(), work.path().join("Desktop").join(file.file_name().unwrap()));
        assert!(work.path().join("Desktop").join(file.file_name().unwrap()).exists());

        let out = add_to_steam(&data_paths, &runner, &app);
        assert!(out.messages.iter().all(|m| !m.error), "{out:?}");
        assert!(is_added_to_steam(&data_paths, &runner, &app));
        let vdf = fs::read(steam.join("userdata/4242/config/shortcuts.vdf")).unwrap();
        let vdf = String::from_utf8_lossy(&vdf);
        assert!(vdf.contains(&format!("heronite://launch?appName={app}&runner={runner}")));

        let out = remove_from_steam(&data_paths, &runner, &app);
        assert!(out.messages.iter().all(|m| !m.error), "{out:?}");
        assert!(!is_added_to_steam(&data_paths, &runner, &app));
        let out = remove_shortcuts(&data_paths, &runner, &app);
        assert!(!out.messages[0].error);
        assert!(!shortcuts_exist(&data_paths, &runner, &app));

        heronite_data::game_config::set_global_setting(&data_paths, "/home/u", "addStartMenuShortcuts", serde_json::json!(true)).unwrap();
        let out = on_game_added(&data_paths, &runner, &app);
        assert!(out.messages.iter().all(|m| !m.error), "{out:?}");
        assert!(file.exists());
        assert!(!work.path().join("Desktop").join(file.file_name().unwrap()).exists());
    }
}
