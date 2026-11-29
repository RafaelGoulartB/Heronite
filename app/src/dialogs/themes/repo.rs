//! "From a repository…": the address of a Git repository's page (GitHub,
//! GitLab, Codeberg, Bitbucket), its theme taken out of the repository off
//! the UI thread ([`ThemeLists::fetch_repo`]), then the installer, as for a
//! file. A theme that cannot be taken says why, under the address.
//!
//! [`ThemeLists::fetch_repo`]: heronite_themes::lists::ThemeLists::fetch_repo

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::{words, Face, Package, Tab, ThemesDialog};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button, ButtonKind};
use crate::ui::fields::{input_box, meta_text};
use crate::ui::icon;

impl ThemesDialog {
    /// Shows the address field (what was typed before stays).
    pub(super) fn open_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.card_menu = None;
        self.card_remove = None;
        self.face = Face::Repo;
        let input = self.repo_input.clone();
        input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Downloads the repository typed and takes its theme out, then shows
    /// the installer.
    pub(super) fn fetch_repo(&mut self, cx: &mut Context<Self>) {
        let input = self.repo_input.read(cx).value().trim().to_string();
        if input.is_empty() || self.repo_fetching {
            return;
        }
        self.repo_fetching = true;
        self.repo_error = None;
        let (lists, data) = {
            let s = self.service.read(cx);
            (s.lists().clone(), s.data_paths().clone())
        };
        cx.spawn(async move |this, cx| {
            let fetched = cx.background_spawn(async move { lists.fetch_repo(&data, &input) }).await;
            this.update(cx, |d, cx| {
                d.repo_fetching = false;
                match fetched {
                    Ok(theme) => {
                        if theme.left_out > 0 {
                            log::info!("theme from {}: {} files of the repository left out", theme.address.page, theme.left_out);
                        }
                        // Only while this face waits: Back or Esc dropped it.
                        if matches!(d.face, Face::Repo) {
                            d.open_package(Package::Repo { dir: theme.dir, address: theme.address }, Some(Tab::Installed), cx);
                        }
                    }
                    Err(e) => d.repo_error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_repo(&self) -> Div {
        let error = self.repo_error.as_ref().map(|e| {
            div().flex().items_start().gap(px(10.)).child(div().pt(px(1.)).child(icon(Icon::Warning, px(16.), theme::danger_text()))).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .min_w_0()
                    .child(div().text_size(px(13.)).line_height(px(18.)).text_color(theme::danger_text()).child(words::repo_error(e)))
                    .children(
                        words::repo_detail(e)
                            .map(|d| div().text_size(px(11.5)).line_height(px(15.)).text_color(theme::text_dim()).child(d)),
                    ),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pb(px(4.))
            .child(meta_text(tr!(
                "Paste the address of a public repository on GitHub, GitLab, Codeberg or Bitbucket. Heronite takes the theme from the folder with its theme.toml: the top of the repository, the folder the address points to, or the only one."
            )))
            .child(input_box(&self.repo_input, self.repo_fetching))
            .children(self.repo_fetching.then(|| meta_text(tr!("Downloading the repository\u{2026}"))))
            .children(error)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().pt(px(1.)).child(icon(Icon::InfoOutlined, px(14.), theme::text_dim())))
                    .child(div().flex_1().min_w_0().child(meta_text(tr!(
                        "Only the theme's files are taken, and checked before anything is installed. A theme cannot run code."
                    )))),
            )
    }

    pub(super) fn render_repo_footer(&self, cx: &mut Context<Self>) -> Div {
        let typed = !self.repo_input.read(cx).value().trim().is_empty();
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(button("theme-repo-cancel", ButtonKind::Glass, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                this.on_escape(cx);
            })))
            .child(action_button(
                "theme-repo-fetch",
                ButtonKind::Primary,
                if self.repo_fetching { tr!("Downloading\u{2026}") } else { tr!("Continue") },
                typed && !self.repo_fetching,
                cx.listener(|this, _, _, cx| this.fetch_repo(cx)),
            ))
    }
}
