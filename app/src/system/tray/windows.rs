//! The tray icon on Windows: an icon in the taskbar's notification area, via
//! `heronite_platform::tray`. Its menu is Heronite's own (`menu_window`),
//! with the games' pictures as in Playnite's (`game_icons`); the Windows menu
//! stays for when it cannot open, or with `HERONITE_NATIVE_TRAY_MENU`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use futures::channel::mpsc::UnboundedSender;
use heronite_data::appearance::Theme;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_platform::tray::{Icon, MenuAnchor, MenuItem, MenuTheme, Options, Tray};

use super::common::{click_cmd, icon_images, menu_rows, show_hide, Row};
use super::game_icons::GameIcons;
use super::menu_window::{Entry, Picture, TrayMenu, PICTURE};
use super::TrayCmd;
use crate::system::settings::TrayGames;

/// The notification area draws icons at 16 px at 100 % scaling, up to 64 px
/// at 400 %; the tray picks the size that fits.
const ICON_SIZES: [u32; 10] = [16, 20, 24, 28, 32, 36, 40, 48, 56, 64];

fn icons(dark: bool) -> Vec<Icon> {
    icon_images(dark, &ICON_SIZES).into_iter().filter_map(|img| Icon::from_rgba(img.width(), img.height(), img.into_raw())).collect()
}

/// What the menu is made of, besides the games on disk and the window.
struct Menu {
    data_paths: DataPaths,
    max_recent: usize,
    exit_to_tray: bool,
    pictures: Arc<GameIcons>,
    tx: UnboundedSender<TrayCmd>,
}

impl Menu {
    /// The menu as it is when it opens: the recent games and favourites on
    /// disk, with their pictures at `icon_size`; the label of Show/Hide for
    /// the window's state; the interface language.
    fn items(&self, window_open: bool, icon_size: u32) -> Vec<MenuItem> {
        let games = TrayGames::load(&self.data_paths, self.max_recent);
        self.pictures.prepare(&games.app_names());
        let game = |app_name: String, title: String| {
            let picture = self.pictures.get(&app_name, icon_size);
            MenuItem::entry(title, self.send(TrayCmd::Launch(app_name))).with_icon(picture)
        };
        menu_rows(&games, window_open)
            .into_iter()
            .map(|row| match row {
                Row::Recent { app_name, title } => game(app_name, title),
                Row::Favourites { games } => MenuItem::submenu(tr!("Favourites"), games.into_iter().map(|(a, t)| game(a, t)).collect()),
                Row::Separator => MenuItem::Separator,
                Row::ShowHide { window_open } => {
                    let (label, cmd) = show_hide(window_open, self.exit_to_tray);
                    MenuItem::entry(label, self.send(cmd))
                }
                Row::Quit => MenuItem::entry(tr!("Quit"), self.send(TrayCmd::Quit)),
            })
            .collect()
    }

    /// Heronite's own menu (`menu_window`) as it is when it opens, at
    /// `anchor`; its pictures at the size it draws them on that screen.
    fn custom(&self, window_open: bool, anchor: MenuAnchor) -> TrayMenu {
        let games = TrayGames::load(&self.data_paths, self.max_recent);
        self.pictures.prepare(&games.app_names());
        // The menu's icon size is 16 px at 100 % scaling.
        let size = (anchor.request.icon_size as f32 * PICTURE / 16.).ceil() as u32;
        let game = |app_name: String, title: String| {
            let picture = self.pictures.decoded(&app_name, size).map(|d| Picture(d.into_image_buffer()));
            Entry::Game { title, picture, cmd: TrayCmd::Launch(app_name) }
        };
        let entries = menu_rows(&games, window_open)
            .into_iter()
            .map(|row| match row {
                Row::Recent { app_name, title } => game(app_name, title),
                Row::Favourites { games } => {
                    Entry::Submenu { label: tr!("Favourites").into(), entries: games.into_iter().map(|(a, t)| game(a, t)).collect() }
                }
                Row::Separator => Entry::Separator,
                Row::ShowHide { window_open } => {
                    let (label, cmd) = show_hide(window_open, self.exit_to_tray);
                    Entry::Command { label: label.into(), cmd }
                }
                Row::Quit => Entry::Command { label: tr!("Quit").into(), cmd: TrayCmd::Quit },
            })
            .collect();
        TrayMenu { x: anchor.x, y: anchor.y, entries }
    }

    fn send(&self, cmd: TrayCmd) -> impl FnOnce() + 'static {
        let tx = self.tx.clone();
        move || {
            let _ = tx.unbounded_send(cmd);
        }
    }
}

/// Running tray. Dropping it removes the icon too.
pub struct TrayHandle {
    tray: Tray,
    window_open: Arc<AtomicBool>,
}

impl TrayHandle {
    /// The window was opened or closed: the Show/Hide row changes.
    pub fn set_window_open(&self, open: bool) {
        self.window_open.store(open, Ordering::Relaxed);
    }

    /// Nothing to do: the menu is built each time it opens.
    pub fn refresh(&self) {}

    /// The Windows menu at `(x, y)` (physical screen pixels), for when
    /// Heronite's own one cannot open.
    pub fn show_native_menu(&self, x: i32, y: i32) {
        self.tray.show_native_menu(x, y);
    }

