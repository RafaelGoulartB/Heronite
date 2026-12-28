use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::{Confirm, ModsPanel, View};
use crate::icons::Icon;
use crate::theme;
use crate::ui::dropdown::{menu_item, menu_panel, menu_separator};
use crate::ui::icon;

const MENU_W: f32 = 210.;

fn item(key: &'static str, ic: Icon, label: &'static str) -> Stateful<Div> {
    menu_item(SharedString::from(format!("mods-menu-{key}")), false)
        .child(icon(ic, px(17.), theme::text_muted()))
        .child(div().flex_1().child(label))
}

fn remove_item() -> Stateful<Div> {
    menu_item("mods-menu-remove", false)
        .text_color(theme::danger_text())
        .child(icon(Icon::DeleteOutline, px(17.), theme::danger_text()))
        .child(div().flex_1().child(tr!("Remove")))
}

impl ModsPanel {
    pub(super) fn render_row_menu(&mut self, v: &View, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let Some(m) = v.g.list.get(&menu.id) else {
            return self.render_group_menu(v, cx);
        };
        let id = m.id.clone();
        let name = m.name.clone();
        let mut panel = menu_panel(MENU_W);
        if let Some(url) = m.source.page_url() {
            panel = panel.child(item("page", Icon::OpenInNew, tr!("Open mod page")).on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                this.open_url(url.clone(), cx);
                cx.notify();
            })));
        }
        panel = panel.child({
            let id = id.clone();
            item("folder", Icon::FolderOpen, tr!("Open folder")).on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                let dir = this.mod_dir(&id, cx);
                this.open_dir(dir, cx);
                cx.notify();
            }))
        });
        if m.archive.is_some() {
            let id = id.clone();
            panel = panel.child(item("reinstall", Icon::Refresh, tr!("Reinstall")).on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                let key = this.key.clone();
                this.service.update(cx, |s, cx| s.reinstall(&key, &id, cx));
                cx.notify();
            })));
        }
        if heronite_mods::providers::Zip::configurable(m) {
            let (id, name, folder) = (id.clone(), name.clone(), m.install_folder.clone());
            panel =
                panel.child(item("install-folder", Icon::FolderOpen, tr!("Install folder")).on_click(
                    cx.listener(move |this, _, window, cx| this.edit_zip_folder(id.clone(), &name, folder.as_deref(), window, cx)),
                ));
        }
        panel = panel.child({
            let id = id.clone();
            item("rename", Icon::Edit, tr!("Rename"))
                .on_click(cx.listener(move |this, _, window, cx| this.start_rename(&id, &name, window, cx)))
        });
        panel = panel.child(menu_separator()).child(remove_item().on_click(cx.listener(move |this, _, _, cx| {
            this.ask(Confirm::Remove(id.clone()), cx);
        })));
        Some(self.anchor_row_menu(menu.at, panel, cx))
    }

    fn render_group_menu(&self, v: &View, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let groups = heronite_mods::catalog::installed_mods(&v.g.list);
        let group = groups.iter().find(|group| group.id() == menu.id)?;
        if group.is_standalone(&v.g.list) {
            return None;
        }
        let members = group.members();
        let ids = members.iter().map(|(_, entry)| entry.id.clone()).collect::<Vec<_>>();
        let mut panel = menu_panel(MENU_W);
        if members.iter().any(|(_, entry)| entry.archive.is_some()) {
            let ids = ids.clone();
            panel = panel.child(item("reinstall", Icon::Refresh, tr!("Reinstall")).on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                let key = this.key.clone();
                this.service.update(cx, |service, cx| service.reinstall_downloads(&key, ids.clone(), cx));
                cx.notify();
            })));
        }

        let id = menu.id.clone();
        panel = panel.child(remove_item().on_click(cx.listener(move |this, _, _, cx| this.ask(Confirm::RemoveGroup(id.clone()), cx))));
        Some(self.anchor_row_menu(menu.at, panel, cx))
    }

    fn anchor_row_menu(&self, at: Point<Pixels>, panel: impl IntoElement, cx: &mut Context<Self>) -> AnyElement {
        let at = point(at.x - px(MENU_W - 24.), at.y + px(8.));
        deferred(
            div()
                .id("mods-menu-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }),
                )
                .child(anchored().position(at).snap_to_window_with_margin(px(8.)).child(
                    div().id("mods-menu").occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(panel),
                )),
        )
        .with_priority(40)
        .into_any_element()
    }
}
