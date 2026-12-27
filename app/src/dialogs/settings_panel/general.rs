use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_platform::{supported, Feature};
use serde_json::Value;

use std::sync::OnceLock;

use super::parts::{captioned, heading, help, rows, Rows};
use super::{Section, SettingsPanel, Target};
use crate::icons::Icon;
use crate::system::screens;
use crate::system::settings::{can_close_on_launch, KEY_CLOSE_ON_LAUNCH, KEY_MINIMIZE_ON_LAUNCH, KEY_RESTORE_AFTER_GAME};
use crate::theme;
use crate::ui::controls::{button_sm, row, with_sub_rows, ButtonKind};
use crate::ui::fields::choose_path;
use crate::ui::icon;
use heronite_data::{AppPaths, DataPaths};
use heronite_i18n::{tr, Lang, Preference, TimeFormat};
use heronite_launch::outside::KEY_OUTSIDE_PROGRAMS;
use heronite_launch::steam::{KEY_CLOSE_AFTER_GAME, KEY_START_SILENT};
use heronite_launch::{KEY_FOCUS_ONLY, KEY_OUTSIDE_GAMES};

fn tool_help(name: &str, linux: &'static str) -> String {
    if cfg!(windows) {
        tr!("Leave it empty to use the one in the data folder ({path}).", path = format!(r"tools\bin\{name}.exe"))
    } else {
        linux.to_string()
    }
}

/// What the global ("General") panel shows. The Settings page hosts one
/// panel and switches between these; the Game defaults use the other tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum GlobalView {
    #[default]
    General,
    Folders,
    GameBehaviour,
    Wine,
    Downloads,
    Advanced,
}

impl SettingsPanel {
    /// A panel bound to the global settings showing `view`.
    pub fn new_global(paths: DataPaths, view: GlobalView, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(paths, Target::Defaults, Section::General, window, cx);
        this.global_view = view;
        this
    }

    /// Switches between the global views (closing open menus).
    pub fn set_global_view(&mut self, view: GlobalView, cx: &mut Context<Self>) {
        if self.global_view != view {
            self.global_view = view;
            self.open_select = None;
            self.notice = None;
            cx.notify();
        }
    }

