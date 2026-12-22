//! "Run .exe in prefix" with the programs run in the prefix before
//! (`heronite_data::prefix_programs`): when there are some, the button opens
//! a menu of them, the newest first, with "Other program…" for the file
//! picker; without any it opens the picker as before. Console mode shows the
//! same list as a sheet. The global `rememberPrefixPrograms` turns the list
//! off.
//!
//! The list is read off the UI thread when the button is first drawn (and
//! again after a run or "Clear the list"), not on the click: the picker must
//! open from the click itself, or the desktop may keep it behind the window.

use std::path::Path;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{prefix_programs, DataPaths};
use heronite_i18n::tr;
use heronite_launch::settings::GameSettings;
use heronite_launch::wine_tools::WineTool;
use serde_json::Value;

use super::companions::file_name;
use super::SettingsPanel;
use crate::console::list::Row;
use crate::console::sheet::{Sheet, SheetEvent};
use crate::icons::Icon;
use crate::theme;
use crate::ui::dropdown::{menu_item, menu_panel, menu_separator};
use crate::ui::fields::choose_path;
use crate::ui::icon;

const MENU_W: f32 = 340.;

/// Whether the global setting keeps the programs run in a prefix (on when missing).
fn remembers(paths: &DataPaths, home: &str) -> bool {
    heronite_data::game_config::load_global(paths, home).get(prefix_programs::KEY).and_then(Value::as_bool).unwrap_or(true)
}

/// The programs to offer for `prefix`: none when the setting is off, and only
/// those still there.
fn offered(paths: &DataPaths, home: &str, prefix: &str) -> Vec<String> {
    if !remembers(paths, home) {
        return Vec::new();
    }
    prefix_programs::recent(paths, prefix).into_iter().filter(|p| Path::new(p).is_file()).collect()
}

/// Keeps `exe` in `prefix`'s list when the setting is on. Called off the UI thread.
fn remember(paths: &DataPaths, home: &str, prefix: &str, exe: &str) {
    if remembers(paths, home) {
        if let Err(e) = prefix_programs::record(paths, prefix, exe) {
            log::warn!("Could not remember {exe} for {prefix}: {e}");
        }
    }
}

/// The folder of `path`, shown under its name.
fn folder_of(path: &str) -> String {
    Path::new(path).parent().map(|d| d.display().to_string()).unwrap_or_default()
}

impl SettingsPanel {
    /// The prefix "Run .exe in prefix" runs in: Steam's for a Steam game, the game's otherwise.
    pub(super) fn run_exe_prefix(&self) -> Option<String> {
        let prefix = match self.is_steam() {
            true => self.steam_tool_settings()?.wine_prefix,
            false => GameSettings::from_map(&self.settings, &self.home).wine_prefix,
        };
        let prefix = prefix.trim();
        (!prefix.is_empty()).then(|| prefix.to_string())
    }

    fn run_exe(&mut self, path: String, cx: &mut Context<Self>) {
        self.run_tool("runexe", WineTool::RunExe(path), cx);
    }