    /// Removes the icon; waits for that (a second at most), or a dead icon
    /// would stay in the notification area after the process ends.
    pub fn shutdown(&self) {
        self.tray.remove();
    }

    /// The icon is in the notification area once [`spawn`] made it.
    pub fn host_online(&self) -> bool {
        true
    }
}

/// Starts the tray. `None` when there is no notification area (Explorer is
/// not running): the caller then behaves as if the tray did not exist, so the
/// app can never end up with no window and no icon.
pub fn spawn(
    data_paths: DataPaths,
    dark: bool,
    exit_to_tray: bool,
    max_recent: usize,
    window_open: bool,
    _wait_for_host: bool,
    tx: UnboundedSender<TrayCmd>,
) -> Option<TrayHandle> {
    let window_open = Arc::new(AtomicBool::new(window_open));
    let (open, custom_open) = (window_open.clone(), window_open.clone());
    let click = tx.clone();
    let close = tx.clone();
    let menu = Arc::new(Menu { pictures: GameIcons::new(data_paths.clone()), data_paths, max_recent, exit_to_tray, tx });
    let custom = menu.clone();
    let custom_menu: Box<dyn FnMut(MenuAnchor) + Send> = Box::new(move |anchor| {
        let built = custom.custom(custom_open.load(Ordering::Relaxed), anchor);
        let _ = custom.tx.unbounded_send(TrayCmd::Menu(Arc::new(built)));
    });
    let options = Options {
        tooltip: "Heronite".into(),
        icons: icons(dark),
        on_click: Box::new(move || {
            let _ = click.unbounded_send(click_cmd(exit_to_tray));
        }),
        menu: Box::new(move |request| menu.items(open.load(Ordering::Relaxed), request.icon_size)),
        custom_menu: (!crate::env::flag("HERONITE_NATIVE_TRAY_MENU")).then_some(custom_menu),
        menu_theme: Box::new(|| match crate::theme::appearance().theme {
            // Let Windows resolve System even while every app window is closed.
            Theme::System => MenuTheme::System,
            _ if crate::theme::theme_is_light() => MenuTheme::Light,
            _ => MenuTheme::Dark,
        }),
        // `taskkill` without `/F` reaches the tray's window while the main one
        // is closed to the tray: the normal quit, as the menu's.
        on_close: Some(Box::new(move || {
            let _ = close.unbounded_send(TrayCmd::Quit);
        })),
    };
    match Tray::spawn(options) {
        Ok(tray) => Some(TrayHandle { tray, window_open }),
        Err(e) => {
            log::warn!("no tray icon: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::channel::mpsc::unbounded;

    #[test]
    fn icons_come_at_every_size() {
        assert_eq!(icons(false).len(), ICON_SIZES.len());
    }

    /// A label per row (`-` a separator, `>` before a submenu's, `·` before
    /// a row with a picture), and the actions depth first.
    fn flatten(items: Vec<MenuItem>, labels: &mut Vec<String>, actions: &mut Vec<Box<dyn FnOnce()>>) {
        for item in items {
            match item {
                MenuItem::Entry { label, icon, action } => {
                    labels.push(format!("{}{label}", if icon.is_some() { "·" } else { "" }));
                    actions.push(action);
                }
                MenuItem::Submenu { label, items, .. } => {
                    labels.push(format!(">{label}"));
                    flatten(items, labels, actions);
                }
                MenuItem::Separator => labels.push("-".into()),
            }
        }
    }

    #[test]
    fn menu_rows_send_their_commands() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path());
        // `tj` has a cover: its rows get a picture.
        let cover = dir.path().join("tj.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 200, 0, 255])).save(&cover).unwrap();
        let games = serde_json::json!({"games": [{"app_name": "tj", "title": "Tom & Jerry", "runner": "sideload", "art_square": cover.to_str().unwrap()}]});
        heronite_data::json_store::write(&data_paths.sideload_library(), &games).unwrap();
        std::fs::create_dir_all(data_paths.store_config().parent().unwrap()).unwrap();
        std::fs::write(
            data_paths.store_config(),
            r#"{"games":{"recent":[{"appName":"tj","title":"Tom & Jerry"}],"favourites":[{"appName":"zz","title":"Zz"},{"appName":"tj","title":"Tom & Jerry"}]}}"#,
        )
        .unwrap();
        let (tx, mut rx) = unbounded();
        let menu = Menu { pictures: GameIcons::new(data_paths.clone()), data_paths, max_recent: 5, exit_to_tray: true, tx };
        let (mut labels, mut actions) = (Vec::new(), Vec::new());
        flatten(menu.items(true, 16), &mut labels, &mut actions);
        // Plain text: the platform escapes the `&`. The favourites by title.
        assert_eq!(labels, ["·Tom & Jerry", "-", ">Favourites", "·Tom & Jerry", "Zz", "-", "Hide", "Quit"]);
        for action in actions {
            action();
        }
        let sent: Vec<TrayCmd> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        let launch = |app: &str| TrayCmd::Launch(app.into());
        assert_eq!(sent, vec![launch("tj"), launch("tj"), launch("zz"), TrayCmd::Toggle, TrayCmd::Quit]);
    }
}
