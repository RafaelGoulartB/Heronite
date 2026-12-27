use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::util::file_size_local;
use heronite_i18n::tr;

use super::super::{text_of, DialogEvent};
use super::{file_note, itch::itch_platform_items, language_name, platform_name, StoreInstallDialog};
use crate::console::browser::{Browser, BrowserEvent, PickKind};
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row, Value};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::services::downloads::Store;
use crate::theme;

impl StoreInstallDialog {
    fn itch_source_rows(&self, rows: &mut Vec<Row>) {
        let local = self.use_local_zip();
        rows.push(Row::choice(
            "itch-source",
            tr!("Install source"),
            vec![tr!("Download via itch.io API").into(), tr!("Use a downloaded ZIP").into()],
            usize::from(local),
        ));
        if !local {
            if let Some(message) = self.itch_download_notice() {
                rows.push(Row::info("itch-download-notice", tr!("Install source"), message));
            }
            return;
        }

        let name = self.zip_path.as_deref().map(|p| p.display().to_string()).unwrap_or_default();
        rows.push(
            Row::text("itch-zip", tr!("Choose ZIP file"), name)
                .icon(Icon::FolderOpen)
                .desc(tr!("Use a ZIP you trust. Heronite cannot verify that it matches the selected itch.io file.")),
        );
        if let Some(status) = self.zip_status() {
            rows.push(Row::info("itch-zip-status", tr!("ZIP file"), status));
        }
        if let Some(notice) = self.zip_upload_notice() {
            rows.push(Row::info("itch-zip-upload-notice", tr!("itch.io upload"), notice));
        }
        if self.zip_options_available() {
            rows.push(Row::action("zip-more-options", tr!("More options")).icon(Icon::Tune));
            if self.zip_options_open {
                if let Some(names) = self.zip_upload_options() {
                    rows.push(Row::choice("itch-zip-upload", tr!("itch.io upload"), names, self.zip_upload_index()));
                }
                if let Some(names) = self.zip_program_options() {
                    rows.push(Row::choice("itch-zip-program", tr!("Launch program"), names, self.zip_program.map_or(0, |i| i + 1)));
                }
            }
        }
    }

    fn install_rows(&self, rows: &mut Vec<Row>, cx: &App) {
        if self.itch_platform_options() {
            let items = itch_platform_items();
            let index = items.iter().position(|(platform, _)| *platform == self.itch_system()).unwrap_or(0);
            rows.push(Row::choice("itch-platform", tr!("Platform"), items.iter().map(|(_, label)| (*label).into()).collect(), index));
        }
        let sizes = match (&self.info, &self.info_error) {
            (Some(_), _) => tr!(
                "Download {download}  \u{b7}  On disk {disk}",
                download = file_size_local(self.download_bytes()),
                disk = file_size_local(self.disk_bytes())
            ),
            (None, Some(e)) => tr!("Could not read the sizes: {error}", error = e.lines().next().unwrap_or("")),
            (None, None) => tr!("Getting the download and install size\u{2026}").into(),
        };
        if self.use_local_zip() {
            if let Some(Ok(info)) = &self.zip_info {
                rows.push(
                    Row::info("sizes", tr!("Install size"), file_size_local(info.source.unpacked_bytes as f64)).icon(Icon::FaHardDrive),
                );
                if self.free_after_queue().is_some_and(|free| free < self.disk_need()) {
                    rows.push(Row::info("disk-space", tr!("Install size"), tr!("(Not enough disk space)")));
                }
            }
        } else if !self.itch_platform_options() || self.info.is_none() || self.itch_upload_matches_platform() {
            rows.push(Row::info("sizes", tr!("Size"), sizes).icon(Icon::FaHardDrive));
        }
        if self.store == Store::Gog {
            let names = self.platforms.iter().map(|p| SharedString::from(platform_name(p))).collect();
            let index = self.platforms.iter().position(|p| *p == self.platform).unwrap_or(0);
            rows.push(Row::choice("platform", tr!("Platform"), names, index).icon(Icon::Memory).enabled(self.platforms.len() > 1));
            // Above the language: that row comes and goes while a build's info loads.
            if !self.builds.is_empty() {
                let names = self
                    .builds
                    .iter()
                    .enumerate()
                    .map(|(i, b)| SharedString::from(if i == 0 { tr!("{version} (latest)", version = b.label()) } else { b.label() }))
                    .collect();
                let mut row =
                    Row::choice("build", tr!("Version"), names, self.build_index()).icon(Icon::Update).enabled(self.builds.len() > 1);
                if self.build.is_some() {
                    row = row.desc(tr!("Not updated automatically"));
                }
                rows.push(row);
            }
            let languages = self.languages();
            if languages.len() > 1 {
                let names = languages.iter().map(|l| SharedString::from(language_name(l))).collect();
                let index = languages.iter().position(|l| *l == self.language).unwrap_or(0);
                rows.push(Row::choice("language", tr!("Language"), names, index).icon(Icon::Language));
            }
        }
        if !self.use_local_zip() && self.files.len() > 1 {
            let names = self.files.iter().map(|f| SharedString::from(f.name.clone())).collect();
            let note = if self.file_is_foreign() {
                tr!("This file is for ARM processors: it does not run on this PC.").to_string()
            } else {
                self.files.get(self.file_index()).map(file_note).unwrap_or_default()
            };
            rows.push(Row::choice("file", tr!("File"), names, self.file_index()).icon(Icon::Update).desc(note));
        }
        if self.itch_platform_options() {
            self.itch_source_rows(rows);
        }
        rows.push(
            Row::text("path", tr!("Install folder"), text_of(&self.path, cx)).icon(Icon::FolderOpen).desc(
                self.space
                    .as_ref()
                    .map(|s| {
                        if s.writable {
                            tr!("Free space: {space}", space = s.message)
                        } else {
                            tr!("Free space: {space} (may not be writable)", space = s.message)
                        }
                    })
                    .unwrap_or_else(|| self.zip_path_notice(cx).unwrap_or_default().into()),
            ),
        );
        if !self.dlcs.is_empty() {
            rows.push(Row::header("DLC"));
            rows.push(Row::toggle("dlc-all", tr!("Install all DLCs"), self.dlcs.iter().all(|(_, on)| *on)));
            for (i, (dlc, on)) in self.dlcs.iter().enumerate() {
                rows.push(Row::toggle(SharedString::from(format!("dlc{i}")), dlc.title.clone(), *on));
            }
        }
    }

