use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::util::file_size_local;
use heronite_i18n::tr;
use serde_json::Value;

use super::{file_note, itch_platform_items, language_name, platform_name, text_of, StoreInstallDialog};
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::services::downloads::Store;
use crate::theme;
use crate::ui::controls::{action_button, button, caption, card, card_box, checkbox, error_box, tabs, ButtonKind};
use crate::ui::dialog::{dialog, title_of, DialogProps};
use crate::ui::fields::{choose_path, labeled, meta_text, path_field, select_field, select_menu_field, SelectOption};
use crate::ui::icon;

impl StoreInstallDialog {
    fn size_row(&self) -> Div {
        let cell = |ic: Icon, label: &str, value: String| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(ic, px(16.), theme::text_primary()))
                .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(format!("{label}:")))
                .child(div().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(value))
        };
        let mut row = div().flex().flex_wrap().gap_x(px(28.)).gap_y(px(6.));
        if self.use_local_zip() {
            if self.zip_programs().is_some() {
                row = row.child(cell(Icon::FaHardDrive, tr!("Install size"), file_size_local(self.disk_bytes())));
            }
        } else if self.info.is_some() {
            row = row.child(cell(Icon::Download, tr!("Download size"), file_size_local(self.download_bytes()))).child(cell(
                Icon::FaHardDrive,
                tr!("Install size"),
                file_size_local(self.disk_bytes()),
            ));
        } else if let Some(err) = &self.info_error {
            row = row.child(error_box(err.lines().next().unwrap_or("").to_string()));
        } else {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(Icon::FaSpinner, px(16.), theme::text_primary()))
                    .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("Getting download and install size..."))),
            );
        }
        row
    }

    fn space_line(&self) -> Option<Div> {
        let space = self.space.as_ref()?;
        let after = self.free_after_queue()? - self.disk_bytes();
        let enough = self.info.is_none() || after >= 0.;
        let mut line = div()
            .text_size(px(13.))
            .text_color(theme::text_muted())
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .child(tr!("Space available: {space}", space = space.message));
        if self.reserved > 0 {
            line = line.child(tr!("({size} for the download queue)", size = file_size_local(self.reserved as f64)));
        }
        if self.info.is_some() && enough {
            line = line.child(tr!(" - After install: {size}", size = file_size_local(after)));
        }
        if !space.writable {
            line = line.child(div().text_color(theme::caution_text()).child(tr!("Warning: path might not be writable.")));
        }
        if !enough {
            line = line.child(div().text_color(theme::caution_text()).child(tr!("(Not enough disk space)")));
        }
        Some(line)
    }

    fn choice_row(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if self.store != Store::Gog {
            return None;
        }
        let platforms: Vec<(SharedString, bool)> = self.platforms.iter().map(|p| (platform_name(p).into(), *p == self.platform)).collect();
        let platform = select_field(
            "store-platform",
            Some(tr!("Platform:")),
            platform_name(&self.platform),
            self.platforms.len() < 2,
            self.platform_open,
            platforms,
            cx,
            |this: &mut Self, _, cx| {
                this.platform_open = !this.platform_open;
                this.language_open = false;
                this.build_open = false;
                cx.notify();
            },
            |this: &mut Self, i, _, cx| {
                this.platform_open = false;
                this.set_platform(i, cx);
                cx.notify();
            },
        );
        let languages = self.languages().to_vec();
        let current: SharedString = if self.info.is_some() {
            language_name(&self.language).into()
        } else if self.info_error.is_some() {
            "".into()
        } else {
            tr!("Loading…").into()
        };
        let options: Vec<(SharedString, bool)> = languages.iter().map(|l| (language_name(l).into(), *l == self.language)).collect();
        let language = select_field(
            "store-language",
            Some(tr!("Language:")),
            current,
            languages.len() < 2,
            self.language_open,
            options,
            cx,
            |this: &mut Self, _, cx| {
                this.language_open = !this.language_open;
                this.platform_open = false;
                this.build_open = false;
                cx.notify();
            },
            move |this: &mut Self, i, _, cx| {
                if let Some(l) = languages.get(i) {
                    this.language = l.clone();
                }
                this.language_open = false;
                cx.notify();
            },
        );
        Some(div().flex().gap(px(12.)).child(platform.flex_1().min_w_0()).child(language.flex_1().min_w_0()))
    }

    fn version_row(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if self.store != Store::Gog || self.builds.is_empty() {
            return None;
        }
        let picked = self.build_index();
        let options: Vec<SelectOption> = self
            .builds
            .iter()
            .enumerate()
            .map(|(i, b)| SelectOption {
                label: b.label().into(),
                selected: i == picked,
                note: if i == 0 {
                    Some(tr!("Latest").into())
                } else {
                    (!b.date.is_empty())
                        .then(|| heronite_data::text::format_timestamp(&b.date, heronite_data::text::DateLocale::current()).into())
                },
                ..Default::default()
            })
            .collect();
        let current = self.builds.get(picked).map(|b| b.label()).unwrap_or_default();
        let current = if picked == 0 { tr!("{version} (latest)", version = current) } else { current };
        let select = select_menu_field(
            "store-build",
            Some(tr!("Version:")),
            current,
            self.builds.len() < 2,
            self.build_open,
            options,
            None,
            cx,
            |this: &mut Self, _, cx| {
                this.build_open = !this.build_open;
                this.platform_open = false;
                this.language_open = false;
                cx.notify();
            },
            |this: &mut Self, i, _, cx| {
                this.build_open = false;
                this.set_build(i, cx);
                cx.notify();
            },
        );
        let mut col = div().flex().flex_col().gap(px(6.)).child(select);
        if self.build.is_some() {
            col = col.child(meta_text(tr!(
                "An older version is not updated automatically. To get the newest one later, choose \"Update to the latest version\" in the game's menu."
            )));
        }
        Some(col)
    }

    /// itch.io: which of the game's files to install, when it has several.
    fn file_row(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if self.files.len() < 2 {
            return None;
        }
        let picked = self.file_index();
        let options: Vec<SelectOption> = self
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| SelectOption {
                label: f.name.clone().into(),
                selected: i == picked,
                note: Some(file_note(f).into()),
                ..Default::default()
            })
            .collect();
        let current = self.files.get(picked).map(|f| f.name.clone()).unwrap_or_default();
        let select = select_menu_field(
            "store-file",
            Some(tr!("File:")),
            current,
            false,
            self.file_open,
            options,
            None,
            cx,
            |this: &mut Self, _, cx| {
                this.file_open = !this.file_open;
                this.wine_open = false;
                cx.notify();
            },
            |this: &mut Self, i, _, cx| {
                this.file_open = false;
                this.set_file(i, cx);
                cx.notify();
            },
        );
        let mut col = div().flex().flex_col().gap(px(6.)).child(select);
        if self.file_is_foreign() {
            col = col.child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme::caution_text())
                    .child(tr!("This file is for ARM processors: it does not run on this PC.")),
            );
        }
        Some(col)
    }

    fn dlc_list(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if self.dlcs.is_empty() {
            return None;
        }
        let all = self.dlcs.iter().all(|(_, on)| *on);
        let mut rows: Vec<AnyElement> = vec![checkbox("store-dlc-all", all, tr!("Install all DLCs"))
            .on_click(cx.listener(move |this, _, _, cx| {
                let set = !this.dlcs.iter().all(|(_, on)| *on);
                this.dlcs.iter_mut().for_each(|d| d.1 = set);
                cx.notify();
            }))
            .into_any_element()];
        for (i, (dlc, on)) in self.dlcs.iter().enumerate() {
            rows.push(
                checkbox(SharedString::from(format!("store-dlc-{i}")), *on, dlc.title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(e) = this.dlcs.get_mut(i) {
                            e.1 = !e.1;
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(caption(tr!("Components to install")))
                .child(div().id("store-dlc-list").max_h(px(240.)).overflow_y_scroll().child(card(rows))),
        )
    }

    fn wine_section(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.wine_applies() {
            return None;
        }
        let toggle = div()
            .id("store-wine-toggle")
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .py(px(8.))
            .text_size(px(14.))
            .text_color(theme::text_primary())
            .on_click(cx.listener(|this, _, _, cx| {
                this.wine_details = !this.wine_details;
                cx.notify();
            }))
            .child(icon(if self.wine_details { Icon::ExpandMore } else { Icon::ChevronRight }, px(18.), theme::text_primary()))
            .child(tr!("Show Wine settings"));
        let mut col = crate::ui::controls::card_box().gap(px(10.)).pb(px(14.)).child(toggle);
        if !self.wine_details {
            // Closed, the section still says that there is no Wine and what
            // the automatic GE-Proton is doing.
            if self.wine_loaded && self.wine_list.is_empty() {
                col = col.child(crate::dialogs::no_proton_note(cx));
            }
            return Some(col);
        }
        let shared = self.shared_prefix;
        col = col.child(checkbox("store-shared-prefix", shared, tr!("Use shared Wine prefix")).on_click(cx.listener(
            |this, _, window, cx| {
                this.shared_prefix = !this.shared_prefix;
                let value = if this.shared_prefix { this.shared_prefix_path.clone() } else { this.suggested_prefix.clone() };
                this.prefix.update(cx, |s, cx| s.set_value(value, window, cx));
                cx.notify();
            },
        )));
        if shared {
            col = col.child(meta_text(tr!("Only use this option if you know what you are doing. Sharing the same prefix for multiple games can create problems if their dependencies are incompatible.")));
        }
        let has_prefix = !text_of(&self.prefix, cx).is_empty();
        col = col.child(path_field(
            "store-prefix-pick",
            Some(tr!("WinePrefix")),
            &self.prefix,
            has_prefix,
            shared,
            cx.listener(move |_, _, window, cx| {
                choose_path(window, cx, true, tr!("Select WinePrefix folder"), |this: &mut Self, p, window, cx| {
                    this.prefix.update(cx, |s, cx| s.set_value(p, window, cx));
                    cx.notify();
                });
            }),
        ));
        let current = if shared {
            self.default_wine.as_ref().and_then(|w| w.get("name")).and_then(Value::as_str).unwrap_or("").to_string()
        } else {
            self.wine_list.get(self.wine_pick).map(|w| w.name.clone()).unwrap_or_else(|| {
                if self.wine_loaded {
                    crate::dialogs::no_wine_text(cx)
                } else {
                    tr!("Looking for Wine and Proton...").into()
                }
            })
        };
        let options: Vec<(SharedString, bool)> =
            self.wine_list.iter().enumerate().map(|(i, w)| (w.name.clone().into(), i == self.wine_pick)).collect();
        col = col.child(select_field(
            "store-wine",
            Some(tr!("Wine version:")),
            current,
            shared || self.wine_list.is_empty(),
            self.wine_open,
            options,
            cx,
            |this: &mut Self, _, cx| {
                this.wine_open = !this.wine_open;
                cx.notify();
            },
            |this: &mut Self, i, _, cx| {
                this.wine_pick = i;
                this.wine_open = false;
                cx.notify();
            },
        ));
        if self.wine_loaded && self.wine_list.is_empty() {
            col = col.child(crate::dialogs::no_proton_note(cx));
        }
        Some(col)
    }

    fn itch_platform_row(&self, cx: &mut Context<Self>) -> Div {
        let weak = cx.entity().downgrade();
        labeled(
            tr!("Platform"),
            tabs("itch-platform", &itch_platform_items(), self.itch_system(), move |platform, _, cx| {
                weak.update(cx, |this, cx| this.set_itch_platform(platform, cx)).ok();
            }),
        )
    }

    fn itch_source(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.itch_platform_options() {
            return None;
        }
        let download = tr!("Download via itch.io API");
        let archive = tr!("Use a downloaded ZIP");
        let local = self.use_local_zip();
        let mut rows = div().flex().flex_col().gap(px(10.)).child(select_field(
            "itch-source",
            Some(tr!("Install source")),
            if local { archive } else { download },
            false,
            self.source_open,
            vec![(download.into(), !local), (archive.into(), local)],
            cx,
            |this: &mut Self, _, cx| {
                this.source_open = !this.source_open;
                this.zip_program_open = false;
                this.zip_upload_open = false;
                cx.notify();
            },
            |this: &mut Self, index, _, cx| this.set_local_source(index, cx),
        ));
        if !local {
            return Some(rows.children(self.itch_download_notice().map(meta_text)));
        }
        let path = self.zip_path.as_deref().and_then(std::path::Path::file_name).map(|p| p.to_string_lossy().into_owned());
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(button("itch-browse-zip", ButtonKind::Glass, tr!("Choose ZIP file")).on_click(cx.listener(|_, _, window, cx| {
                    choose_path(window, cx, false, tr!("Choose ZIP file"), |this: &mut Self, path, _, cx| this.choose_zip(path.into(), cx));
                })))
                .children(path.map(meta_text)),
        );
        rows = rows.child(meta_text(tr!("Use a ZIP you trust. Heronite cannot verify that it matches the selected itch.io file.")));
        if let Some(status) = self.zip_status() {
            rows = rows.child(meta_text(status));
        }
        if let Some(error) = self.zip_upload_notice() {
            rows = rows.child(meta_text(error));
        }
        if self.zip_options_available() {
            rows = rows.child(
                card_box()
                    .id("itch-zip-more-options")
                    .py(px(8.))
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .border_dashed()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::ink_a(0.08)))
                    .child(icon(Icon::Tune, px(16.), theme::accent()))
                    .child(div().flex_1().child(tr!("More options")))
                    .child(icon(if self.zip_options_open { Icon::ExpandLess } else { Icon::ExpandMore }, px(16.), theme::text_muted()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_zip_options();
                        cx.notify();
                    })),
            );
            if self.zip_options_open {
                rows = rows.children(self.zip_upload_row(cx)).children(self.zip_program_row(cx));
            }
        }
        Some(rows)
    }

    fn zip_upload_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let names = self.zip_upload_options()?;
        let picked = self.zip_upload_index();
        let label = names.get(picked)?.clone();
        let options = names.into_iter().enumerate().map(|(index, name)| (name, index == picked)).collect();
        Some(select_field(
            "itch-zip-upload",
            Some(tr!("itch.io upload")),
            label,
            false,
            self.zip_upload_open,
            options,
            cx,
            |this: &mut Self, _, cx| {
                this.zip_upload_open = !this.zip_upload_open;
                this.zip_program_open = false;
                this.source_open = false;
                cx.notify();
            },
            |this: &mut Self, index, _, cx| {
                this.set_zip_upload(index);
                cx.notify();
            },
        ))
    }

    fn zip_program_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let names = self.zip_program_options()?;
        let picked = self.zip_program.map_or(0, |index| index + 1);
        let label = names.get(picked)?.clone();
        let options = names.into_iter().enumerate().map(|(index, name)| (name, index == picked)).collect();
        Some(select_field(
            "itch-zip-program",
            Some(tr!("Launch program")),
            label,
            false,
            self.zip_program_open,
            options,
            cx,
            |this: &mut Self, _, cx| {
                this.zip_program_open = !this.zip_program_open;
                this.zip_upload_open = false;
                this.source_open = false;
                cx.notify();
            },
            |this: &mut Self, index, _, cx| {
                this.zip_program = index.checked_sub(1);
                this.zip_program_open = false;
                cx.notify();
            },
        ))
    }

    fn install_body(&mut self, cx: &mut Context<Self>) -> Div {
        let mut form = card_box().py(px(16.)).gap(px(14.));
        if self.itch_platform_options() {
            form = form.child(self.itch_platform_row(cx));
        }
        form = form.children(self.choice_row(cx));
        form = form.children(self.version_row(cx));
        if !self.use_local_zip() {
            form = form.children(self.file_row(cx));
        }
        form = form.children(self.itch_source(cx));
        if !self.itch_platform_options() || self.info.is_none() || self.use_local_zip() || self.itch_upload_matches_platform() {
            form = form.child(self.size_row());
        }
        let has = !text_of(&self.path, cx).is_empty();
        form = form.child(path_field(
            "store-path-pick",
            Some(tr!("Select install path")),
            &self.path,
            has,
            false,
            cx.listener(move |_, _, window, cx| {
                choose_path(window, cx, true, tr!("Select install path"), |this: &mut Self, p, window, cx| {
                    this.path.update(cx, |s, cx| s.set_value(p, window, cx));
                    this.check_space(cx);
                    cx.notify();
                });
            }),
        ));
        form = form.children(self.space_line());
        div().flex().flex_col().gap(px(14.)).child(form).children(self.dlc_list(cx))
    }

    fn import_body(&mut self, cx: &mut Context<Self>) -> Div {
        let has = !text_of(&self.import_path, cx).is_empty();
        div().flex().flex_col().gap(px(14.)).child(card_box().py(px(16.)).child(path_field(
            "store-import-pick",
            Some(tr!("Select game folder")),
            &self.import_path,
            has,
            false,
            cx.listener(move |this, _, window, cx| {
                if has {
                    this.import_path.update(cx, |s, cx| s.set_value("", window, cx));
                    cx.notify();
                } else {
                    choose_path(window, cx, true, tr!("Choose the game folder to import"), |this: &mut Self, p, window, cx| {
                        this.import_path.update(cx, |s, cx| s.set_value(p, window, cx));
                        cx.notify();
                    });
                }
            }),
        )))
    }
}

