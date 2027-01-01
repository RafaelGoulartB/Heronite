//! Stores whose own launcher can take the place of the tool Heronite manages
//! them with. The tool is the default; each store has its own choice.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use heronite_data::models::GameInfo;
use heronite_i18n::tr;

use crate::plan::LaunchOptions;
use crate::settings::{GameSettings, GlobalSettings};
use crate::{amazon_games, epic_launcher, gog, itch_launcher};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreLauncher {
    Epic,
    Galaxy,
    Amazon,
    Itch,
}

impl StoreLauncher {
    pub const ALL: [Self; 4] = [Self::Epic, Self::Galaxy, Self::Amazon, Self::Itch];

    /// The launcher of `runner`'s store, when it exists for this system.
    pub fn of(runner: &str) -> Option<Self> {
        Self::of_store(runner).filter(|launcher| launcher.supported())
    }

    /// [`of`](Self::of) on any system (screenshots).
    pub fn of_store(runner: &str) -> Option<Self> {
        match runner {
            "legendary" => Some(Self::Epic),
            "gog" => Some(Self::Galaxy),
            "nile" => Some(Self::Amazon),
            "itch" => Some(Self::Itch),
            _ => None,
        }
    }

    /// GOG Galaxy has no Linux version yet, and the Amazon Games app none at all.
    pub fn supported(self) -> bool {
        match self {
            Self::Epic | Self::Itch => true,
            Self::Galaxy | Self::Amazon => cfg!(windows),
        }
    }

    /// A brand: not translated.
    pub fn name(self) -> &'static str {
        match self {
            Self::Epic => epic_launcher::NAME,
            Self::Galaxy => gog::GALAXY_NAME,
            Self::Amazon => amazon_games::NAME,
            Self::Itch => itch_launcher::NAME,
        }
    }

    /// The tool that manages the store's games otherwise.
    pub fn tool(self) -> &'static str {
        match self {
            Self::Epic => "Legendary",
            Self::Galaxy => "gogdl",
            Self::Amazon => "nile",
            Self::Itch => "butler",
        }
    }

    fn store(self) -> &'static str {
        match self {
            Self::Epic => "Epic Games",
            Self::Galaxy => "GOG",
            Self::Amazon => "Amazon Games",
            Self::Itch => "itch.io",
        }
    }

    /// The switch of `defaultSettings` that chooses it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Epic => epic_launcher::KEY,
            Self::Galaxy => gog::KEY_USE_GALAXY,
            Self::Amazon => amazon_games::KEY,
            Self::Itch => itch_launcher::KEY,
        }
    }

    pub fn selected(self, settings: &GlobalSettings) -> bool {
        self.supported() && settings.flag(self.key())
    }

    /// Whether it is installed here. Call it off the UI thread.
    pub fn available(self) -> bool {
        match self {
            Self::Epic => epic_launcher::available(),
            Self::Galaxy => gog::galaxy_installed(),
            Self::Amazon => amazon_games::program().is_some(),
            Self::Itch => itch_launcher::available(),
        }
    }

    /// Opens one of its links. The Amazon Games app may take a while: call it off the UI thread.
    pub fn open(self, uri: &str) -> std::io::Result<()> {
        match self {
            Self::Amazon => amazon_games::open(uri),
            _ => heronite_platform::shell::open(uri),
        }
    }

    /// Opens its own window to install `game` (itch.io: the file `upload` of it).
    pub fn install_uri(self, game: &GameInfo, upload: Option<i64>) -> String {
        match self {
            Self::Epic => epic_launcher::install_uri(game),
            Self::Galaxy => gog::galaxy_uri("installationscreen", &game.app_name),
            Self::Amazon => amazon_games::install_uri(game),
            Self::Itch => itch_launcher::install_uri(game, upload),
        }
    }

    pub fn verify_uri(self, game: &GameInfo) -> String {
        match self {
            Self::Epic => epic_launcher::verify_uri(game),
            _ => self.manage_uri(game),
        }
    }

    /// Where the user updates, moves or removes `game`. Epic only has a link to the whole library,
    /// and Amazon none.
    pub fn manage_uri(self, game: &GameInfo) -> String {
        match self {
            Self::Epic => epic_launcher::LIBRARY.into(),
            Self::Galaxy => gog::galaxy_uri("openGameView", &game.app_name),
            Self::Amazon => amazon_games::APP.into(),
            Self::Itch => itch_launcher::manage_uri(game),
        }
    }

    pub fn missing(self) -> String {
        tr!("{launcher} is not installed on this computer. Install it to use it here.", launcher = self.name())
    }

    /// [`missing`](Self::missing) for who chose it and removed it later.
    pub fn missing_or_choose(self) -> String {
        tr!(
            "Install {launcher}, or choose {tool} in Stores and apps → {store}.",
            launcher = self.name(),
            tool = self.tool(),
            store = self.store()
        )
    }
}

/// When a launcher's database last changed, with the part its journal still holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stamp([Option<(SystemTime, u64)>; 2]);

impl Stamp {
    pub fn of(db: &Path) -> Self {
        let wal = PathBuf::from(format!("{}-wal", db.display()));
        Self([db, &wal].map(|f| f.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len())))))
    }
}

/// A program or arguments are set for the game: the store's launcher takes neither.
pub(crate) fn own_start(settings: &GameSettings, opts: &LaunchOptions) -> bool {
    opts.alt_exe.as_deref().is_some_and(|e| !e.is_empty())
        || !settings.target_exe.is_empty()
        || !settings.launcher_args.trim().is_empty()
        || !opts.extra_args.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::{game_config, DataPaths};

    #[test]
    fn heronites_tools_are_the_default_and_each_store_keeps_its_own_choice() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let chosen = || -> Vec<_> {
            let settings = GlobalSettings::load(&paths);
            StoreLauncher::ALL.into_iter().filter(|l| l.selected(&settings)).collect()
        };
        assert_eq!(chosen(), []);
        for launcher in StoreLauncher::ALL {
            game_config::set_global_setting(&paths, "", launcher.key(), true.into()).unwrap();
            let expected = if launcher.supported() { vec![launcher] } else { Vec::new() };
            assert_eq!(chosen(), expected, "GOG Galaxy and the Amazon Games app are only for Windows");
            game_config::set_global_setting(&paths, "", launcher.key(), false.into()).unwrap();
        }
        assert_eq!(StoreLauncher::of("gog").is_some(), cfg!(windows));
        assert_eq!(StoreLauncher::of("nile").is_some(), cfg!(windows));
        assert_eq!(StoreLauncher::of("itch"), Some(StoreLauncher::Itch));
        assert_eq!(StoreLauncher::of("sideload"), None);
    }

    #[test]
    fn galaxy_links_open_the_game_and_nothing_else() {
        let game = |id: &str| GameInfo { app_name: id.into(), runner: "gog".into(), ..Default::default() };
        let galaxy = StoreLauncher::Galaxy;
        assert_eq!(galaxy.install_uri(&game("1207658995"), None), "goggalaxy://installationscreen/1207658995");
        assert_eq!(galaxy.manage_uri(&game("1207658995")), "goggalaxy://openGameView/1207658995");
        assert_eq!(galaxy.manage_uri(&game("1/../x?y")), "goggalaxy://openGameView/1%2F..%2Fx%3Fy");
    }
}
