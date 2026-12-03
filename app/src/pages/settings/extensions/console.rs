//! Console mode's Settings → Extensions: one row that opens the console
//! Extensions screen (`console::ext_settings`), where each installed
//! extension's commands, settings, permissions and activity are.

use gpui_kit::*;
use heronite_i18n::{tr, trn};

use crate::console::list::{Outcome, Row};
use crate::pages::settings::SettingsPage;
use crate::pages::PageEvent;

const OPEN: &str = "ext:open";

pub(in crate::pages::settings) fn console_rows(cx: &App) -> Vec<Row> {
    let (enabled, installed) = crate::services::extensions::extensions_started(cx)
        .map(|s| {
            let s = s.read(cx);
            (s.installed().iter().filter(|e| e.enabled()).count(), s.installed().len())
        })
        .unwrap_or_default();
    let desc = if let Some(off) = crate::services::extensions::off_for_this_run() {
        off.text().to_string()
    } else if installed == 0 {
        tr!("No extension is installed yet. Install them from the desktop's Extensions window.").to_string()
    } else {
        format!("{} · {}", trn!(installed, "{n} extension installed", "{n} extensions installed"), tr!("{enabled} on", enabled))
    };
    vec![Row::action(OPEN, tr!("Open Extensions")).desc(desc)]
}

pub(in crate::pages::settings) fn console_apply(outcome: Outcome, cx: &mut Context<SettingsPage>) {
    if let Outcome::Activate(id) = outcome {
        if id.as_ref() == OPEN {
            cx.emit(PageEvent::OpenConsoleExtensions);
        }
    }
}
