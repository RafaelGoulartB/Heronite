//! The parts of the app each system has.

use std::sync::OnceLock;

/// A part of the app that not every system has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Feature {
    Wine,
    EpicStore,
    GogStore,
    AmazonStore,
    ItchStore,
    /// Battle.net, the EA app, Ubisoft Connect and the Rockstar Games
    /// Launcher (under Wine on Linux, as they are on Windows).
    StoreClients,
    /// Games of the other launchers: Heroic, Lutris, Bottles and Faugus on
    /// Linux, Heroic and Playnite on Windows, Playnite backups on both.
    LauncherImports,
    /// Copying an existing Heroic setup in at the first start
    /// (`heronite_data::migrate`): `~/.config/heroic` on Linux,
    /// `%APPDATA%\heroic` on Windows.
    HeroicMigration,
    Emulation,
    /// Save backups through Ludusavi: after play, by hand and restoring
    /// them (into Wine prefixes on Linux).
    SaveBackups,
    Overlay,
    /// Keeping and saving the last seconds of a game (Linux's replay buffer).
    Replay,
    /// Steam's per-game settings: the launch options line and, on Linux,
    /// the compatibility tool (Proton) forced for a game.
    SteamGameSettings,
    /// Running games in a sandbox (bubblewrap).
    Sandbox,
    LaunchExtras,
    /// What Linux's launch wraps a game in: wrapper commands, GameMode,
    /// MangoHud, gamescope, the Steam runtime, and the Performance and GPU
    /// settings built on them.
    Wrappers,
    /// Settings → Storage: what games, Wine prefixes, Proton builds and
    /// caches take on disk, and cleaning them up (on Windows: games, store
    /// tools, caches and old downloads).
    Storage,
    Tray,
    SelfUpdate,
    Autostart,
    /// Shortcuts of games: on the Desktop and in the menu of programs
    /// (`.desktop` files, `.lnk` files in the Start menu on Windows), and in
    /// Steam as non-Steam games.
    DesktopShortcuts,
    Capture,
    /// The Microsoft Store and PC Game Pass games the Xbox app installs
    /// (Windows' own packages): its page and the games it brings in.
    XboxStore,
    Mods,
}

impl Feature {
    pub const ALL: [Feature; 24] = [
        Feature::Wine,
        Feature::EpicStore,
        Feature::GogStore,
        Feature::AmazonStore,
        Feature::ItchStore,
        Feature::StoreClients,
        Feature::LauncherImports,
        Feature::HeroicMigration,
        Feature::Emulation,
        Feature::SaveBackups,
        Feature::Overlay,
        Feature::Replay,
        Feature::SteamGameSettings,
        Feature::Sandbox,
        Feature::LaunchExtras,
        Feature::Wrappers,
        Feature::Storage,
        Feature::Tray,
        Feature::SelfUpdate,
        Feature::Autostart,
        Feature::DesktopShortcuts,
        Feature::Capture,
        Feature::XboxStore,
        Feature::Mods,
    ];

    /// Its name in `HERONITE_FEATURES`.
    pub const fn name(self) -> &'static str {
        match self {
            Feature::Wine => "wine",
            Feature::EpicStore => "epic",
            Feature::GogStore => "gog",
            Feature::AmazonStore => "amazon",
            Feature::ItchStore => "itch",
            Feature::StoreClients => "store-clients",
            Feature::LauncherImports => "launcher-imports",
            Feature::HeroicMigration => "heroic-migration",
            Feature::Emulation => "emulation",
            Feature::SaveBackups => "save-backups",
            Feature::Overlay => "overlay",
            Feature::Replay => "replay",
            Feature::SteamGameSettings => "steam-game-settings",
            Feature::Sandbox => "sandbox",
            Feature::LaunchExtras => "launch-extras",
            Feature::Wrappers => "wrappers",
            Feature::Storage => "storage",
            Feature::Tray => "tray",
            Feature::SelfUpdate => "self-update",
            Feature::Autostart => "autostart",
            Feature::DesktopShortcuts => "desktop-shortcuts",
            Feature::Capture => "capture",
            Feature::XboxStore => "xbox",
            Feature::Mods => "mods",
        }
    }
}

/// Whether this system has `feature` (in a debug build, after
/// `HERONITE_FEATURES`).
pub fn supported(feature: Feature) -> bool {
    if cfg!(debug_assertions) {
        if let Some(&(_, on)) = overrides().iter().find(|(f, _)| *f == feature) {
            return on;
        }
    }
    built_in(feature) && !(crate::flatpak::active() && off_in_flatpak(feature))
}

