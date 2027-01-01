//! Stores whose own launcher can take the place of the tool Heronite manages
//! them with. The tool is the default; each store has its own choice.

use heronite_data::models::GameInfo;
use heronite_i18n::tr;

use crate::settings::GlobalSettings;
use crate::{epic_launcher, gog};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreLauncher {
    Epic,
    Galaxy,
}

impl StoreLauncher {
    /// The launcher of `runner`'s store, when it exists for this system.
    pub fn of(runner: &str) -> Option<Self> {
        match runner {
            "legendary" => Some(Self::Epic),
            "gog" => Some(Self::Galaxy),
            _ => None,
        }
        .filter(|launcher| launcher.supported())
    }

    /// GOG Galaxy has no Linux version yet.
    pub fn supported(self) -> bool {
        match self {
            Self::Epic => true,
            Self::Galaxy => cfg!(windows),
        }
    }

    /// A brand: not translated.
    pub fn name(self) -> &'static str {
        match self {
            Self::Epic => epic_launcher::NAME,
            Self::Galaxy => gog::GALAXY_NAME,
        }
    }

    /// The tool that manages the store's games otherwise.
    pub fn tool(self) -> &'static str {
        match self {
            Self::Epic => "Legendary",
            Self::Galaxy => "gogdl",
        }
    }

    fn store(self) -> &'static str {
        match self {
            Self::Epic => "Epic Games",
            Self::Galaxy => "GOG",
        }
    }

    /// The switch of `defaultSettings` that chooses it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Epic => epic_launcher::KEY,
            Self::Galaxy => gog::KEY_USE_GALAXY,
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
        }
    }

    /// Opens its own window to install `game`.
    pub fn install_uri(self, game: &GameInfo) -> String {
        match self {
            Self::Epic => epic_launcher::install_uri(game),
            Self::Galaxy => gog::galaxy_uri("installationscreen", &game.app_name),
        }
    }

    pub fn verify_uri(self, game: &GameInfo) -> String {
        match self {
            Self::Epic => epic_launcher::verify_uri(game),
            Self::Galaxy => self.manage_uri(game),
        }
    }

    /// Where the user updates, moves or removes `game`. Epic only has a link to the whole library.
    pub fn manage_uri(self, game: &GameInfo) -> String {
        match self {
            Self::Epic => epic_launcher::LIBRARY.into(),
            Self::Galaxy => gog::galaxy_uri("openGameView", &game.app_name),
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

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::{game_config, DataPaths};

    #[test]
    fn heronites_tools_are_the_default_and_each_store_keeps_its_own_choice() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let chosen = || [StoreLauncher::Epic, StoreLauncher::Galaxy].map(|l| l.selected(&GlobalSettings::load(&paths)));
        assert_eq!(chosen(), [false, false]);
        game_config::set_global_setting(&paths, "", StoreLauncher::Epic.key(), true.into()).unwrap();
        assert_eq!(chosen(), [true, false]);
        game_config::set_global_setting(&paths, "", StoreLauncher::Epic.key(), false.into()).unwrap();
        game_config::set_global_setting(&paths, "", StoreLauncher::Galaxy.key(), true.into()).unwrap();
        assert_eq!(chosen(), [false, cfg!(windows)], "GOG Galaxy is only for Windows");
        assert_eq!(StoreLauncher::of("gog").is_some(), cfg!(windows));
        assert_eq!(StoreLauncher::of("nile"), None);
    }

    #[test]
    fn galaxy_links_open_the_game_and_nothing_else() {
        let game = |id: &str| GameInfo { app_name: id.into(), runner: "gog".into(), ..Default::default() };
        let galaxy = StoreLauncher::Galaxy;
        assert_eq!(galaxy.install_uri(&game("1207658995")), "goggalaxy://installationscreen/1207658995");
        assert_eq!(galaxy.manage_uri(&game("1207658995")), "goggalaxy://openGameView/1207658995");
        assert_eq!(galaxy.manage_uri(&game("1/../x?y")), "goggalaxy://openGameView/1%2F..%2Fx%3Fy");
    }
}
