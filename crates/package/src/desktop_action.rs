//! Desktop actions address UI controls, never shell commands or file paths.
//! XML and the extension broker use the same parser. Keep discovery and
//! validation tied to the enums used by the native interface.
use heronite_data::collection::{InstallFilter, SortMode};
use heronite_data::organize::GroupBy;

use crate::ui_parts::Route;

/// The canonical names accepted by the Settings page. Aliases for debug
/// navigation are intentionally not part of the authoring API.
pub const SETTINGS: &[&str] = &[
    "general",
    "appearance",
    "quick-launcher",
    "console-mode",
    "controls",
    "extensions",
    "library",
    "metadata",
    "achievements",
    "launchers",
    "integrations",
    "defaults",
    "downloads",
    "mods",
    "overlay",
    "screenshots",
    "replay",
    "mangohud",
    "storage",
    "backups",
    "saves",
    "cloud",
    "advanced",
    "hooks",
    "logs",
    "about",
];

macro_rules! actions {
    ($($name:ident = $id:literal $(=> $label:literal)?;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum DesktopAction {
            $( $name, )*
            Navigate(Route),
            Settings(&'static str),
            Sort(SortMode),
            Group(GroupBy),
            InstallFilter(InstallFilter),
        }

        impl DesktopAction {
            /// Only user-initiated library workflows can be delegated. Each is
            /// displayed in the installer and can be restored independently.
            pub const REPLACEABLE: &'static [(&'static str, &'static str)] = &[$($(($id, $label),)?)*];

            pub fn workflow(self) -> Option<(&'static str, &'static str)> {
                match self {
                    $($(Self::$name => Some(($id, $label)),)?)*
                    _ => None,
                }
            }

            pub fn parse(id: &str) -> Option<Self> {
                Some(match id {
                    $( $id => Self::$name, )*
                    _ => match id.split_once('.')? {
                        ("nav", name) => Self::Navigate(Route::parse(name)?),
                        ("settings", name) => Self::Settings(SETTINGS.iter().copied().find(|s| *s == name)?),
                        ("sort", name) => Self::Sort(SortMode::parse(name)?),
                        ("group", name) => Self::Group(GroupBy::parse(name)?),
                        ("filter", name) => Self::InstallFilter(InstallFilter::parse(name)?),
                        _ => return None,
                    }
                })
            }

            pub fn ids() -> Vec<String> {
                let mut ids = vec![$($id.to_owned(),)*];
                ids.extend(Route::ALL.iter().map(|r| format!("nav.{}", r.id())));
                ids.extend(SETTINGS.iter().map(|s| format!("settings.{s}")));
                ids.extend(SortMode::ALL.map(|s| format!("sort.{}", s.as_str())));
                ids.extend(GroupBy::ALL.map(|g| format!("group.{}", g.as_str())));
                ids.extend(["all", "installed", "uninstalled"].map(|s| format!("filter.{s}")));
                ids
            }
        }
    };
}

actions! {
    Palette = "app.palette";
    Shortcuts = "app.shortcuts";
    Themes = "addons.themes";
    Extensions = "addons.extensions";
    AddGame = "library.add" => "Add game";
    ScanFolder = "library.scanFolder" => "Add from folder";
    Categories = "library.categories" => "Categories";
    Statuses = "library.statuses" => "Status";
    Fields = "library.fields" => "Library fields";
    Search = "library.search";
    ClearSearch = "library.clearSearch";
    Grid = "view.grid";
    List = "view.list";
    Focus = "view.focus";
    Rows = "view.rows";
    Covers = "view.covers";
    ToggleDetails = "view.toggleDetails";
    Reverse = "sort.reverse";
    Favourites = "filter.favourites";
    Updates = "filter.updates";
    Offline = "filter.offline";
    Reset = "filter.reset";
    GameActions = "game.actions";
    GameSettings = "game.settings";
    GameMetadata = "game.metadata";
    GameCovers = "game.covers";
}

impl DesktopAction {
    pub fn needs_game(self) -> bool {
        matches!(self, Self::GameActions | Self::GameSettings | Self::GameMetadata | Self::GameCovers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_published_name_selects_one_action() {
        let mut actions = Vec::new();
        for name in DesktopAction::ids() {
            let action = DesktopAction::parse(&name).unwrap_or_else(|| panic!("{name}"));
            assert!(!actions.contains(&action), "duplicate action for {name}");
            actions.push(action);
        }
        for bad in
            ["", "filter.", "nav.game:key", "game.play", "open.url", "ext.run", "settings.hud", "nav.ext:someone/page", "sort.reverse.foo"]
        {
            assert_eq!(DesktopAction::parse(bad), None, "{bad}");
        }
    }
}