    fn console_rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = Vec::new();
        let importing = self.importing();
        if importing {
            rows.push(
                Row::text("import-path", tr!("Game folder"), text_of(&self.import_path, cx))
                    .icon(Icon::FolderOpen)
                    .desc(tr!("The folder that holds the installed game files")),
            );
        } else {
            self.install_rows(&mut rows, cx);
        }
        if self.wine_applies() {
            rows.push(Row::header("Wine"));
            rows.push(
                Row::toggle("shared", tr!("Use the shared Wine prefix"), self.shared_prefix)
                    .desc(tr!("Only if you know what you are doing: games can break each other's dependencies")),
            );
            if !self.shared_prefix {
                rows.push(Row::text("prefix", tr!("Wine prefix"), text_of(&self.prefix, cx)).icon(Icon::FolderOpen));
                if self.wine_list.is_empty() {
                    rows.push(Row::info(
                        "wine",
                        tr!("Wine version"),
                        if self.wine_loaded { crate::dialogs::no_wine_text(cx) } else { tr!("Looking for Wine and Proton\u{2026}").into() },
                    ));
                } else {
                    let names = self.wine_list.iter().map(|w| SharedString::from(w.name.clone())).collect();
                    rows.push(Row::choice("wine", tr!("Wine version"), names, self.wine_pick).icon(Icon::WineBar));
                }
            }
        }
        rows.push(Row::header(""));
        if importing {
            rows.push(Row::action("import", tr!("Import")).icon(Icon::Check).enabled(!text_of(&self.import_path, cx).is_empty()));
            rows.push(Row::action("mode", tr!("Download and install instead")).icon(Icon::Download));
        } else {
            rows.push(Row::action("install", tr!("Install")).icon(Icon::Download).enabled(self.can_install(cx)));
            if self.can_import() {
                rows.push(Row::action("mode", tr!("Import an existing install instead")).icon(Icon::FolderOpen));
            }
        }
        rows.push(Row::action("cancel", tr!("Cancel")));
        rows
    }

    fn pick_folder(&mut self, input: Entity<InputState>, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let start = std::path::PathBuf::from(input.read(cx).value().to_string());
        let browser = cx.new(|cx| Browser::new(title.to_string(), PickKind::Folder, Some(&start), cx));
        let sub = cx.subscribe_in(&browser, window, move |this, _, ev: &BrowserEvent, window, cx| {
            if let BrowserEvent::Picked(p) = ev {
                let v = p.display().to_string();
                input.update(cx, |s, cx| s.set_value(v, window, cx));
                if input == this.path {
                    this.check_space(cx);
                }
            }
            this.layer.close();
            cx.notify();
        });
        self.layer.open(&browser, sub);
    }

    pub(super) fn render_console(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.console_rows(cx);
        let kicker = if self.importing() { tr!("Import game") } else { tr!("Install") };
        let list = self.console_list.render_cards("console-store-install", &rows, !self.layer.is_open());
        div()
            .absolute()
            .inset_0()
            .bg(theme::console_bg())
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(u(76.))
                    .px(u(46.))
                    .child(kit::wordmark(&self.store.name().to_uppercase()))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .px(u(46.))
                    .pb(u(16.))
                    .child(kit::kicker(kicker))
                    .child(kit::title(self.title.clone(), 40.)),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().px(u(46.)).pb(u(76.)).child(list))
            .children(self.layer.view())
            .into_any_element()
    }
}