    pub(super) fn general_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        match self.global_view {
            GlobalView::General | GlobalView::Folders | GlobalView::GameBehaviour | GlobalView::Wine => self.general_view(window, cx),
            GlobalView::Downloads => self.downloads_view(cx),
            GlobalView::Advanced => self.advanced_view(cx),
        }
    }

    fn downloads_view(&mut self, cx: &mut Context<Self>) -> Div {
        let workers = rows().field_help(
            self.max_workers_field(cx),
            vec![help(tr!("More workers download faster but use more CPU, memory and disk. \"Max\" uses every core."))],
        );
        // Keep binary overrides after the common download and update controls.
        let mut fields = rows();
        if supported(Feature::EpicStore) {
            fields = fields.field_help(
                self.path_row("altLegendaryBin", Some(tr!("Legendary binary")), false, tr!("Choose the Legendary binary"), true, cx),
                vec![help(&tool_help("legendary", tr!("Leave it empty to use the one in the data folder (tools/bin/legendary).")))],
            );
        }
        if supported(Feature::GogStore) {
            fields = fields.field_help(
                self.path_row("altGogdlBin", Some(tr!("gogdl binary")), false, tr!("Choose the gogdl binary"), true, cx),
                vec![help(&tool_help("gogdl", tr!("Leave it empty to use the one in the data folder (tools/bin/gogdl).")))],
            );
        }
        if supported(Feature::AmazonStore) {
            fields = fields.field_help(
                self.path_row("altNileBin", Some(tr!("nile binary")), false, tr!("Choose the nile binary"), true, cx),
                vec![help(&tool_help("nile", tr!("Leave it empty to use the one in the data folder (tools/bin/nile).")))],
            );
        }
        let toggles = rows()
            .child(self.toggle_row(
                "download-no-https",
                "downloadNoHttps",
                false,
                tr!("Download games without HTTPS"),
                Some(tr!("Useful with a local download cache such as LanCache.")),
                false,
                cx,
            ))
            .child(self.toggle_row(
                "check-updates",
                "checkForUpdatesOnStartup",
                true,
                tr!("Check for game updates at startup"),
                Some(tr!("Off, updates are only looked for when you refresh a store's library. Automatic updates still check on their own.")),
                false,
                cx,
            ))
            .child(self.toggle_row(
                "auto-update",
                "autoUpdateGames",
                false,
                tr!("Automatically update games"),
                Some(tr!("Updates are queued in the background when they are found, except offline, on a metered connection or while the game is running.")),
                false,
                cx,
            ));
        captioned()
            .child(heading(tr!("Download settings")))
            .child(workers.card())
            .child(heading(tr!("Updates")))
            .child(toggles.card())
            .when(!fields.is_empty(), |d| d.child(heading(tr!("Store tools"))).child(fields.card()))
    }

    fn advanced_view(&mut self, cx: &mut Context<Self>) -> Div {
        let r = rows().child(self.toggle_row(
            "disable-logs",
            "disableLogs",
            false,
            tr!("Turn off logs"),
            Some(tr!("Stops most log writes; serious errors are still logged. Turn logs back on before reporting a problem.")),
            false,
            cx,
        ));
        captioned().child(heading(tr!("Logging"))).child(r.card())
    }

    fn general_view(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        // What this system has (`heronite_platform::features`): the folders,
        // switches and builds of the parts it does not have are left out.
        if self.global_view == GlobalView::General {
            let regional = div()
                .flex()
                .flex_wrap()
                .gap(px(16.))
                .py(px(14.))
                .child(div().min_w_0().flex_grow(1.).flex_basis(px(236.)).child(self.language_field(cx)))
                .child(div().min_w_0().flex_grow(1.).flex_basis(px(200.)).child(self.time_format_field(cx)));
            return captioned()
                .child(heading(tr!("Language and region")))
                .child(rows().child(regional).card())
                .when(supported(Feature::Autostart), |c| c.child(heading(tr!("Startup"))).child(self.startup_rows(cx).card()))
                .when(supported(Feature::Tray), |c| c.child(heading(tr!("System tray"))).child(self.tray_rows(cx).card()))
                .when_some(self.screen_field(cx), |c, field| {
                    c.child(heading(tr!("Window"))).child(
                        rows()
                            .field_help(field, vec![help(tr!("Applies the next time the window opens. Screens are numbered from left to right. If the screen is not connected, the window opens where it was left."))])
                            .card(),
                    )
                });
        }
        if self.global_view == GlobalView::GameBehaviour {
            return captioned()
                .child(heading(tr!("When a game starts and ends")))
                .child(self.game_rows(cx).card())
                .when(supported(Feature::DesktopShortcuts), |c| {
                    c.child(heading(tr!("Game shortcuts"))).child(self.shortcut_rows(cx).card())
                });
        }
        if self.global_view == GlobalView::Wine {
            return self.wine_options(cx);
        }
        let wine = supported(Feature::Wine);
        let stores = heronite_platform::features::any_store();
        let mut folders = rows();
        if stores || wine {
            let row = self.path_row(
                "defaultInstallPath",
                Some(tr!("Default install folder")),
                true,
                tr!("Choose the default installation folder"),
                false,
                cx,
            );
            folders = if stores {
                folders.field_help(
                    row,
                    vec![help(tr!("A store can have a folder of its own: choose it on the store's page, in Stores and apps."))],
                )
            } else {
                folders.field(row)
            };
        }
        if wine {
            folders = folders
                .field(self.path_row(
                    "defaultWinePrefixDir",
                    Some(tr!("Folder for new Wine prefixes")),
                    true,
                    tr!("Choose the folder for new Wine prefixes"),
                    false,
                    cx,
                ))
                .field_help(
                    self.path_row("defaultSteamPath", Some(tr!("Steam folder")), true, tr!("Choose Steam's folder"), false, cx),
                    vec![help(tr!("Where Heronite reads which Proton Steam uses, to add games to Steam."))],
                );
        }
        captioned().child(heading(tr!("Folders"))).child(folders.card())
    }

    fn wine_options(&mut self, cx: &mut Context<Self>) -> Div {
        let wine_rows = rows()
            .child(self.toggle_row(
                "valve-proton",
                "showValveProton",
                false,
                tr!("Offer Valve's Proton builds"),
                Some(tr!("Builds like GE-Proton or Proton-CachyOS run more games: Valve's lack winetricks and protonfixes.")),
                false,
                cx,
            ))
            .child(self.toggle_row(
                "proton-to-steam",
                "downloadProtonToSteam",
                false,
                tr!("Download GE-Proton into Steam"),
                Some(tr!(
                    "Puts GE-Proton in Steam's compatibility tools folder (in the Steam folder above) instead of Heronite's tools folder."
                )),
                false,
                cx,
            ))
            .child(self.toggle_row(
                "remember-prefix-programs",
                heronite_data::prefix_programs::KEY,
                true,
                tr!("Remember the programs run in a prefix"),
                Some(tr!("Run .exe in prefix lists them first, the newest on top.")),
                false,
                cx,
            ));
        captioned()
            .child(heading(tr!("Wine and Proton")))
            .child(wine_rows.card())
            .child(heading(tr!("Other Wine and Proton builds")))
            .child(self.custom_wine_paths(cx))
    }

    fn startup_rows(&self, cx: &mut Context<Self>) -> Rows {
        let no_tray = self.flag("noTrayIcon", false);
        let with_system = self.flag("startWithSystem", false);
        let parent = self.toggle_row(
            "start-with-system",
            "startWithSystem",
            false,
            tr!("Start with the system"),
            Some(tr!("Opens Heronite when you log in.")),
            false,
            cx,
        );
        // Starting minimized belongs to starting with the system: under it while it is on.
        let sub = with_system.then(|| {
            self.toggle_row(
                "start-in-tray",
                "startInTray",
                false,
                tr!("Start minimized"),
                Some(tr!("When Heronite opens with the system, it stays in the tray without the window.")),
                no_tray,
                cx,
            )
        });
        rows().child(with_sub_rows(parent, sub.into_iter().collect()))
    }

    fn tray_rows(&self, cx: &mut Context<Self>) -> Rows {
        let no_tray = self.flag("noTrayIcon", false);
        let list = rows()
            .child(self.toggle_row("exit-to-tray", "exitToTray", false, tr!("Keep in the tray when closed"), None, no_tray, cx))
            .child(self.toggle_row(
                "dark-tray",
                "darkTrayIcon",
                false,
                tr!("Dark tray icon"),
                Some(tr!("Takes effect after Heronite restarts.")),
                no_tray,
                cx,
            ))
            .child(self.toggle_row(
                "no-tray",
                "noTrayIcon",
                false,
                tr!("Hide the tray icon"),
                Some(tr!("Takes effect after Heronite restarts.")),
                false,
                cx,
            ));
        if self.restart_needed() {
            return list.child(self.restart_row(cx));
        }
        list
    }

    fn game_rows(&self, cx: &mut Context<Self>) -> Rows {
        let parent = self.toggle_row("minimize", KEY_MINIMIZE_ON_LAUNCH, false, tr!("Minimize when a game starts"), None, false, cx);
        let sub = self.flag(KEY_MINIMIZE_ON_LAUNCH, false).then(|| {
            self.toggle_row(
                "restore-after-game",
                KEY_RESTORE_AFTER_GAME,
                false,
                tr!("Show Heronite again when the game ends"),
                None,
                false,
                cx,
            )
        });
        // Only where the desktop can say which window has the focus.
        let focus_only = heronite_overlay::game_window::tells_focus().then(|| {
            self.toggle_row(
                "playtime-focus-only",
                KEY_FOCUS_ONLY,
                false,
                tr!("Count play time only while the game is in focus"),
                Some(tr!(
                    "Time with another window in focus for more than 10 seconds is not counted. A game whose window the desktop cannot identify counts the whole time."
                )),
                false,
                cx,
            )
        });
        let outside = self.toggle_row(
            "outside-games",
            KEY_OUTSIDE_GAMES,
            false,
            tr!("Count games started outside Heronite"),
            Some(tr!("Tracks Steam games and lets you enable detection for other launchers. Heronite must be open or in the tray.")),
            false,
            cx,
        );
        let programs = self.flag(KEY_OUTSIDE_GAMES, false).then(|| {
            self.toggle_row(
                "outside-programs",
                KEY_OUTSIDE_PROGRAMS,
                false,
                tr!("Also check running programs"),
                Some(tr!(
                    "Every 5 seconds, look for games in your Collection opened from other stores, shortcuts or directly. You can exclude individual games in their settings."
                )),
                false,
                cx,
            )
        });
        let mut list = rows().child(with_sub_rows(parent, sub.into_iter().collect()));
        if can_close_on_launch() {
            list = list.child(self.toggle_row(
                "close-on-launch",
                KEY_CLOSE_ON_LAUNCH,
                false,
                tr!("Close Heronite when a game starts"),
                Some(tr!("While closed, Heronite can't track play time, run in-game features or back up and sync saves.")),
                false,
                cx,
            ));
        }
        let list = list
            .child(self.toggle_row(
                "hide-on-protocol",
                "hideWindowOnProtocolLaunch",
                false,
                tr!("Stay hidden when a shortcut starts a game"),
                Some(tr!("heronite:// links, like those of the games added to Steam.")),
                false,
                cx,
            ))
            .child(self.toggle_row(
                "start-steam-silent",
                KEY_START_SILENT,
                true,
                tr!("Start Steam in the background"),
                Some(tr!("Keep Steam's window out of the way when Heronite opens it for a game.")),
                false,
                cx,
            ))
            .child(self.toggle_row(
                "close-steam-after-game",
                KEY_CLOSE_AFTER_GAME,
                false,
                tr!("Close Steam when the game ends"),
                Some(tr!("Only when Steam was not running before Heronite started the game.")),
                false,
                cx,
            ))
            .field(self.text_row_restore(
                "steamLaunchCommand",
                tr!("Steam launch command"),
                &tr!(
                    "What Play runs for Steam games, to start them with another Steam client, such as Aurora. {token} is the game's Steam ID.",
                    token = "{id}"
                ),
                cx,
            ));
        match focus_only {
            Some(row) => list.child(row),
            None => list,
        }
        .child(with_sub_rows(outside, programs.into_iter().collect()))
    }

    fn shortcut_rows(&self, cx: &mut Context<Self>) -> Rows {
        rows()
            .child(self.toggle_row(
                "shortcuts-desktop",
                "addDesktopShortcuts",
                false,
                tr!("Add desktop shortcuts automatically"),
                None,
                false,
                cx,
            ))
            .child(self.toggle_row(
                "shortcuts-menu",
                "addStartMenuShortcuts",
                false,
                tr!("Add games to start menu automatically"),
                None,
                false,
                cx,
            ))
            .child(self.toggle_row("shortcuts-steam", "addSteamShortcuts", false, tr!("Add games to Steam automatically"), None, false, cx))
    }

    fn language_field(&self, cx: &mut Context<Self>) -> Div {
        let app_paths = AppPaths::for_data(&self.paths);
        let (choices, names, selected) = language_options(&app_paths);
        let items = names.iter().enumerate().map(|(i, n)| (n.clone(), i == selected)).collect();
        let shown = names[selected].to_string();
        div().child(self.select_row("language", Some(tr!("Interface language")), shown, items, false, cx, move |_, i, _, cx| {
            if let Some(&p) = choices.get(i) {
                crate::language::choose(&app_paths, p, cx);
            }
        }))
    }

    fn time_format_field(&self, cx: &mut Context<Self>) -> Div {
        let app_paths = AppPaths::for_data(&self.paths);
        let (choices, names, selected) = time_format_options(&app_paths);
        let items = names.iter().enumerate().map(|(i, n)| (n.clone(), i == selected)).collect();
        let shown = names[selected].to_string();
        div().child(self.select_row("time-format", Some(tr!("Time format")), shown, items, false, cx, move |_, i, _, cx| {
            if let Some(&f) = choices.get(i) {
                crate::time_format::choose(&app_paths, f, cx);
            }
        }))
    }

    fn screen_field(&self, cx: &mut Context<Self>) -> Option<Div> {
        let menu = screens::Menu::new(cx, &self.text(screens::KEY_OPEN_ON_SCREEN))?;
        let items = menu.names.iter().enumerate().map(|(i, n)| (n.clone(), i == menu.selected)).collect();
        let shown = menu.names[menu.selected].to_string();
        Some(div().child(self.select_row(
            "open-on-screen",
            Some(tr!("Open the window on")),
            shown,
            items,
            false,
            cx,
            move |this, i, _, cx| this.set(screens::KEY_OPEN_ON_SCREEN, Value::String(menu.key(i)), cx),
        )))
    }

    fn max_workers_field(&self, cx: &mut Context<Self>) -> Div {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        let current = self.number("maxWorkers").unwrap_or(0).max(0) as usize;
        let mut items: Vec<(SharedString, bool)> = vec![(tr!("Max").into(), current == 0)];
        items.extend((1..=cores).map(|n| (SharedString::from(n.to_string()), n == current)));
        let shown = if current == 0 { tr!("Max").to_string() } else { current.to_string() };
        div().child(self.select_row("max-workers", Some(tr!("Download workers")), shown, items, false, cx, |this, i, _, cx| {
            this.set("maxWorkers", serde_json::json!(i as i64), cx)
        }))
    }

    fn custom_wine_paths(&mut self, cx: &mut Context<Self>) -> Div {
        let paths: Vec<String> = self.custom_paths();
        let mut card_rows = rows();
        for (i, p) in paths.iter().enumerate() {
            card_rows = card_rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(8.))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(theme::text_primary()).child(p.clone()))
                    .child(
                        div()
                            .id(SharedString::from(format!("wine-path-del-{i}")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.))
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::ink_a(0.10)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut now = this.custom_paths();
                                if i < now.len() {
                                    now.remove(i);
                                    this.set("customWinePaths", serde_json::json!(now), cx);
                                }
                            }))
                            .child(icon(Icon::DeleteOutline, px(16.), theme::text_muted())),
                    ),
            );
        }
        let add = self.outline_button("wine-path-add", tr!("Add path"), true, cx, |_, window, cx| {
            choose_path(window, cx, false, tr!("Choose a Wine or Proton binary"), |this: &mut Self, path, _, cx| {
                let mut now = this.custom_paths();
                if !now.contains(&path) {
                    now.push(path);
                    this.set("customWinePaths", serde_json::json!(now), cx);
                }
            });
        });
        card_rows = card_rows.child(div().flex().py(px(10.)).child(add));
        card_rows.card()
    }

    pub(super) fn custom_paths(&self) -> Vec<String> {
        self.settings
            .get("customWinePaths")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    }
}

