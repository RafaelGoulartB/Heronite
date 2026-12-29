use gpui_kit::*;
use heronite_i18n::tr;

use super::{file_note, language_name, platform_name, StoreInstallDialog};
use crate::console::list::{Row, Value};
use crate::console::{Hint, Pad, PadTarget};
use crate::dialogs::install_form::{console, InstallView};
use crate::icons::Icon;
use crate::services::downloads::Store;

impl StoreInstallDialog {
    pub(super) fn console_install_rows(&self, rows: &mut Vec<Row>, cx: &App) {
        rows.push(self.form.sizes_row(self.sizes()));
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
        if self.files.len() > 1 {
            let names = self.files.iter().map(|f| SharedString::from(f.name.clone())).collect();
            let note = if self.file_is_foreign() {
                tr!("This file is for ARM processors: it does not run on this PC.").to_string()
            } else {
                self.files.get(self.file_index()).map(file_note).unwrap_or_default()
            };
            rows.push(Row::choice("file", tr!("File"), names, self.file_index()).icon(Icon::Update).desc(note));
        }
        rows.push(self.form.path_row(cx));
        self.form.push_dlc_rows(rows);
    }

    pub(super) fn console_row_changed(&mut self, id: &str, value: Value, cx: &mut Context<Self>) {
        let Value::Choice { index, .. } = value else { return };
        match id {
            "platform" => self.set_platform(index, cx),
            "build" => self.set_build(index, cx),
            "file" => self.set_file(index, cx),
            "language" => {
                if let Some(l) = self.languages().get(index).cloned() {
                    self.language = l;
                }
            }
            _ => {}
        }
    }
}

impl PadTarget for StoreInstallDialog {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        console::on_pad(self, pad, window, cx)
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        self.form.hints(cx)
    }
}
