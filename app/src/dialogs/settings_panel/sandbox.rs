use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_launch::sandbox::filesystem::{Access, AdditionalPath, FilesystemPolicy, Resource};
use heronite_launch::sandbox::{self, Exception, Owner, Sandbox};
use heronite_launch::settings::GameSettings;
use serde_json::Value;

use super::logic::RunKind;
use super::parts::{column, heading, help, hint, rows};
use super::SettingsPanel;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::toggle;
use crate::ui::fields::{choose_path, dismissible_select_field};
use crate::ui::icon;

/// What an exception is for and what it costs.
pub(super) fn exception_text(e: Exception) -> (&'static str, &'static str, &'static str) {
    match e {
        Exception::Network => (
            tr!("Internet and local network"),
            tr!("For online games, activations and launchers that sign in."),
            tr!("The game can send data it can read over the internet or to devices on your local network."),
        ),
        Exception::GameFolder => (
            tr!("Write to the game's folder"),
            tr!("For games that save, update or keep settings in their own folder."),
            tr!("The game can change or delete files in its install folder, including saved games and other data."),
        ),
        Exception::SharedFolders => (
            tr!("Folders visible to Proton"),
            tr!("Give Proton games write access to the folders chosen in Compatibility."),
            tr!("The game can change or delete files in these shared folders. Share only folders it needs."),
        ),
        Exception::Devices => (
            tr!("Every device"),
            tr!("For VR headsets, wheels, webcams and controllers plugged in while playing."),
            tr!("The game can use connected devices such as cameras and controllers. Input devices may expose what you type."),
        ),
    }
}

