//! Download choices for a store extension's PC game. Desktop and console
//! share the same selection, trust check and confirmation.

use std::path::PathBuf;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{game_config, store_folders, CollectionGame, DataPaths};
use heronite_i18n::tr;
use heronite_wine::WineInstallation;

use super::settings_panel::logic::{display_wine_name, wine_to_value};
use super::{text_of, DialogEvent};
use crate::console::browser::PickKind;
use crate::console::kit::{self, u};
use crate::console::layers::{open_browser, HasLayer};
use crate::console::list::{ListNav, Outcome, Row, Value};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button, card_box, checkbox, row, tabs, ButtonKind};
use crate::ui::dialog::{dialog, title_of, DialogProps};
use crate::ui::fields::{choose_path, meta_text, new_input, paragraph, path_field, select_field};

/// Prefer a native build. Windows cannot launch a Linux download.
pub(crate) fn platforms_for(offered: &[String], linux: bool) -> Vec<&'static str> {
    ["linux", "windows"].into_iter().filter(|&p| (linux || p == "windows") && offered.iter().any(|s| s == p)).collect()
}

fn platform_name(platform: &str) -> &'static str {
    if platform == "linux" {
        "Linux"
    } else {
        "Windows"
    }
}

fn wine_index(list: &[WineInstallation], current: Option<&WineInstallation>) -> usize {
    current.and_then(|w| list.iter().position(|i| i.bin == w.bin).or_else(|| list.iter().position(|i| i.name == w.name))).unwrap_or(0)
}

pub(crate) struct Choice {
    pub folder: PathBuf,
    pub platform: &'static str,
    wine: Option<WineInstallation>,
}

impl Choice {
    pub fn save_wine(&self, paths: &DataPaths, app_name: &str) -> anyhow::Result<()> {
        if !cfg!(target_os = "linux") || self.platform != "windows" {
            return Ok(());
        }
        let home = crate::env::home().unwrap_or_default();
        let mut changes = Vec::new();
        if let Some(wine) = &self.wine {
            changes.push(("wineVersion".into(), wine_to_value(wine)));
        }
        let own = game_config::game_overrides(paths, app_name);
        if own.get("winePrefix").and_then(|v| v.as_str()).is_none_or(|p| p.trim().is_empty()) {
            let global = game_config::load_global(paths, &home);
            let dir = global
                .get("defaultWinePrefixDir")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| game_config::expand_tilde(s, &home))
                .unwrap_or_else(|| game_config::default_wine_prefix_dir(&home));
            // Use the stable, host-generated app name. The extension's title
            // is neither a safe path component nor unique across stores.
            changes.push(("winePrefix".into(), PathBuf::from(dir).join(app_name).display().to_string().into()));
        }
        game_config::set_game_settings(paths, app_name, &home, &changes)
    }
}

pub(crate) struct PcInstallDialog {
    title: String,
    source: String,
    platforms: Vec<&'static str>,
    platform: usize,
    folder: Entity<InputState>,
    wines: Vec<WineInstallation>,
    looking: bool,
    wine: usize,
    wine_open: bool,
    trusted: bool,
    on_confirm: Box<dyn Fn(Choice, &mut App)>,
    list: ListNav,
    layer: crate::console::Layer,
}

impl EventEmitter<DialogEvent> for PcInstallDialog {}

impl HasLayer for PcInstallDialog {
    fn layer_mut(&mut self) -> &mut crate::console::Layer {
        &mut self.layer
    }
}

fn folder_note() -> &'static str {
    tr!("Heronite creates a separate folder for this game inside the folder you choose.")
}

fn trust_label() -> &'static str {
    tr!("I trust this extension and the files it provides")
}

