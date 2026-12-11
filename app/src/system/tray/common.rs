//! What the Linux and Windows trays share: the menu's rows and what they ask
//! for, what a click on the icon asks for, the icon's pictures.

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
    /// A submenu of the favourite games, `(appName, title)`, each launched
    /// like a recent one.
    Favourites {
        games: Vec<(String, String)>,
    },
    Separator,
    ShowHide {
        window_open: bool,
    },
    Quit,
}

/// Heroic's order (recent games, Show, Quit) with Playnite's Favourites
/// submenu after the recent games; a separator between the groups.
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

/// A click on the icon: hide or show when closing the window keeps the app,
/// else show.
pub fn click_cmd(exit_to_tray: bool) -> TrayCmd {
    if exit_to_tray {
        TrayCmd::Toggle
    } else {
        TrayCmd::Show
    }
}

/// The label of the Show/Hide row and what it asks for. It says what the
/// click does: "Hide" only makes sense when closing the window keeps the app
/// alive.
pub fn show_hide(window_open: bool, exit_to_tray: bool) -> (&'static str, TrayCmd) {
    if window_open && exit_to_tray {
        (tr!("Hide"), TrayCmd::Toggle)
    } else {
        (tr!("Show"), TrayCmd::Show)
    }
}

/// The icon (64 px) at each of `sizes` (px, square); empty if it cannot be
/// decoded.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn games(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(a, t)| (a.to_string(), t.to_string())).collect()
    }

    #[test]
    fn rows_follow_heroic_order() {
        let recent = TrayGames { recent: games(&[("a", "A"), ("b", "B")]), favourites: Vec::new() };
        assert_eq!(
            menu_rows(&recent, false),
            vec![
                Row::Recent { app_name: "a".into(), title: "A".into() },
                Row::Recent { app_name: "b".into(), title: "B".into() },
                Row::Separator,
                Row::ShowHide { window_open: false },
                Row::Quit
            ]
        );
        // No recent games: no separator at the top.
        assert_eq!(menu_rows(&TrayGames::default(), true), vec![Row::ShowHide { window_open: true }, Row::Quit]);
    }

    #[test]
    fn favourites_come_after_the_recent_games_in_a_group_of_their_own() {
        let favourites = games(&[("f", "F")]);
        let both = TrayGames { recent: games(&[("a", "A")]), favourites: favourites.clone() };
        assert_eq!(
            menu_rows(&both, true),
            vec![
                Row::Recent { app_name: "a".into(), title: "A".into() },
                Row::Separator,
                Row::Favourites { games: favourites.clone() },
                Row::Separator,
                Row::ShowHide { window_open: true },
                Row::Quit
            ]
        );
        // Favourites alone: nothing above them.
        let only = TrayGames { recent: Vec::new(), favourites: favourites.clone() };
        assert_eq!(
            menu_rows(&only, false),
            vec![Row::Favourites { games: favourites }, Row::Separator, Row::ShowHide { window_open: false }, Row::Quit]
        );
    }

    #[test]
    fn show_hide_says_what_the_click_does() {
        assert_eq!(show_hide(true, true), ("Hide", TrayCmd::Toggle));
        // Closing would quit: the row only shows the window.
        assert_eq!(show_hide(true, false), ("Show", TrayCmd::Show));
        assert_eq!(show_hide(false, true), ("Show", TrayCmd::Show));
        assert_eq!(click_cmd(true), TrayCmd::Toggle);
        assert_eq!(click_cmd(false), TrayCmd::Show);
    }

    #[test]
    fn icons_come_at_each_size() {
        for dark in [true, false] {
            let images = icon_images(dark, &[16, 64]);
            assert_eq!(images.iter().map(|i| (i.width(), i.height())).collect::<Vec<_>>(), vec![(16, 16), (64, 64)]);
            // Something is drawn (not fully transparent).
            assert!(images[1].pixels().any(|p| p[3] > 0));
        }
    }
}