impl SettingsPanel {
    /// Looks at bubblewrap off the UI thread (it runs it once).
    pub(super) fn load_sandbox_host(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let state = cx.background_spawn(async move { sandbox::unavailable(&heronite_launch::SystemProbe) }).await;
            this.update(cx, |this, cx| {
                this.sandbox_host = Some(state);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn sandbox(&self) -> Sandbox {
        Sandbox::from_map(&self.settings)
    }

    fn set_sandbox(&mut self, value: Sandbox, cx: &mut Context<Self>) {
        if self.facts().is_none() {
            return self.set(sandbox::KEY, value.to_value(), cx);
        }
        let previous = self.sandbox().to_value();
        let next = value.to_value();
        for (key, v) in next.as_object().expect("sandbox object") {
            if previous.get(key) != Some(v) {
                self.sandbox_local.insert(key.clone(), v.clone());
            }
        }
        self.settings.insert(sandbox::KEY.into(), next);
        self.queue.push((sandbox::KEY.into(), Value::Object(self.sandbox_local.clone())));
        self.flush(cx);
        cx.notify();
    }

    fn inherit_sandbox(&mut self, cx: &mut Context<Self>) {
        let global = heronite_data::game_config::load_global(&self.paths, &self.home);
        self.sandbox_local.clear();
        self.settings.insert(sandbox::KEY.into(), Sandbox::from_map(&global).to_value());
        self.queue.push((sandbox::KEY.into(), Value::Object(Default::default())));
        self.flush(cx);
        cx.notify();
    }

    /// Flips the sandbox (`None`) or one of its exceptions.
    pub(super) fn toggle_sandbox(&mut self, exception: Option<Exception>, cx: &mut Context<Self>) {
        let s = self.sandbox();
        if exception == Some(Exception::GameFolder) {
            let key = sandbox::filesystem::KEY;
            let mut policy = FilesystemPolicy::from_value(self.settings.get(key));
            let writable = policy.installation_access(s.game_folder) == Access::ReadWrite;
            // Fold the old dropdown setting into the switch on first edit.
            if policy.access(Resource::GameInstallation) != Access::ReadOnly {
                policy.set_access(Resource::GameInstallation, Access::ReadOnly);
                let value = policy.to_value();
                self.settings.insert(key.into(), value.clone());
                self.queue.push((key.into(), value));
                if self.facts().is_some() {
                    self.sandbox_local.insert(Exception::GameFolder.key().into(), Value::Bool(!writable));
                }
            }
            self.set_sandbox(s.with(Exception::GameFolder, !writable), cx);
            self.flush(cx);
            return;
        }
        let s = match exception {
            None => Sandbox { enabled: !s.enabled, ..s },
            Some(e) => s.with(e, !s.allows(e)),
        };
        self.set_sandbox(s, cx);
    }

    /// The folder the game sees as its home.
    pub(super) fn sandbox_home(&self) -> Option<String> {
        let f = self.facts()?;
        if self.sandbox().system_home {
            return Some(self.home.clone());
        }
        Some(match f.run_kind {
            RunKind::Native => sandbox::private_home(&self.paths, Owner::Game(&f.app_name)),
            _ => {
                let prefix = GameSettings::from_map(&self.settings, &self.home).wine_prefix;
                sandbox::private_home(&self.paths, Owner::Prefix(&prefix))
            }
        })
    }

    /// The other games of this game's prefix (Windows games).
    pub(super) fn prefix_neighbours(&self) -> usize {
        let Some(f) = self.facts().filter(|f| f.run_kind == RunKind::Wine) else { return 0 };
        let prefix = GameSettings::from_map(&self.settings, &self.home).wine_prefix;
        let prefix = prefix.trim_end_matches('/');
        self.prefix_list
            .iter()
            .flatten()
            .find(|p| p.path.to_string_lossy().trim_end_matches('/') == prefix)
            .map_or(0, |p| p.games.iter().filter(|g| **g != f.app_name).count())
    }

    pub(super) fn sandbox_tab(&mut self, cx: &mut Context<Self>) -> Div {
        if self.facts().is_some_and(|f| matches!(f.run_kind, RunKind::Steam | RunKind::SteamDirect)) {
            return column().child(
                rows()
                    .child(hint(tr!("Steam launches this game through its own client. This launch runs outside Heronite's sandbox.")))
                    .card(),
            );
        }
        let s = self.sandbox();
        let global = self.facts().is_none();
        let unavailable = self.sandbox_host.clone().flatten().filter(|_| s.enabled);
        let disabled = !s.enabled || unavailable.is_some();
        let policy = FilesystemPolicy::from_value(self.settings.get(sandbox::filesystem::KEY));
        let mut card = rows().child(self.sandbox_switch(
            "sandbox",
            tr!("Sandbox game launches"),
            tr!("Run games with restricted access to files, the network and devices."),
            s.enabled,
            false,
            None,
            |this, cx| this.toggle_sandbox(None, cx),
            cx,
        ));
        let state = if unavailable.is_some() {
            tr!("Unavailable")
        } else if s.enabled {
            tr!("Enabled")
        } else {
            tr!("Disabled")
        };
        card = card.field_help(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().text_size(px(12.)).text_color(theme::text_dim()).child(tr!("Game isolation status")))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(if unavailable.is_some() { theme::accent() } else { theme::text_primary() })
                        .child(state.to_string()),
                ),
            vec![help(tr!("When enabled, this game's launch is stopped with an error if the operating system cannot create its sandbox."))],
        );
        if let Some(why) = &unavailable {
            card = card.child(warning(why));
        }
        let mut col = column().child(card.card());
        if global {
            col = col
                .child(hint(tr!("Games inherit these settings unless overridden. Steam launches its games outside Heronite's sandbox.")));
        } else {
            col = col.child(self.outline_button("sandbox-inherit", tr!("Use global sandbox switches"), true, cx, |this, _, cx| {
                this.inherit_sandbox(cx);
            }));
        }
        if unavailable.is_some() {
            col = col.child(hint(tr!(
                "Install bubblewrap from your distribution: sudo pacman -S bubblewrap · sudo apt install bubblewrap · sudo dnf install bubblewrap"
            )));
        }

        col = col.child(self.sandbox_advanced_header(cx));
        if self.sandbox_advanced_open {
            let mut exceptions = rows().child(self.home_switch(disabled, cx));
            let native = self.facts().is_some_and(|f| f.run_kind == RunKind::Native);
            for e in Exception::ALL {
                let (label, description, risk) = exception_text(e);
                let on =
                    if e == Exception::GameFolder { policy.installation_access(s.game_folder) == Access::ReadWrite } else { s.allows(e) };
                exceptions = exceptions.child(self.sandbox_switch(
                    exception_id(e),
                    label,
                    description,
                    on,
                    disabled || (native && e == Exception::SharedFolders),
                    Some((Icon::InfoOutlined, risk)),
                    move |this, cx| this.toggle_sandbox(Some(e), cx),
                    cx,
                ));
            }
            col = col.child(exceptions.card());
            if !global {
                col = col.child(self.sandbox_paths(&policy, disabled, cx));
            }
            col = col.child(self.additional_paths(&policy, disabled, cx));
        }
        let neighbours = self.prefix_neighbours();
        if s.enabled && neighbours > 0 {
            col = col.child(hint(&trn!(
                neighbours,
                "Another game uses this prefix. What this game installs in it reaches that game, which runs outside the sandbox unless it is on there too. A prefix of its own keeps it apart.",
                "{n} other games use this prefix. What this game installs in it reaches them, and they run outside the sandbox unless it is on for them too. A prefix of its own keeps it apart."
            )));
        }
        col.child(div().px(px(6.)).pt(px(8.)).child(help(tr!(
            "Outside the sandbox, as before: your scripts before and after launch, cloud saves and the store's own tools (legendary, gogdl, nile)."
        ))))
    }

    fn sandbox_advanced_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("sandbox-advanced-toggle")
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(6.))
            .py(px(8.))
            .cursor_pointer()
            .child(icon(if self.sandbox_advanced_open { Icon::FaChevronDown } else { Icon::ChevronRight }, px(12.), theme::text_dim()))
            .child(heading(tr!("Advanced sandbox settings")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sandbox_advanced_open = !this.sandbox_advanced_open;
                this.sandbox_path_open = None;
                cx.notify();
            }))
    }

    fn home_switch(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let on = self.sandbox().system_home;
        let tooltip = if on {
            (
                Icon::Warning,
                tr!("The game and its sandboxed processes can read and modify files throughout your system home directory, including personal files and credentials."),
            )
        } else {
            (Icon::InfoOutlined, tr!("The sandbox stores the game's home separately from your system home directory."))
        };
        self.sandbox_switch(
            "sandbox-system-home",
            tr!("Use system home directory"),
            tr!("Off uses the game's private home directory."),
            on,
            disabled,
            Some(tooltip),
            |this, cx| {
                let s = this.sandbox();
                this.set_sandbox(Sandbox { system_home: !s.system_home, ..s }, cx);
            },
            cx,
        )
    }

    fn open_sandbox_path(&mut self, path: String, create: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let path = std::path::Path::new(&path);
                    if create {
                        std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
                    }
                    let dir = if path.is_file() {
                        path.parent().ok_or_else(|| tr!("The file has no parent folder.").to_string())?
                    } else if path.is_dir() {
                        path
                    } else {
                        return Err(tr!("This path does not exist yet.").to_string());
                    };
                    #[cfg(target_os = "linux")]
                    {
                        use std::process::Command;
                        let status = Command::new("gio")
                            .arg("open")
                            .arg(dir)
                            .output()
                            .and_then(|out| {
                                if out.status.success() {
                                    Ok(out)
                                } else {
                                    Err(std::io::Error::other("gio could not open the folder"))
                                }
                            })
                            .or_else(|_| Command::new("xdg-open").arg(dir).output())
                            .map_err(|e| e.to_string())?;
                        if !status.status.success() {
                            return Err(String::from_utf8_lossy(&status.stderr).trim().to_string());
                        }
                        Ok(())
                    }
                    #[cfg(not(target_os = "linux"))]
                    heronite_platform::shell::open(dir).map_err(|e| e.to_string())
                })
                .await;
            if let Err(err) = result {
                this.update(cx, |this, cx| {
                    this.notice = Some(super::Notice { text: tr!("Could not open the folder: {err}", err = err).into(), error: true });
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn sandbox_paths(&self, policy: &FilesystemPolicy, disabled: bool, cx: &mut Context<Self>) -> Div {
        let s = self.sandbox();
        let mut paths = rows();
        for (resource, label, locations) in self.filesystem_resources() {
            let access = match resource {
                Resource::GameInstallation => policy.installation_access(s.game_folder),
                Resource::GameHome if s.system_home => Access::ReadWrite,
                _ => policy.access(resource),
            };
            let create = resource == Resource::GameHome && !s.system_home && !disabled && access != Access::Denied;
            let mut links = div().flex().min_w_0().gap(px(6.)).text_size(px(12.)).text_color(theme::text_dim());
            if resource == Resource::Temporary {
                links = links.child(
                    div()
                        .id("sandbox-temporary")
                        .truncate()
                        .child(tr!("/tmp (private)"))
                        .tooltip(crate::ui::tooltip(tr!("This temporary folder exists only inside the running sandbox."))),
                );
            } else if locations.is_empty() {
                links = links.child(tr!("Unavailable"));
            } else {
                for (index, path) in locations.into_iter().enumerate() {
                    links = links.child(
                        div()
                            .id(SharedString::from(format!("sandbox-path-{}-{index}", resource.key())))
                            .min_w_0()
                            .truncate()
                            .text_color(theme::accent())
                            .cursor_pointer()
                            .hover(|d| d.text_color(theme::accent_overlay()))
                            .child(path.clone())
                            .tooltip(crate::ui::tooltip(path.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_sandbox_path(path.clone(), create, cx))),
                    );
                }
            }
            paths = paths.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .py(px(5.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().text_size(px(13.)).text_color(theme::text_primary()).child(label))
                            .child(links),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_right()
                            .text_size(px(12.))
                            .text_color(theme::text_dim())
                            .child(heronite_i18n::tr(access.label())),
                    ),
            );
        }
        column()
            .child(heading(tr!("Sandbox paths")))
            .when(disabled, |d| d.child(help(tr!("These permissions apply when the sandbox is enabled and available."))))
            .child(paths.card())
    }

    fn additional_paths(&mut self, policy: &FilesystemPolicy, disabled: bool, cx: &mut Context<Self>) -> Div {
        let mut extras = rows();
        for (index, entry) in policy.additional_paths.iter().enumerate() {
            let current = entry.access;
            let options = [Access::Denied, Access::ReadOnly, Access::ReadWrite]
                .into_iter()
                .map(|a| (SharedString::from(a.label()), a == current))
                .collect();
            let id = format!("sandbox.fs.additional.{index}");
            let menu_open = self.sandbox_path_open == Some(index);
            let field = dismissible_select_field(
                &id,
                current.label(),
                disabled,
                menu_open,
                options,
                cx,
                move |this, _, cx| {
                    this.sandbox_path_open = if menu_open { None } else { Some(index) };
                    cx.notify();
                },
                move |this, option, _, cx| {
                    this.sandbox_path_open = None;
                    cx.notify();
                    let mut current = FilesystemPolicy::from_value(this.settings.get(heronite_launch::sandbox::filesystem::KEY));
                    if let Some(path) = current.additional_paths.get_mut(index) {
                        path.access = [Access::Denied, Access::ReadOnly, Access::ReadWrite][option];
                    }
                    this.set(heronite_launch::sandbox::filesystem::KEY, current.to_value(), cx);
                },
            );
            let remove = self.outline_button("sandbox-fs-remove", tr!("Remove"), !disabled, cx, move |this, _, cx| {
                let mut current = FilesystemPolicy::from_value(this.settings.get(heronite_launch::sandbox::filesystem::KEY));
                if index < current.additional_paths.len() {
                    current.additional_paths.remove(index);
                    this.set(heronite_launch::sandbox::filesystem::KEY, current.to_value(), cx);
                }
            });
            extras = extras.field(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div().flex_1().min_w_0().text_size(px(13.)).text_color(theme::text_primary()).truncate().child(entry.path.clone()),
                    )
                    .child(div().w(px(148.)).child(field))
                    .child(remove),
            );
        }

        let add_file = self.outline_button("sandbox-fs-add-file", tr!("Add file"), !disabled, cx, |_this, window, cx| {
            choose_path(window, cx, false, tr!("Choose a file to share with this game"), |this, path, _, cx| {
                this.add_filesystem_path(path, cx);
            });
        });
        let add_folder = self.outline_button("sandbox-fs-add-folder", tr!("Add folder"), !disabled, cx, |_this, window, cx| {
            choose_path(window, cx, true, tr!("Choose a folder to share with this game"), |this, path, _, cx| {
                this.add_filesystem_path(path, cx);
            });
        });
        let restore = self.outline_button("sandbox-fs-restore", tr!("Restore defaults"), !disabled, cx, |this, _, cx| {
            let mut policy = FilesystemPolicy::default();
            policy.additional_paths.clear();
            this.set(heronite_launch::sandbox::filesystem::KEY, policy.to_value(), cx);
        });
        let mut content = column().child(heading(tr!("Additional paths")));
        if policy.additional_paths.is_empty() {
            extras = extras.child(help(tr!("No additional files or folders are shared with this game.")));
        }
        content = content.child(extras.card()).child(div().flex().gap(px(8.)).child(add_file).child(add_folder).child(restore));
        content
    }

    fn add_filesystem_path(&mut self, path: String, cx: &mut Context<Self>) {
        let Ok(path) = std::fs::canonicalize(&path) else {
            self.notice = Some(super::Notice { text: tr!("That path is unavailable or cannot be resolved.").into(), error: true });
            cx.notify();
            return;
        };
        let path = path.to_string_lossy().into_owned();
        let mut policy = FilesystemPolicy::from_value(self.settings.get(heronite_launch::sandbox::filesystem::KEY));
        if policy.additional_paths.iter().any(|p| p.path == path) {
            self.notice = Some(super::Notice { text: tr!("That path has already been added.").into(), error: true });
            cx.notify();
            return;
        }
        policy.additional_paths.push(AdditionalPath { path, access: Access::ReadOnly });
        self.notice = None;
        self.set(heronite_launch::sandbox::filesystem::KEY, policy.to_value(), cx);
    }

    fn filesystem_resources(&self) -> Vec<(Resource, &'static str, Vec<String>)> {
        use std::path::Path;

        let Some(facts) = self.facts() else { return Vec::new() };
        let settings = GameSettings::from_map(&self.settings, &self.home);
        let game_dir = facts.game.as_ref().and_then(|g| {
            g.game
                .install
                .install_path
                .as_deref()
                .filter(|p| !p.is_empty())
                .or_else(|| g.game.install.executable.as_deref().and_then(|p| Path::new(p).parent()?.to_str()))
        });
        let paths =
            |path: Option<&str>| -> Vec<String> { path.filter(|p| Path::new(p).is_absolute()).map(str::to_owned).into_iter().collect() };
        let home = self.sandbox_home();
        let home_child = |name| -> Vec<String> {
            home.as_deref()
                .filter(|p| Path::new(p).is_absolute())
                .map(|p| Path::new(p).join(name).to_string_lossy().into_owned())
                .into_iter()
                .collect()
        };
        let mut resources = vec![
            (Resource::GameInstallation, tr!("Game installation"), paths(game_dir)),
            (Resource::GameHome, tr!("Home folder"), paths(home.as_deref())),
            (Resource::GameSaves, tr!("Saves folder (if used)"), home_child("Saves")),
            (Resource::GameConfig, tr!("Game configuration"), home_child(".config")),
            (Resource::GameData, tr!("Game data"), home_child(".local/share")),
            (Resource::GameCache, tr!("Game cache"), home_child(".cache")),
            (Resource::Temporary, tr!("Temporary files"), Vec::new()),
            (Resource::SystemLibraries, tr!("System libraries"), ["/usr", "/etc", "/opt", "/nix"].into_iter().map(str::to_owned).collect()),
        ];
        if facts.run_kind != RunKind::Native {
            resources.insert(3, (Resource::WinePrefix, tr!("Wine prefix"), paths(Some(&settings.wine_prefix))));
            resources.insert(4, (Resource::Runtime, tr!("Selected runtime"), paths(Some(&settings.wine_version.bin))));
        }
        resources
    }

    fn sandbox_switch(
        &self,
        id: &'static str,
        label: &str,
        about: &str,
        on: bool,
        disabled: bool,
        info: Option<(Icon, &str)>,
        on_toggle: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().text_size(px(14.)).text_color(theme::text_primary()).child(label.to_string()))
                    .when_some(info, |d, (symbol, text)| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("{id}-risk")))
                                .child(icon(
                                    symbol,
                                    px(13.),
                                    if matches!(symbol, Icon::Warning) { theme::accent() } else { theme::text_muted() },
                                ))
                                .tooltip(crate::ui::tooltip(text.to_string())),
                        )
                    }),
            )
            .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_dim()).child(about.to_string()));
        let row = div()
            .id(id)
            .relative()
            .children(crate::ui::find::flash(label, 6.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .py(px(11.))
            .child(text)
            .child(div().flex_none().child(toggle(SharedString::from(format!("{id}-sw")), on, disabled)));
        match disabled {
            true => row.opacity(0.4).cursor_not_allowed().into_any_element(),
            false => row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| on_toggle(this, cx))).into_any_element(),
        }
    }
}

pub(super) fn exception_id(e: Exception) -> &'static str {
    match e {
        Exception::Network => "sandbox-network",
        Exception::GameFolder => "sandbox-game-folder",
        Exception::SharedFolders => "sandbox-shared-folders",
        Exception::Devices => "sandbox-devices",
    }
}

fn warning(text: &str) -> Div {
    div().flex().items_start().gap(px(8.)).py(px(11.)).child(div().flex_none().child(icon(Icon::Warning, px(15.), theme::accent()))).child(
        div()
            .flex_1()
            .min_w_0()
            .whitespace_normal()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme::accent())
            .child(text.to_string()),
    )
}