impl Render for StoreInstallDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(cx);
        }
        let importing = self.importing();
        let mut body = if importing { self.import_body(cx) } else { self.install_body(cx) };
        if let Some(wine) = self.wine_section(cx) {
            body = body.child(wine);
        }
        let primary = if importing {
            action_button(
                "store-do-import",
                ButtonKind::Primary,
                tr!("Import"),
                !text_of(&self.import_path, cx).is_empty(),
                cx.listener(|this, _, _, cx| this.import(cx)),
            )
        } else {
            action_button(
                "store-do-install",
                ButtonKind::Primary,
                tr!("Install"),
                self.can_install(cx),
                cx.listener(|this, _, _, cx| this.install(cx)),
            )
        };
        let switch = self.can_import().then(|| {
            button("store-switch-mode", ButtonKind::Glass, if importing { tr!("Install") } else { tr!("Import game") })
                .on_click(cx.listener(|this, _, _, cx| this.toggle_mode(cx)))
        });
        let footer = div().flex().gap(px(10.)).children(switch).child(primary).into_any_element();
        let entity = cx.entity().downgrade();
        let what = if importing { tr!("Import game") } else { tr!("Install") };
        dialog(
            DialogProps::new("store-install", Icon::Download, title_of(what, &self.title), 600.).lead(if importing {
                crate::dialogs::import_folder_text()
            } else {
                Default::default()
            }),
            body.into_any_element(),
            Some(footer),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
        .into_any_element()
    }
}
