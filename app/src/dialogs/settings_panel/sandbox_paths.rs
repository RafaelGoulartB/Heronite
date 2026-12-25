use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::sandbox::filesystem::{Access, AdditionalPath, FilesystemPolicy, Resource, KEY as FILESYSTEM};
use heronite_launch::settings::GameSettings;

use super::logic::RunKind;
use super::parts::{column, heading, help, rows};
use super::SettingsPanel;
use crate::theme;
use crate::ui::fields::{choose_path, dismissible_select_field};

impl SettingsPanel {
    pub(super) fn open_sandbox_path(&mut self, path: String, create: bool, cx: &mut Context<Self>) {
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

    pub(super) fn sandbox_paths(&self, policy: &FilesystemPolicy, disabled: bool, cx: &mut Context<Self>) -> Div {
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
                    .child(div().flex_none().text_right().text_size(px(12.)).text_color(theme::text_dim()).child(access_label(access))),
            );
        }
        column()
            .child(heading(tr!("Sandbox paths")))
            .when(disabled, |d| d.child(help(tr!("These permissions apply when the sandbox is enabled and available."))))
            .child(paths.card())
    }

    pub(super) fn additional_paths(&mut self, policy: &FilesystemPolicy, disabled: bool, cx: &mut Context<Self>) -> Div {
        let mut extras = rows();
        let disabled = disabled || policy.error().is_some();
        for (index, entry) in policy.additional_paths.iter().enumerate() {
            let current = entry.access;
            let options = [Access::Denied, Access::ReadOnly, Access::ReadWrite]
                .into_iter()
                .map(|a| (SharedString::from(access_label(a)), a == current))
                .collect();
            let id = format!("sandbox.fs.additional.{index}");
            let menu_open = self.sandbox_path_open == Some(index);
            let field = dismissible_select_field(
                &id,
                access_label(current),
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
                    let mut current = FilesystemPolicy::from_value(this.settings.get(FILESYSTEM));
                    if let Some(path) = current.additional_paths.get_mut(index) {
                        path.access = [Access::Denied, Access::ReadOnly, Access::ReadWrite][option];
                    }
                    this.set(FILESYSTEM, current.to_value(), cx);
                },
            );
            let remove = self.outline_button(("sandbox-fs-remove", index), tr!("Remove"), !disabled, cx, move |this, _, cx| {
                let mut current = FilesystemPolicy::from_value(this.settings.get(FILESYSTEM));
                if index < current.additional_paths.len() {
                    current.additional_paths.remove(index);
                    this.set(FILESYSTEM, current.to_value(), cx);
                }
            });
            extras = extras.field(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .id(("sandbox-fs-path", index))
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .text_color(theme::text_primary())
                            .truncate()
                            .child(entry.path.clone())
                            .tooltip(crate::ui::tooltip(entry.path.clone())),
                    )
                    .child(div().flex_none().w(px(200.)).child(field))
                    .child(remove),
            );
        }

        let add_file = self.outline_button("sandbox-fs-add-file", tr!("Add file"), !disabled, cx, |_this, window, cx| {
            choose_path(window, cx, false, tr!("Choose a file"), |this, path, _, cx| {
                this.add_filesystem_path(path, cx);
            });
        });
        let add_folder = self.outline_button("sandbox-fs-add-folder", tr!("Add folder"), !disabled, cx, |_this, window, cx| {
            choose_path(window, cx, true, tr!("Choose a folder"), |this, path, _, cx| {
                this.add_filesystem_path(path, cx);
            });
        });
        let restore = self.outline_button(
            "sandbox-fs-restore",
            tr!("Reset filesystem permissions"),
            self.settings.contains_key(FILESYSTEM),
            cx,
            |this, _, cx| this.inherit_filesystem(cx),
        );
        let mut content = column().child(heading(tr!("Additional paths")));
        if policy.additional_paths.is_empty() {
            extras = extras.child(help(tr!("No additional paths are configured.")));
        }
        content = content.child(extras.card()).child(div().flex().gap(px(8.)).child(add_file).child(add_folder).child(restore));
        content
    }

    fn add_filesystem_path(&mut self, path: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let path = cx
                .background_spawn(async move { std::fs::canonicalize(path).ok().and_then(|p| p.into_os_string().into_string().ok()) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(path) = path {
                    this.save_filesystem_path(path, cx);
                } else {
                    this.notice = Some(super::Notice { text: tr!("That path is unavailable or cannot be resolved.").into(), error: true });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn inherit_filesystem(&mut self, cx: &mut Context<Self>) {
        self.sandbox_path_open = None;
        if let Some(value) = self.inherited.as_ref().and_then(|base| base.get(FILESYSTEM)).cloned() {
            self.settings.insert(FILESYSTEM.into(), value);
        } else {
            self.settings.remove(FILESYSTEM);
        }
        self.queue.push((FILESYSTEM.into(), serde_json::Value::Null));
        self.flush(cx);
        self.refresh_preview(cx);
        cx.notify();
    }

    fn save_filesystem_path(&mut self, path: String, cx: &mut Context<Self>) {
        let mut policy = FilesystemPolicy::from_value(self.settings.get(FILESYSTEM));
        if policy.error().is_some() {
            return;
        }
        if policy.additional_paths.iter().any(|p| p.path == path) {
            self.notice = Some(super::Notice { text: tr!("That path has already been added.").into(), error: true });
            cx.notify();
            return;
        }
        policy.additional_paths.push(AdditionalPath { path, access: Access::ReadOnly });
        self.notice = None;
        self.set(FILESYSTEM, policy.to_value(), cx);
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
}

fn access_label(access: Access) -> &'static str {
    match access {
        Access::Denied => tr!("Denied"),
        Access::ReadOnly => tr!("Read-only"),
        Access::ReadWrite => tr!("Read/write"),
    }
}
