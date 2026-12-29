use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::{format, placement::selectable_game_path, Confirm, ModsPanel, View};
use crate::theme;
use crate::ui::controls::{button, button_sm, button_sm_enabled, caption, toggle_row, ButtonKind};
use crate::ui::fields::{self, input_box, input_box_with, labeled, panel};

impl ModsPanel {
    pub(super) fn render_game(&mut self, v: &View, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let note = |text: SharedString| div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_dim()).child(text);
        let found = |name: &Option<String>, linked: bool| match (name, linked) {
            (Some(n), _) => note(tr!("Found: {name}", name = n.clone()).into()),
            (None, true) => note(tr!("Looking it up\u{2026}").into()),
            (None, false) => note(tr!("Not linked: Browse and updates need this").into()),
        };
        let nexus_linked = !self.links.nexus.read(cx).value().trim().is_empty();
        let store_linked = !self.links.store.read(cx).value().trim().is_empty();

        let sites = panel()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(labeled(tr!("Nexus Mods game"), input_box(&self.links.nexus, false)))
                    .child(found(&self.links.nexus_name, nexus_linked)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(labeled(tr!("Thunderstore community"), input_box(&self.links.store, false)))
                    .child(found(&self.links.store_name, store_linked)),
            );

        let default_root = v.g.info.known.map(|game| game.mod_root).filter(|root| !root.is_empty()).unwrap_or(tr!("the game folder"));
        let browse = button_sm_enabled("mods-game-root-browse", ButtonKind::Glass, tr!("Browse"), v.g.info.game_dir.is_some())
            .on_click(cx.listener(|this, _, window, cx| this.browse_game_mod_root(window, cx)));
        let place = panel()
            .gap(px(5.))
            .child(labeled(tr!("Mods go into"), input_box_with(&self.links.root, browse.into_any_element())))
            .child(note(
                tr!("A folder inside the game's folder. Empty uses the usual one for this game: {folder}.", folder = default_root).into(),
            ));
        let path = v.g.list.links.game_dir.clone().or_else(|| v.g.info.game_dir.as_ref().map(|p| p.display().to_string()));
        let path = path.map_or_else(
            || div().text_sm().child(tr!("Automatic")).into_any_element(),
            |path| selectable_game_path("mods-game-installation-path", path, window, cx).into_any_element(),
        );
        let game_dir = panel()
            .gap(px(5.))
            .child(labeled(
                tr!("Installation Folder"),
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(path))
                    .child(
                        button_sm_enabled("mods-game-folder-browse", ButtonKind::Glass, tr!("Browse"), !self.running)
                            .on_click(cx.listener(|this, _, window, cx| this.choose_game_dir(window, cx))),
                    )
                    .children(v.g.list.links.game_dir.is_some().then(|| {
                        button_sm_enabled("mods-game-folder-reset", ButtonKind::Ghost, tr!("Use default"), !self.running).on_click(
                            cx.listener(|this, _, _, cx| {
                                if !this.running {
                                    this.service.update(cx, |s, cx| s.set_game_dir(&this.key, None, cx));
                                }
                            }),
                        )
                    })),
            ))
            .child(note(tr!("The game folder where Heronite applies mods.").into()));

        #[cfg(not(windows))]
        let place = {
            use heronite_mods::DeploymentBackend::{ConsolidatedFuseOverlayfs, ConsolidatedStaticNlink, FuseOverlayfs, KernelOverlayfs};
            let choices = [KernelOverlayfs, ConsolidatedStaticNlink, ConsolidatedFuseOverlayfs, FuseOverlayfs]
                .map(|backend| (backend, backend.label()));
            let current = v.g.list.deployment_backend;
            let service = self.service.clone();
            let key = self.key.clone();
            let selector = crate::ui::controls::segmented("mods-deployment", &choices, current, !self.running, move |backend, _, cx| {
                service.update(cx, |s, cx| s.set_deployment_backend(&key, backend, cx));
            });
            let description = match current {
                KernelOverlayfs => tr!("Uses a private Linux mount for the game. Steam games need a Heronite launch option."),
                ConsolidatedStaticNlink => tr!("Combines mods and speeds up folder lookups by reporting one link per directory."),
                ConsolidatedFuseOverlayfs => tr!("Combines enabled mods into one layer at launch for faster file lookups."),
                FuseOverlayfs => tr!("Mounts each layer separately. File lookups can be slower with many mods."),
            };
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(place)
                .child(panel().gap(px(5.)).child(labeled(tr!("Deployment backend"), selector)).child(note(description.into())))
        };

        let dir = self.store_dir(cx);
        let open_dir = dir.clone();
        let storage = panel().gap(px(10.)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div().flex().flex_col().min_w_0().child(div().text_size(px(14.)).child(tr!("Mods folder"))).child(
                        div()
                            .mt(px(2.))
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(theme::text_muted())
                            .child(dir.to_string_lossy().to_string()),
                    ),
                )
                .child(
                    button_sm("mods-game-open", ButtonKind::Glass, tr!("Open"))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_dir(open_dir.clone(), cx))),
                ),
        );

        let n = v.g.list.mods.len();
        let danger =
            if self.confirm == Some(Confirm::ForgetGame) {
                let written = v.g.overwrite;
                let overwrite = (!written.is_empty()).then(|| {
                    div().text_size(px(13.)).line_height(px(18.)).text_color(theme::warning()).child(tr!(
                    "The overwrite folder is deleted too: {files}, {size}. It holds what the game wrote while modded (settings, saves).",
                    files = format::files(written.files),
                    size = format::size(written.bytes)
                ))
                });
                panel()
                    .child(div().text_size(px(13.5)).line_height(px(19.)).child(tr!(
                        "Remove all {n} mods of {game}? Their files are deleted; the game is not touched.",
                        n = n,
                        game = self.game.title.clone()
                    )))
                    .children(overwrite)
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(button_sm("mods-forget-no", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                cx.notify();
                            })))
                            .child(button_sm("mods-forget-yes", ButtonKind::Danger, tr!("Remove all mods")).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.forget_game(cx);
                                    this.tab = super::Tab::Installed;
                                },
                            ))),
                    )
            } else {
                panel()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(div().min_w_0().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_muted()).child(tr!(
                        "Removes every mod of this game and everything Heronite keeps for it: downloads and the overwrite folder."
                    )))
                    .child(
                        div().flex_none().child(
                            button("mods-forget", ButtonKind::Danger, tr!("Remove all mods"))
                                .on_click(cx.listener(|this, _, _, cx| this.ask(Confirm::ForgetGame, cx))),
                        ),
                    )
            };

        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(caption(tr!("Where the game is on the mod sites")))
            .child(sites)
            .child(caption(tr!("Where mods go")))
            .child(game_dir)
            .child(place)
            .children(v.g.info.profile.supports_pak_directory().then(|| {
                let force = v.g.list.force_pak_mods;
                panel().child(toggle_row(
                    "mods-force-pak-mods",
                    tr!("Force pak_mods"),
                    Some(tr!("Always place PAK mods in pak_mods on launch. Leave off to follow REFramework's settings. This does not enable PAK loading in REFramework.")),
                    force,
                ).on_click(cx.listener(move |this, _, _, cx| {
                    this.service.update(cx, |s, cx| s.set_force_pak_mods(&this.key, !force, cx));
                })))
            }))
            .child(caption(tr!("Storage")))
            .child(storage)
            .child(caption(tr!("Start over")))
            .child(danger)
    }

    fn choose_game_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        fields::choose_path(window, cx, true, tr!("Installation Folder"), |this, dir, _, cx| {
            if !this.running && std::path::Path::new(&dir).is_absolute() && std::path::Path::new(&dir).is_dir() {
                this.service.update(cx, |s, cx| s.set_game_dir(&this.key, Some(dir), cx));
            }
        });
    }
}