impl PadTarget for StoreInstallDialog {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        let rows = self.console_rows(cx);
        match self.console_list.on_pad(pad, &rows) {
            Outcome::Changed(id, value) => match (id.as_ref(), value) {
                ("platform", Value::Choice { index, .. }) => self.set_platform(index, cx),
                ("build", Value::Choice { index, .. }) => self.set_build(index, cx),
                ("file", Value::Choice { index, .. }) => self.set_file(index, cx),
                ("itch-source", Value::Choice { index, .. }) => self.set_local_source(index, cx),
                ("itch-platform", Value::Choice { index, .. }) => {
                    if let Some((platform, _)) = itch_platform_items().get(index) {
                        self.set_itch_platform(*platform, cx);
                    }
                }
                ("itch-zip-upload", Value::Choice { index, .. }) => self.set_zip_upload(index),
                ("itch-zip-program", Value::Choice { index, .. }) => self.zip_program = index.checked_sub(1),
                ("language", Value::Choice { index, .. }) => {
                    if let Some(l) = self.languages().get(index).cloned() {
                        self.language = l;
                    }
                }
                ("dlc-all", Value::Toggle(on)) => self.dlcs.iter_mut().for_each(|d| d.1 = on),
                ("shared", Value::Toggle(on)) => self.shared_prefix = on,
                ("wine", Value::Choice { index, .. }) => self.wine_pick = index,
                (id, Value::Toggle(on)) => {
                    if let Some(d) = id.strip_prefix("dlc").and_then(|n| n.parse::<usize>().ok()).and_then(|i| self.dlcs.get_mut(i)) {
                        d.1 = on;
                    }
                }
                _ => {}
            },
            Outcome::Activate(id) => match id.as_ref() {
                "zip-more-options" => self.toggle_zip_options(),
                "itch-zip" => {
                    let browser = cx.new(|cx| {
                        Browser::new(tr!("Choose ZIP file").to_string(), PickKind::File(vec!["zip".into()]), self.zip_path.as_deref(), cx)
                    });
                    let sub = cx.subscribe_in(&browser, window, |this, _, ev: &BrowserEvent, _, cx| {
                        if let BrowserEvent::Picked(path) = ev {
                            this.choose_zip(path.clone(), cx);
                        }
                        this.layer.close();
                        cx.notify();
                    });
                    self.layer.open(&browser, sub);
                }
                "path" => self.pick_folder(self.path.clone(), tr!("Install folder"), window, cx),
                "import-path" => self.pick_folder(self.import_path.clone(), tr!("Game folder"), window, cx),
                "prefix" => self.pick_folder(self.prefix.clone(), tr!("Wine prefix"), window, cx),
                "install" => self.install(cx),
                "import" => self.import(cx),
                "mode" => {
                    self.toggle_mode(cx);
                    self.console_list.reset();
                }
                "cancel" => cx.emit(DialogEvent::Close),
                _ => {}
            },
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        vec![hint(Btn::A, tr!("Select")), hint(Btn::LeftRight, tr!("Change")), hint(Btn::B, tr!("Cancel"))]
    }
}