/// The language choices (system first), their names and the saved one.
pub(super) fn language_options(app_paths: &AppPaths) -> (Vec<Preference>, Vec<SharedString>, usize) {
    let pref = heronite_data::language::load(app_paths);
    let mut choices = vec![Preference::System];
    choices.extend(Lang::ALL.map(Preference::Fixed));
    let names = choices
        .iter()
        .map(|&p| match p {
            Preference::System => tr!("System default ({language})", language = heronite_i18n::system_lang().native_name()).into(),
            Preference::Fixed(l) => l.native_name().into(),
        })
        .collect();
    let selected = choices.iter().position(|&p| p == pref).unwrap_or(0);
    (choices, names, selected)
}

pub(super) fn time_format_options(app_paths: &AppPaths) -> (Vec<TimeFormat>, Vec<SharedString>, usize) {
    let current = heronite_data::time_format::load(app_paths);
    let system = heronite_platform::locale::clock_24h();
    let example = |h24: bool| if h24 { "21:30" } else { "9:30 PM" };
    let names = TimeFormat::ALL
        .iter()
        .map(|&f| match f {
            TimeFormat::Auto => tr!("System default ({example})", example = example(f.is_24h(system))).into(),
            TimeFormat::H24 => tr!("24-hour ({example})", example = example(true)).into(),
            TimeFormat::H12 => tr!("12-hour ({example})", example = example(false)).into(),
        })
        .collect();
    let selected = TimeFormat::ALL.iter().position(|&f| f == current).unwrap_or(0);
    (TimeFormat::ALL.to_vec(), names, selected)
}