/// A named session can inherit sockets from another compositor. Without
/// a desktop name, keep the priority of the existing capture backends.
pub fn niri_session() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    if let Some(desktop) = std::env::var_os("XDG_CURRENT_DESKTOP").filter(|v| !v.is_empty()) {
        return desktop.to_string_lossy().split(':').any(|name| name.trim().eq_ignore_ascii_case("niri"));
    }
    let set = |key| std::env::var_os(key).is_some_and(|v| !v.is_empty());
    set("NIRI_SOCKET") && !set("HYPRLAND_INSTANCE_SIGNATURE") && !set("SWAYSOCK")
}

/// What the Flatpak's sandbox rules out: bubblewrap cannot make the
/// namespaces of a sandbox inside it, Flatpak installs the updates, and
/// nothing can be mounted over a game's folder (`fusermount3` needs to be
/// setuid, which a Flatpak never is), so mods cannot be applied.
const fn off_in_flatpak(feature: Feature) -> bool {
    matches!(feature, Feature::Sandbox | Feature::SelfUpdate | Feature::Mods)
}

/// Whether any of the stores Heronite signs in to is on: what they share
/// (the Downloads page, Settings → Downloads, the download queue) shows then.
pub fn any_store() -> bool {
    [Feature::EpicStore, Feature::GogStore, Feature::AmazonStore, Feature::ItchStore].into_iter().any(supported)
}

const fn built_in(feature: Feature) -> bool {
    if cfg!(target_os = "linux") {
        // Packages of the Microsoft Store exist on Windows only.
        return !matches!(feature, Feature::XboxStore | Feature::HeroicMigration);
    }
    match feature {
        // Ported to Windows.
        Feature::Autostart
        | Feature::Tray
        | Feature::Emulation
        | Feature::SelfUpdate
        | Feature::DesktopShortcuts
        | Feature::SaveBackups
        | Feature::Capture
        | Feature::EpicStore
        | Feature::GogStore
        | Feature::AmazonStore
        | Feature::ItchStore
        | Feature::Storage
        | Feature::LaunchExtras
        | Feature::StoreClients
        | Feature::LauncherImports
        | Feature::SteamGameSettings
        | Feature::XboxStore => true,
        Feature::Overlay => cfg!(windows),
        // Mods on Windows wait until mod archives open without 7-Zip or
        // bsdtar on the PATH, and the game folder is put back reliably.
        Feature::Mods | Feature::Wine | Feature::HeroicMigration | Feature::Replay | Feature::Sandbox | Feature::Wrappers => false,
    }
}

fn overrides() -> &'static [(Feature, bool)] {
    static OVERRIDES: OnceLock<Vec<(Feature, bool)>> = OnceLock::new();
    OVERRIDES.get_or_init(|| {
        let Some(value) = std::env::var("HERONITE_FEATURES").ok().filter(|v| !v.trim().is_empty()) else { return Vec::new() };
        let (list, unknown) = parse_overrides(&value);
        // Read before the logger may start: on the console of the debug build.
        for name in unknown {
            eprintln!("HERONITE_FEATURES: no feature is called {name:?}");
        }
        for (feature, on) in &list {
            eprintln!("HERONITE_FEATURES: {} is {}", feature.name(), if *on { "on" } else { "off" });
        }
        list
    })
}

fn parse_overrides(value: &str) -> (Vec<(Feature, bool)>, Vec<String>) {
    let (mut list, mut unknown) = (Vec::new(), Vec::new());
    for item in value.split([',', ' ']).map(str::trim).filter(|s| !s.is_empty()) {
        let (on, name) = match item.strip_prefix('-') {
            Some(name) => (false, name),
            None => (true, item.strip_prefix('+').unwrap_or(item)),
        };
        match Feature::ALL.into_iter().find(|f| f.name().eq_ignore_ascii_case(name)) {
            Some(feature) => {
                list.retain(|(f, _)| *f != feature);
                list.push((feature, on));
            }
            None => unknown.push(name.to_string()),
        }
    }
    (list, unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_name_features_on_and_off() {
        let (list, unknown) = parse_overrides("+epic, -capture gog,,+EPIC, nope");
        assert_eq!(list, [(Feature::Capture, false), (Feature::GogStore, true), (Feature::EpicStore, true)]);
        assert_eq!(unknown, ["nope"]);
        assert_eq!(parse_overrides("-epic,+epic").0, [(Feature::EpicStore, true)], "the last one wins");
        assert!(parse_overrides("").0.is_empty());
        assert_eq!(parse_overrides("+overlay,-replay").0, [(Feature::Overlay, true), (Feature::Replay, false)]);
        assert_eq!(parse_overrides("-overlay,+replay").0, [(Feature::Overlay, false), (Feature::Replay, true)]);
    }

    #[test]
    fn every_feature_has_its_own_name() {
        let mut names: Vec<&str> = Feature::ALL.iter().map(|f| f.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Feature::ALL.len());
    }
}
