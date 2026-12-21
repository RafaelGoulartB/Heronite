//! The downloads folder line: where the builds Heronite downloads go, and Change… / Use default.
//! The folder itself belongs to `services::emulator_installs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use futures::FutureExt;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_emulation::install::{InstallOption, Method};
use heronite_i18n::tr;

use super::EmulatorInstallDialog;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, ButtonKind};
use crate::ui::{icon, tooltip};

/// Some emulator can be downloaded on this computer: only then does the downloads folder matter.
fn offers_download(options: &HashMap<String, Vec<InstallOption>>) -> bool {
    options.values().flatten().any(|o| o.method == Method::Download && o.available)
}

/// `folder` as the dialog shows it: the home folder written `~`.
pub(super) fn short(folder: &Path) -> String {
    crate::ui::tilde(folder, &crate::env::home().unwrap_or_default())
}

/// Why changing the folder moves nothing (Change… / Use default and the console row).
pub(super) fn stays_hint() -> &'static str {
    tr!("Emulators already downloaded stay where they are.")
}

impl EmulatorInstallDialog {
    /// The downloads folder line is shown.
    pub(super) fn shows_downloads(&self) -> bool {
        offers_download(&self.options)
    }

    /// Another folder can be picked. Inside Heronite's Flatpak the folder chooser may answer with
    /// a path of the sandbox (the document portal's `/run/user/…/doc/…`) that is gone or
    /// elsewhere for the emulator later: there the downloads stay where they are.
    pub(super) fn can_pick_downloads(&self) -> bool {
        !self.options_of.as_ref().is_some_and(|s| s.in_flatpak)
    }

    /// Makes `folder` the downloads folder (`None`: the default). A folder that fails the check
    /// leaves its error on the dialog's error line and the folder as it was.
    pub(super) fn set_downloads(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        let mut task = self.installs.update(cx, |s, cx| s.set_downloads(folder, cx));
        // Already done when it ran at once (screenshots, with `HERONITE_DEBUG_SYNC`).
        if let Some(res) = (&mut task).now_or_never() {
            self.downloads_set(res, cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |this, cx| this.downloads_set(res, cx)).ok();
        })
        .detach();
    }

    fn downloads_set(&mut self, res: Result<(), String>, cx: &mut Context<Self>) {
        self.error = res.err();
        cx.notify();
    }

    fn pick_downloads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::ui::fields::choose_path(window, cx, true, tr!("Folder for emulator downloads"), |this: &mut Self, p, _, cx| {
            this.set_downloads(Some(PathBuf::from(p)), cx);
        });
    }

    /// "Downloads go to ~/Applications", with Change… and, for a folder picked, Use default.
    pub(super) fn render_downloads(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.shows_downloads() {
            return None;
        }
        let downloads = self.installs.read(cx).downloads().clone();
        let full = downloads.folder.to_string_lossy().into_owned();
        let text = div()
            .id("emu-install-downloads")
            .min_w_0()
            .flex_1()
            .truncate()
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child(tr!("Downloads go to {folder}", folder = short(&downloads.folder)))
            .tooltip(tooltip(full));
        let change = self.can_pick_downloads().then(|| {
            button_sm("emu-install-downloads-change", ButtonKind::Glass, tr!("Change\u{2026}"))
                .flex_none()
                .tooltip(tooltip(stays_hint()))
                .on_click(cx.listener(|this, _, window, cx| this.pick_downloads(window, cx)))
        });
        let default = downloads.picked.then(|| {
            button_sm("emu-install-downloads-default", ButtonKind::Ghost, tr!("Use default"))
                .flex_none()
                .tooltip(tooltip(stays_hint()))
                .on_click(cx.listener(|this, _, _, cx| this.set_downloads(None, cx)))
        });
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(Icon::FolderOpen, px(15.), theme::text_muted()))
                .child(text)
                // The buttons overhang the line a little, so it stays as tall as the one above.
                .child(div().flex().flex_none().items_center().gap(px(4.)).my(px(-5.)).children(default).children(change)),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use heronite_emulation::install::{self, Family, System};

    use super::{super::catalog, offers_download};

    fn options(system: &System) -> HashMap<String, Vec<install::InstallOption>> {
        catalog().map(|d| (d.id.clone(), install::options(&d.id, system))).collect()
    }

    #[test]
    fn the_downloads_folder_shows_where_builds_can_be_downloaded() {
        let linux = |family| System { runs_x86_64: true, family, fuse: true, ..Default::default() };
        assert!(offers_download(&options(&linux(Family::Arch))));
        // NixOS does not run other distributions' builds: nothing is downloaded there.
        assert!(!offers_download(&options(&linux(Family::Nix))));
        assert!(!offers_download(&options(&System { family: Family::Arch, ..Default::default() })));
        assert!(!offers_download(&HashMap::new()));
    }
}