static TRAY_AT_START: OnceLock<(bool, bool)> = OnceLock::new();

impl SettingsPanel {
    /// Notes the tray switches the app started with (the first global panel
    /// reads them before any change).
    pub(super) fn note_tray_at_start(&self) {
        if !self.is_game() {
            TRAY_AT_START.get_or_init(|| (self.flag("darkTrayIcon", false), self.flag("noTrayIcon", false)));
        }
    }

    /// A tray switch changed since the app started: it takes a restart
    /// (`HERONITE_DEBUG_RESTART_ROW=1`: as if one had).
    pub(super) fn restart_needed(&self) -> bool {
        crate::env::flag("HERONITE_DEBUG_RESTART_ROW")
            || TRAY_AT_START
                .get()
                .is_some_and(|&(dark, hidden)| dark != self.flag("darkTrayIcon", false) || hidden != self.flag("noTrayIcon", false))
    }

    /// "Restart now" under the tray switches once one changed; what keeps
    /// the app from restarting (a running game) shows instead of acting.
    fn restart_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let blocker = crate::system::restart_blocker(cx);
        let button = button_sm("restart-now", ButtonKind::Primary, tr!("Restart now"));
        let button = match blocker {
            None => button.on_click(|_, _, cx| crate::system::restart_now(cx)),
            Some(_) => button.opacity(0.5).cursor_not_allowed(),
        };
        let about = blocker.unwrap_or_else(|| tr!("The tray changes apply once Heronite starts again.").to_string());
        row(tr!("Restart Heronite"), Some(&about), button).into_any_element()
    }
}
