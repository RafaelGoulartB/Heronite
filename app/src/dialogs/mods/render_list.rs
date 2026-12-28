use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_mods::catalog::installed_mods;
use heronite_mods::catalog::InstalledMod as InstalledGroup;

use super::browse::Source;
use super::render_row::ModRowKind;
use super::reorder::{OrderList, OrderRow};
use super::{format, Confirm, ModsPanel, Tab, View};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button, button_sm, caption, card_box, icon_button_sm, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::heading::empty_state;
use crate::ui::icon;
use crate::ui::{fields, scroll_of};

impl ModsPanel {
    pub(super) fn render_installed(&mut self, v: &View, scroll: ScrollHandle, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut col = div().flex().flex_col().gap(px(12.));
        for n in self.notices(v, cx) {
            col = col.child(n);
        }
        col = col.children(self.jobs_card(v, cx));
        if v.g.list.mods.is_empty() {
            let col = if v.jobs.is_empty() { col.child(self.empty_state(v, cx)) } else { col.child(self.overwrite_card(v, window, cx)) };
            return col.when(!v.g.list.loadouts.is_empty(), |col| col.child(self.saved_loadouts(v, cx)));
        }
        let mut rows = installed_mods(&v.g.list);
        let query = self.installed_filter.query(cx);
        let terms: Vec<_> = query.split_whitespace().collect();
        rows.retain(|group| self.installed_filter.mode.matches(group, &v.g.list, v.g.conflicts.as_deref(), &terms));
        rows.sort_by_cached_key(|m| m.name().to_lowercase());
        let keys: Vec<_> = rows.iter().map(InstalledGroup::id).collect();
        self.reorder.retain_visible(OrderList::Basic, &keys);
        let selected: Vec<_> =
            rows.iter().zip(&keys).filter(|(_, id)| self.reorder.selected(OrderList::Basic, id)).map(|(m, _)| m).collect();
        let mut header = div().flex().items_center().gap(px(12.)).child(caption(tr!("Mods")).m_0().flex_none());
        if selected.len() > 1 {
            let ids: Vec<_> = selected.iter().map(|m| m.id()).collect();
            let mut bar = div().flex().flex_1().flex_wrap().items_center().justify_end().gap(px(5.));
            for (on, label) in [(true, tr!("Enable")), (false, tr!("Disable"))] {
                let ids = ids.clone();
                bar = bar.child(button_sm(format!("mods-bulk-{on}"), ButtonKind::Glass, label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.service.update(cx, |s, cx| s.set_mods_enabled(&this.key, &ids, on, cx));
                    },
                )));
            }
            let packages = selected.iter().flat_map(|m| m.members()).map(|(_, p)| p.id.clone()).collect();
            header = header.child(bar.child(self.delete_button(packages, cx)));
        } else {
            header = header.child(super::render_selection::selection_hint().flex_1().min_w_0().text_right());
        }
        let load_order = button_sm("mods-advanced-order-open", ButtonKind::Glass, tr!("Load Order…")).flex_none().on_click(cx.listener(
            |this, _, _, cx| {
                this.menu = None;
                this.open_order(Default::default(), cx);
                cx.notify();
            },
        ));
        let list = if rows.is_empty() { self.no_matches(OrderList::Basic, cx) } else { self.mod_list(v, rows, scroll, cx) };
        col.child(header.child(load_order))
            .child(self.filters(OrderList::Basic, cx))
            .child(list)
            .child(self.saved_loadouts(v, cx))
            .child(self.overwrite_card(v, window, cx))
    }

    fn saved_loadouts(&self, v: &View, cx: &mut Context<Self>) -> Div {
        let input = self.loadout_name.clone();
        let save =
            button_sm("mods-save-loadout", ButtonKind::Primary, tr!("Save loadout")).on_click(cx.listener(move |this, _, window, cx| {
                let name = input.read(cx).value().trim().to_string();
                if !name.is_empty() {
                    let key = this.key.clone();
                    this.service.update(cx, |s, cx| s.save_loadout(&key, name, cx));
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
            }));
        let mut card = card_box().px(px(14.)).py(px(12.)).gap(px(10.)).child(caption(tr!("Saved loadouts")));
        for (index, loadout) in v.g.list.loadouts.iter().enumerate() {
            let name = loadout.name.clone();
            let remove_name = name.clone();
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().truncate().text_size(px(13.)).child(name.clone()))
                    .child(button_sm(format!("mods-apply-loadout-{index}"), ButtonKind::Glass, tr!("Apply")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let key = this.key.clone();
                            this.service.update(cx, |s, cx| s.apply_loadout(&key, &name, cx));
                        },
                    )))
                    .child(icon_button_sm(
                        format!("mods-remove-loadout-{index}"),
                        ButtonKind::Ghost,
                        Icon::DeleteOutline,
                        tr!("Remove loadout"),
                        true,
                        cx.listener(move |this, _, _, cx| {
                            let key = this.key.clone();
                            this.service.update(cx, |s, cx| s.remove_loadout(&key, &remove_name, cx));
                        }),
                    )),
            );
        }
        card.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(fields::input_box(&self.loadout_name, false)))
                .child(save),
        )
    }

    fn mod_list(&mut self, v: &View, rows: Vec<InstalledGroup<'_>>, scroll: ScrollHandle, cx: &mut Context<Self>) -> Div {
        let needed = super::render_row::needed_by(&v.g);
        let mut card = card_box().px(px(6.)).py(px(4.));
        let view = self.order_view(
            OrderList::Basic,
            rows.iter().map(|group| OrderRow { key: group.id(), layers: group.layer_ids(), anchors: vec![] }).collect(),
            scroll,
        );
        for (i, group) in rows.into_iter().enumerate() {
            let item = match &group {
                InstalledGroup::Downloads(files) if group.is_standalone(&v.g.list) => {
                    let (_, m) = files[0];
                    let by = needed.get(&m.id).map(Vec::as_slice).unwrap_or(&[]);
                    self.mod_row(v, m, by, ModRowKind::Standalone, None, cx)
                }
                _ => self.group_row(v, group, false, &needed, cx).into_any_element(),
            };
            card = card.child(self.order_row(&view, i, i, item, cx));
        }
        card
    }

    pub(super) fn configure_dialog(&mut self, v: &View, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.configuring.as_ref()?;
        let group = installed_mods(&v.g.list).into_iter().find(|group| {
            if group.is_standalone(&v.g.list) {
                &group.members()[0].1.id == id
            } else {
                &group.id() == id
            }
        });
        let Some(group) = group else {
            self.configuring = None;
            return None;
        };
        let scroll = scroll_of(format!("mods-config:{}:{id}", self.key), cx);
        let needed = super::render_row::needed_by(&v.g);
        let placement = self.configured_folders(&group, v, window, cx);
        let body = match &group {
            InstalledGroup::Downloads(files) if group.is_standalone(&v.g.list) => {
                let m = files[0].1;
                let by = needed.get(&m.id).map(Vec::as_slice).unwrap_or(&[]);
                self.mod_row(v, m, by, ModRowKind::Configure, None, cx)
            }
            _ => self.group_row(v, group, true, &needed, cx).into_any_element(),
        };
        let body = match placement {
            Some(folders) => div().flex().flex_col().gap(px(12.)).child(body).child(folders).into_any_element(),
            None => body,
        };
        let entity = cx.entity().downgrade();
        Some(dialog_scrolled(
            DialogProps::new("mods-configure", Icon::Settings, tr!("Configure"), self.config_width)
                .height(super::MOD_DIALOG_HEIGHT)
                .priority(35),
            &scroll,
            body,
            None,
            move |_, cx| {
                entity
                    .update(cx, |this, cx| {
                        this.configuring = None;
                        this.menu = None;
                        this.confirm = None;
                        this.rename = None;
                        this.close_conflicts();
                        cx.notify();
                    })
                    .ok();
            },
        ))
    }

    fn empty_state(&mut self, v: &View, cx: &mut Context<Self>) -> Div {
        let mut sites = Vec::new();
        if v.g.info.nexus_domain.is_some() {
            sites.push(("mods-empty-nexus", tr!("Browse Nexus Mods"), Source::Nexus));
        }
        if v.g.info.thunderstore.is_some() {
            sites.push(("mods-empty-ts", tr!("Browse Thunderstore"), Source::Thunderstore));
        }
        let file_kind = if sites.is_empty() { ButtonKind::Primary } else { ButtonKind::Glass };
        let mut actions = div().flex().flex_wrap().justify_center().gap(px(10.)).mt(px(6.));
        for (i, (id, label, source)) in sites.into_iter().enumerate() {
            let kind = if i == 0 { ButtonKind::Primary } else { ButtonKind::Glass };
            actions = actions.child(button(id, kind, label).on_click(cx.listener(move |this, _, _, cx| {
                this.browse.source = source;
                this.show_tab(Tab::Browse, cx);
            })));
        }
        actions = actions.child(
            button("mods-empty-file", file_kind, tr!("Add from file\u{2026}"))
                .on_click(cx.listener(|this, _, window, cx| this.choose_mod(false, window, cx))),
        );
        card_box()
            .items_center()
            .pb(px(28.))
            .child(empty_state(
                Icon::AutoAwesome,
                tr!("No mods yet"),
                tr!(
                    "Mods are added here and applied only when you play from Heronite: the game's own files are never changed. Find some online, or drop an archive on this window."
                ),
            ))
            .child(actions)
    }

    fn overwrite_card(&mut self, v: &View, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        let written = v.g.overwrite;
        if written.is_empty() {
            return div();
        }
        let (files, deleted) = (written.files, written.deleted);
        let info = if files > 0 {
            format!("{} \u{b7} {} \u{b7} {}", tr!("Files the game wrote"), format::files(files), format::size(written.bytes))
        } else {
            tr!("The game wrote no files").to_string()
        };
        let removed = (deleted > 0).then(|| trn!(deleted, "{n} file deleted by the game", "{n} files deleted by the game"));
        let mut card = card_box().px(px(14.)).py(px(12.)).gap(px(10.));
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(40.))
                        .rounded(px(10.))
                        .bg(theme::white_a(0.07))
                        .child(icon(Icon::Inbox, px(20.), theme::text_muted())),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().text_size(px(14.)).font_weight(theme::W_500).child(tr!("Overwrite")))
                        .child(div().text_size(px(12.5)).text_color(theme::text_muted()).child(info))
                        .children(removed.map(|r| div().text_size(px(12.5)).text_color(theme::text_dim()).child(r))),
                ),
        );
        if let Some(input) = self.naming_overwrite.clone() {
            let make = input.clone();
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().child(fields::input_box(&input, false)))
                    .child(button_sm("mods-ow-create", ButtonKind::Primary, tr!("Create mod")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.overwrite_into_mod(&make, cx);
                        },
                    )))
                    .child(button_sm("mods-ow-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                        this.naming_overwrite = None;
                        cx.notify();
                    }))),
            );
        } else if self.confirm == Some(Confirm::ClearOverwrite) {
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(div().flex_1().text_size(px(13.)).text_color(theme::text_primary()).child(if files > 0 {
                        tr!("Delete these {n} files? The game itself is not touched.", n = files)
                    } else {
                        tr!("Forget what the game deleted? The game itself is not touched.").to_string()
                    }))
                    .child(button_sm("mods-ow-no", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm = None;
                        cx.notify();
                    })))
                    .child(
                        button_sm("mods-ow-yes", ButtonKind::Danger, tr!("Empty"))
                            .on_click(cx.listener(|this, _, _, cx| this.clear_overwrite(cx))),
                    ),
            );
        } else {
            card = card.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        button_sm("mods-ow-open", ButtonKind::Glass, tr!("Open"))
                            .on_click(cx.listener(|this, _, _, cx| this.open_overwrite(cx))),
                    )
                    .children((files > 0).then(|| {
                        button_sm("mods-ow-mod", ButtonKind::Glass, tr!("Turn into a mod"))
                            .on_click(cx.listener(|this, _, window, cx| this.start_naming_overwrite(window, cx)))
                    }))
                    .child(
                        button_sm("mods-ow-empty", ButtonKind::Ghost, tr!("Empty"))
                            .on_click(cx.listener(|this, _, _, cx| this.ask(Confirm::ClearOverwrite, cx))),
                    ),
            );
        }
        card
    }

    pub(super) fn render_footer(&mut self, v: Option<&View>, cx: &mut Context<Self>) -> Div {
        let loaded = v.is_some();
        let mods_dir = self.store_dir(cx).join("mods");
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .w_full()
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button_sm("mods-add-file", ButtonKind::Primary, tr!("Add from file\u{2026}"))
                            .on_click(cx.listener(|this, _, window, cx| this.choose_mod(false, window, cx))),
                    )
                    .child(
                        button_sm("mods-add-folder", ButtonKind::Glass, tr!("Add a folder\u{2026}"))
                            .on_click(cx.listener(|this, _, window, cx| this.choose_mod(true, window, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(crate::ui::controls::icon_button_sm(
                        "mods-check-updates",
                        ButtonKind::Ghost,
                        Icon::Refresh,
                        tr!("Check for updates"),
                        loaded,
                        cx.listener(|this, _, _, cx| this.check_updates(cx)),
                    ))
                    .child(crate::ui::controls::icon_button_sm(
                        "mods-open-folder",
                        ButtonKind::Ghost,
                        Icon::FolderOpen,
                        tr!("Open mods folder"),
                        true,
                        cx.listener(move |this, _, _, cx| this.open_dir(mods_dir.clone(), cx)),
                    )),
            )
    }
}
