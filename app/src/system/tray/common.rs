#[cfg(target_os = "linux")]
use std::collections::HashSet;

#[cfg(target_os = "linux")]
use heronite_data::{DataPaths, Library};
use heronite_i18n::tr;
use image::RgbaImage;

use super::TrayCmd;
use crate::system::settings::TrayGames;

const ICON_DARK: &[u8] = include_bytes!("../../../assets/tray/icon-dark.png");
const ICON_LIGHT: &[u8] = include_bytes!("../../../assets/tray/icon-light.png");

/// One row of the menu, before it becomes an item of the system's tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Recent {
        app_name: String,
        title: String,
    },
    /// A submenu of the favourite games, `(appName, title)`, each launched like a recent one.
    Favourites {
        games: Vec<(String, String)>,
    },
    Separator,
    ShowHide {
        window_open: bool,
    },
    Quit,
}

/// Heroic's order (recent games, Show, Quit) with Playnite's Favourites submenu after the recent games; a separator between the groups.
pub fn menu_rows(games: &TrayGames, window_open: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = games.recent.iter().map(|(a, t)| Row::Recent { app_name: a.clone(), title: t.clone() }).collect();
    if !games.favourites.is_empty() {
        if !rows.is_empty() {
            rows.push(Row::Separator);
        }
        rows.push(Row::Favourites { games: games.favourites.clone() });
    }
    if !rows.is_empty() {
        rows.push(Row::Separator);
    }
    rows.push(Row::ShowHide { window_open });
    rows.push(Row::Quit);
    rows
}

/// The `appName`s of the library's games; `None` when it cannot be read (then no game is left out). Windows learns them with the pictures (`GameIcons`).
#[cfg(target_os = "linux")]
pub fn library_app_names(data_paths: &DataPaths) -> Option<HashSet<String>> {
    let lib = Library::load(data_paths).inspect_err(|e| log::warn!("tray: reading the library: {e:#}")).ok()?;
    Some(lib.games.iter().map(|g| g.app_name.clone()).collect())
}

/// A click on the icon: hide or show when closing the window keeps the app, else show.
pub fn click_cmd(exit_to_tray: bool) -> TrayCmd {
    if exit_to_tray {
        TrayCmd::Toggle
    } else {
        TrayCmd::Show
    }
}

/// The label of the Show/Hide row and what it asks for.
pub fn show_hide(window_open: bool, exit_to_tray: bool) -> (&'static str, TrayCmd) {
    if window_open && exit_to_tray {
        (tr!("Hide"), TrayCmd::Toggle)
    } else {
        (tr!("Show"), TrayCmd::Show)
    }
}

/// The icon (64 px) at each of `sizes` (px, square); empty if it cannot be decoded.
pub fn icon_images(dark: bool, sizes: &[u32]) -> Vec<RgbaImage> {
    let bytes = if dark { ICON_DARK } else { ICON_LIGHT };
    let Ok(img) = image::load_from_memory(bytes) else { return Vec::new() };
    let rgba = img.to_rgba8();
    sizes
        .iter()
        .map(|&size| {
            if rgba.width() == size {
                rgba.clone()
            } else {
                image::imageops::resize(&rgba, size, size, image::imageops::FilterType::Lanczos3)
            }
        })
        .collect()
}