impl PcInstallDialog {
    pub fn new(
        paths: &DataPaths,
        game: &CollectionGame,
        source: String,
        platforms: Vec<&'static str>,
        on_confirm: impl Fn(Choice, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let home = crate::env::home().unwrap_or_default();
        let global = game_config::load_global(paths, &home);
        let folder = new_input(window, cx, &store_folders::default_dir(&global, &home), "");
        cx.subscribe(&folder, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let looking = cfg!(target_os = "linux") && platforms.contains(&"windows");
        if looking {
            let (paths, app) = (paths.clone(), game.app_name.clone());
            cx.spawn(async move |this, cx| {
                let (list, index) = cx
                    .background_spawn(async move {
                        let own = game_config::game_overrides(&paths, &app);
                        let current = own
                            .get("wineVersion")
                            .or_else(|| global.get("wineVersion"))
                            .and_then(|v| serde_json::from_value(v.clone()).ok());
                        let list = heronite_wine::list_installations(&paths);
                        let index = wine_index(&list, current.as_ref());
                        (list, index)
                    })
                    .await;
                this.update(cx, |this, cx| {
                    this.wines = list;
                    this.wine = index;
                    this.looking = false;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        Self {
            title: game.title.clone(),
            source,
            platforms,
            platform: 0,
            folder,
            wines: Vec::new(),
            looking,
            wine: 0,
            wine_open: false,
            trusted: false,
            on_confirm: Box::new(on_confirm),
            list: Default::default(),
            layer: Default::default(),
        }
    }

    fn uses_wine(&self) -> bool {
        cfg!(target_os = "linux") && self.platforms[self.platform] == "windows"
    }

    fn wine_label(&self) -> String {
        if self.looking {
            tr!("Looking for Wine and Proton…").into()
        } else if let Some(wine) = self.wines.get(self.wine) {
            display_wine_name(&wine.name)
        } else {
            tr!("No Wine or Proton found").into()
        }
    }

    fn folder(&self, cx: &App) -> PathBuf {
        PathBuf::from(game_config::expand_tilde(&text_of(&self.folder, cx), &crate::env::home().unwrap_or_default()))
    }

    fn ready(&self, cx: &App) -> bool {
        self.trusted && self.folder(cx).is_absolute() && !(self.uses_wine() && self.looking)
    }

    fn confirm(&self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let wine = if self.uses_wine() { self.wines.get(self.wine).cloned() } else { None };
        (self.on_confirm)(Choice { folder: self.folder(cx), platform: self.platforms[self.platform], wine }, cx);
        cx.emit(DialogEvent::Close);
    }

    fn notice(&self) -> String {
        tr!("The {source} extension supplies the download. Only install games from a source you trust.", source = self.source)
    }

    fn wine_field(&self, cx: &mut Context<Self>) -> Div {
        let options = self.wines.iter().enumerate().map(|(i, w)| (display_wine_name(&w.name).into(), i == self.wine)).collect();
        let field = select_field(
            "pc-install-wine",
            Some(tr!("Wine version")),
            self.wine_label(),
            self.wines.is_empty(),
            self.wine_open,
            options,
            cx,
            |this, _, cx| {
                this.wine_open = !this.wine_open;
                cx.notify();
            },
            |this, index, _, cx| {
                this.wine = index;
                this.wine_open = false;
                cx.notify();
            },
        );
        if self.wines.is_empty() && !self.looking {
            field.child(meta_text(tr!("You can download now. Install Wine or Proton before playing this Windows game.")))
        } else {
            field
        }
    }

    fn console_rows(&self, cx: &App) -> Vec<Row> {
        let names = self.platforms.iter().map(|p| platform_name(p).into()).collect();
        let mut rows = vec![
            Row::choice("platform", tr!("Platform"), names, self.platform).enabled(self.platforms.len() > 1).icon(Icon::Memory),
            Row::text("folder", tr!("Install folder"), text_of(&self.folder, cx)).icon(Icon::FolderOpen).desc(folder_note()),
        ];
        if self.uses_wine() {
            rows.push(if self.wines.is_empty() {
                Row::info("wine", tr!("Wine version"), self.wine_label())
            } else {
                let names = self.wines.iter().map(|w| display_wine_name(&w.name).into()).collect();
                Row::choice("wine", tr!("Wine version"), names, self.wine).icon(Icon::WineBar)
            });
        }
        rows.push(Row::toggle("trust", trust_label(), self.trusted));
        rows.push(Row::action("download", tr!("Download")).icon(Icon::Download).enabled(self.ready(cx)));
        rows.push(Row::action("cancel", tr!("Cancel")));
        rows
    }

    fn console_pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.folder(cx);
        open_browser(&mut self.layer, tr!("Install folder"), PickKind::Folder, Some(&start), window, cx, |this, p, window, cx| {
            this.folder.update(cx, |s, cx| s.set_value(p.display().to_string(), window, cx));
        });
    }
}

impl PadTarget for PcInstallDialog {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        let rows = self.console_rows(cx);
        match self.list.on_pad(pad, &rows) {
            Outcome::Changed(id, Value::Choice { index, .. }) if id == "platform" => self.platform = index,
            Outcome::Changed(id, Value::Choice { index, .. }) if id == "wine" => self.wine = index,
            Outcome::Changed(id, Value::Toggle(on)) if id == "trust" => self.trusted = on,
            Outcome::Activate(id) if id == "folder" => self.console_pick_folder(window, cx),
            Outcome::Activate(id) if id == "download" => self.confirm(cx),
            Outcome::Activate(id) if id == "cancel" => cx.emit(DialogEvent::Close),
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        self.layer
            .hints(cx)
            .unwrap_or_else(|| vec![hint(Btn::A, tr!("Select")), hint(Btn::LeftRight, tr!("Change")), hint(Btn::B, tr!("Cancel"))])
    }
}

impl Render for PcInstallDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = title_of(tr!("Install"), &self.title);
        if crate::console::active() {
            let rows = self.console_rows(cx);
            let list = self.list.render("console-pc-install", &rows, !self.layer.is_open());
            let body =
                div().flex().flex_col().flex_1().min_h_0().gap(u(12.)).child(kit::body_text(self.notice())).child(list.flex_1().min_h_0());
            return div().absolute().inset_0().child(kit::modal(title, 820., body)).children(self.layer.view()).into_any_element();
        }

        let weak = cx.weak_entity();
        let choices: Vec<_> = self.platforms.iter().enumerate().map(|(i, p)| (i, platform_name(p))).collect();
        let platform = tabs("pc-install-platform", &choices, self.platform, move |i, _, cx| {
            weak.update(cx, |this, cx| {
                this.platform = i;
                this.wine_open = false;
                cx.notify();
            })
            .ok();
        });
        let folder = path_field(
            "pc-install-folder",
            Some(tr!("Install folder")),
            &self.folder,
            false,
            false,
            cx.listener(|_, _, window, cx| {
                choose_path(window, cx, true, tr!("Select install path"), |this: &mut Self, p, window, cx| {
                    this.folder.update(cx, |s, cx| s.set_value(p, window, cx));
                    cx.notify();
                });
            }),
        );
        let folder_note = if self.folder(cx).is_absolute() {
            meta_text(folder_note())
        } else {
            meta_text(tr!("Choose an absolute path for the install folder.")).text_color(theme::danger_text())
        };
        let options = card_box()
            .py(px(14.))
            .gap(px(12.))
            .child(row(tr!("Platform"), None, platform))
            .children(self.uses_wine().then(|| self.wine_field(cx)))
            .child(div().flex().flex_col().gap(px(6.)).child(folder).child(folder_note));
        let body = div().flex().flex_col().gap(px(12.)).child(options).child(paragraph(self.notice())).child(
            checkbox("pc-install-trust", self.trusted, trust_label()).on_click(cx.listener(|this, _, _, cx| {
                this.trusted = !this.trusted;
                cx.notify();
            })),
        );
        let footer = div()
            .flex()
            .gap(px(10.))
            .child(
                button("pc-install-cancel", ButtonKind::Ghost, tr!("Cancel"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))),
            )
            .child(action_button(
                "pc-install-download",
                ButtonKind::Primary,
                tr!("Download"),
                self.ready(cx),
                cx.listener(|this, _, _, cx| this.confirm(cx)),
            ));
        let weak = cx.weak_entity();
        dialog(
            DialogProps::new("pc-install", Icon::Download, title, 600.),
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                weak.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn native_first_and_only_platforms_the_store_offers() {
        let both = ["windows".into(), "linux".into()];
        assert_eq!(platforms_for(&both, true), ["linux", "windows"]);
        assert_eq!(platforms_for(&both, false), ["windows"]);
        assert_eq!(platforms_for(&both[..1], true), ["windows"]);
        assert!(platforms_for(&both[1..], false).is_empty());
        assert!(platforms_for(&["unknown".into()], true).is_empty());
    }

    fn runner(bin: &str) -> WineInstallation {
        WineInstallation { bin: bin.into(), name: "GE-Proton".into(), kind: "proton".into(), ..Default::default() }
    }

    #[test]
    fn preselects_the_configured_runner_even_when_names_match() {
        let list = [runner("/one/proton"), runner("/two/proton")];
        assert_eq!(wine_index(&list, Some(&list[1])), 1);
        assert_eq!(wine_index(&list, Some(&runner("/old/proton"))), 0);
        assert_eq!(wine_index(&list, None), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_windows_choice_keeps_an_existing_prefix_and_a_native_choice_leaves_settings_alone() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let name = "ext-example-1";
        let wine = runner("/two/proton");
        let mut choice = Choice { folder: dir.path().into(), platform: "linux", wine: Some(wine.clone()) };
        choice.save_wine(&paths, name).unwrap();
        assert!(!paths.game_config(name).exists());
        game_config::set_game_setting(&paths, name, "/home/u", "winePrefix", "/games/existing".into()).unwrap();
        choice.platform = "windows";
        choice.save_wine(&paths, name).unwrap();
        let saved = game_config::game_overrides(&paths, name);
        assert_eq!(saved["winePrefix"], "/games/existing");
        assert_eq!(saved["wineVersion"], wine_to_value(&wine));
    }
}
