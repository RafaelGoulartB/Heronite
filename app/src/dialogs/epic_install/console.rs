use gpui_kit::*;
use heronite_i18n::tr;

use super::EpicInstallDialog;
use crate::console::list::{Row, Value};
use crate::console::{Hint, Pad, PadTarget};
use crate::dialogs::install_form::{console, InstallView};
use crate::icons::Icon;

impl EpicInstallDialog {
    pub(super) fn console_install_rows(&self, rows: &mut Vec<Row>, cx: &App) {
        if let (Some(tp), Some((_, detail))) = (&self.third_party, self.third_party_notice()) {
            let (ic, store) = match tp {
                Ok(p) => (Icon::Check, p.label().to_string()),
                Err(name) => (Icon::Warning, tr!("{name} (not supported)", name)),
            };
            rows.push(Row::info("third-party", tr!("Managed by"), store).icon(ic).desc(detail));
            return;
        }
        rows.push(self.form.sizes_row(self.sizes()));
        rows.push(self.form.path_row(cx));
        if !self.sdl.is_empty() {
            rows.push(Row::header(tr!("Components")));
            for (i, (sdl, on)) in self.sdl.iter().enumerate() {
                rows.push(
                    Row::toggle(SharedString::from(format!("sdl{i}")), sdl.name.clone(), sdl.required || *on)
                        .enabled(!sdl.required)
                        .desc(sdl.description.clone()),
                );
            }
        }
        self.form.push_dlc_rows(rows);
    }

    pub(super) fn console_row_changed(&mut self, id: &str, value: Value) {
        let Value::Toggle(on) = value else { return };
        if let Some(s) = id.strip_prefix("sdl").and_then(|n| n.parse::<usize>().ok()).and_then(|i| self.sdl.get_mut(i)) {
            s.1 = on;
        }
    }
}

impl PadTarget for EpicInstallDialog {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        console::on_pad(self, pad, window, cx)
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        self.form.hints(cx)
    }
}