    fn choose_exe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        choose_path(window, cx, false, tr!("Choose the .exe to run"), |this: &mut Self, path, _, cx| this.run_exe(path, cx));
    }

    /// Reads the programs offered for the prefix off the UI thread, unless
    /// they are already read (or being read) for that prefix.
    fn load_recent_exes(&mut self, cx: &mut Context<Self>) {
        let prefix = self.run_exe_prefix();
        if self.recent_exes_prefix == prefix {
            return;
        }
        self.recent_exes_prefix = prefix.clone();
        self.recent_exes.clear();
        let Some(prefix) = prefix else { return };
        let (paths, home) = (self.paths.clone(), self.home.clone());
        cx.spawn(async move |this, cx| {
            let key = prefix.clone();
            let list = cx.background_spawn(async move { offered(&paths, &home, &prefix) }).await;
            this.update(cx, |this, cx| {
                // The prefix may have changed meanwhile.
                if this.recent_exes_prefix.as_deref() == Some(key.as_str()) {
                    this.recent_exes = list;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Keeps `exe`, run in `prefix`, off the UI thread, then reads the list again.
    pub(super) fn remember_exe(&mut self, prefix: String, exe: String, cx: &mut Context<Self>) {
        let (paths, home) = (self.paths.clone(), self.home.clone());
        cx.spawn(async move |this, cx| {
            cx.background_spawn(async move { remember(&paths, &home, &prefix, &exe) }).await;
            this.update(cx, |this, cx| {
                this.recent_exes_prefix = None;
                this.load_recent_exes(cx);
            })
            .ok();
        })
        .detach();
    }

    fn clear_prefix_programs(&mut self, cx: &mut Context<Self>) {
        let Some(prefix) = self.run_exe_prefix() else { return };
        self.recent_exes.clear();
        let paths = self.paths.clone();
        cx.background_spawn(async move {
            if let Err(e) = prefix_programs::clear(&paths, &prefix) {
                log::warn!("Could not clear the programs of {prefix}: {e}");
            }
        })
        .detach();
    }

    /// The "Run .exe in prefix" button (`id`) and, while open, its menu below it.
    pub(super) fn run_exe_button(&mut self, id: &'static str, label: &str, enabled: bool, cx: &mut Context<Self>) -> Div {
        self.load_recent_exes(cx);
        let open = enabled && self.open_select == Some(id) && !self.recent_exes.is_empty();
        let button = self
            .outline_button(id, label, enabled, cx, move |this, window, cx| this.toggle_run_exe_menu(id, window, cx))
            .on_hover(cx.listener(|this, hovered: &bool, _, _| this.run_exe_hover = *hovered));
        div().relative().child(button).when(open, |d| {
            // Above the drawer (30), like the select menus, and moved back inside the window when the
            // button is near its edge.
            let menu = anchored().snap_to_window_with_margin(px(8.)).child(div().occlude().child(self.run_exe_menu(id, cx)));
            d.child(div().absolute().top(px(theme::BUTTON_H + 4.)).left_0().child(deferred(menu).with_priority(40)))
        })
    }

    fn toggle_run_exe_menu(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_select == Some(id) {
            self.open_select = None;
            cx.notify();
            return;
        }
        // Decided on the click itself: the picker opened later could stay behind the window.
        if self.recent_exes.is_empty() {
            self.choose_exe(window, cx);
        } else {
            self.open_select = Some(id);
        }
        cx.notify();
    }

    fn run_exe_menu(&self, id: &'static str, cx: &mut Context<Self>) -> Div {
        let entry = |key: String, ic: Icon, label: &'static str| {
            menu_item(SharedString::from(format!("{id}-{key}")), false).child(icon(ic, px(16.), theme::text_muted())).child(label)
        };
        let mut menu = menu_panel(MENU_W).max_w(px(MENU_W * 1.4)).on_mouse_down_out(cx.listener(move |this, _, _, cx| {
            // A click on the button itself toggles the menu.
            if this.open_select == Some(id) && !this.run_exe_hover {
                this.open_select = None;
                cx.notify();
            }
        }));
        for (i, path) in self.recent_exes.iter().enumerate() {
            let run = path.clone();
            menu = menu.child(
                menu_item(SharedString::from(format!("{id}-recent-{i}")), false)
                    .child(icon(Icon::PlayArrow, px(16.), theme::text_muted()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(file_name(path)))
                            .child(div().truncate().text_size(px(12.)).text_color(theme::text_dim()).child(folder_of(path))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_select = None;
                        this.run_exe(run.clone(), cx);
                    })),
            );
        }
        menu.child(menu_separator())
            .child(entry("other".into(), Icon::FolderOpen, tr!("Other program…")).on_click(cx.listener(move |this, _, window, cx| {
                this.open_select = None;
                this.choose_exe(window, cx);
                cx.notify();
            })))
            .child(entry("clear".into(), Icon::DeleteOutline, tr!("Clear the list")).on_click(cx.listener(move |this, _, _, cx| {
                this.open_select = None;
                this.clear_prefix_programs(cx);
                cx.notify();
            })))
    }

    /// Console mode's "Run a program in the prefix…": the programs run before
    /// in a sheet, or the file browser when there are none.
    pub(super) fn console_run_exe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Console mode's file browser is drawn in the window, so the list can be read on the press.
        let Some(prefix) = self.run_exe_prefix() else { return self.console_choose_exe(window, cx) };
        let (paths, home) = (self.paths.clone(), self.home.clone());
        cx.spawn_in(window, async move |this, cx| {
            let list = cx.background_spawn(async move { offered(&paths, &home, &prefix) }).await;
            this.update_in(cx, |this, window, cx| this.console_run_exe_sheet(list, window, cx)).ok();
        })
        .detach();
    }

    /// The programs run before in a sheet, or the file browser when there are none.
    fn console_run_exe_sheet(&mut self, list: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if list.is_empty() {
            return self.console_choose_exe(window, cx);
        }
        let mut rows: Vec<Row> = list
            .iter()
            .enumerate()
            .map(|(i, p)| Row::action(SharedString::from(format!("run:{i}")), file_name(p)).icon(Icon::PlayArrow).desc(folder_of(p)))
            .collect();
        rows.push(Row::action("other", tr!("Other program…")).icon(Icon::FolderOpen));
        rows.push(Row::action("clear", tr!("Clear the list")).icon(Icon::DeleteOutline));
        let sheet = cx.new(|_| Sheet::new(tr!("Run a program in the prefix"), None, rows));
        let sub = cx.subscribe_in(&sheet, window, move |this, _, ev: &SheetEvent, window, cx| {
            let SheetEvent::Activate(id) = ev;
            this.console_layer.close();
            match id.as_ref() {
                "other" => this.console_choose_exe(window, cx),
                "clear" => this.clear_prefix_programs(cx),
                other => {
                    if let Some(path) = other.strip_prefix("run:").and_then(|n| n.parse::<usize>().ok()).and_then(|i| list.get(i)) {
                        this.run_exe(path.clone(), cx);
                    }
                }
            }
            cx.notify();
        });
        self.console_layer.open(&sheet, sub);
    }

    fn console_choose_exe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.console_pick_file(
            tr!("Run a program in the prefix"),
            vec!["exe".into(), "msi".into(), "bat".into()],
            window,
            cx,
            |this, path, cx| this.run_exe(path, cx),
        )
    }
}
