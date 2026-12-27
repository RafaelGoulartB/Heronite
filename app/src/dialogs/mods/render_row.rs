use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_images::ImageRef;
use heronite_mods::order::{BasicRow, LayerId};
use heronite_mods::{ModEntry, ModSource};

use super::render_conflicts::mod_conflict_list;
use super::render_fluffy::paused_group_message;
use super::{format, Confirm, ConflictRow, ModsPanel, View};
use crate::dialogs::art_images::picture;
use crate::icons::Icon;
use crate::pages::{status_pill, tag_pill};
use crate::services::mods::GameMods;
use crate::theme;
use crate::ui::controls::{button_sm, toggle, ButtonKind};
use crate::ui::fields;
use crate::ui::icon;

mod group;

const MOD_THUMB_SIZE: f32 = 44.;
const FILE_THUMB_SIZE: f32 = 26.;

#[derive(Clone)]
pub(super) struct LayerDrag {
    pub ids: Vec<LayerId>,
    pub name: SharedString,
    pub from: usize,
}

impl LayerDrag {
    fn placement(&self, index: usize, target: &[LayerId]) -> Option<bool> {
        (self.from != index && target.iter().any(|id| !self.ids.contains(id))).then_some(self.from < index)
    }
}

struct DragChip(SharedString);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ModRowKind {
    Standalone,
    Download,
    ManagedDownload,
}

impl Render for DragChip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::ui::glass::glass_menu_surface(theme::R_ITEM)
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .text_size(px(13.5))
            .text_color(theme::text_primary())
            .child(icon(Icon::DragIndicator, px(16.), theme::text_dim()))
            .child(self.0.clone())
    }
}

pub(super) fn drag_handle(id: &str, drag: LayerDrag) -> Stateful<Div> {
    div()
        .id(format!("mods-drag-{id}"))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(20.))
        .h(px(40.))
        .rounded(px(6.))
        .cursor(CursorStyle::OpenHand)
        .hover(|s| s.bg(theme::white_a(0.06)))
        .tooltip(crate::ui::tooltip(tr!("Drag to change the order")))
        .on_drag(drag, |d, _, _, cx| cx.new(|_| DragChip(d.name.clone())))
        .child(icon(Icon::DragIndicator, px(18.), theme::text_dim()))
}

fn metadata_badge(id: String, label: &'static str, hint: &'static str) -> Stateful<Div> {
    div().id(id).flex_none().tooltip(crate::ui::tooltip(hint)).child(tag_pill(label))
}

fn split_order_badge(id: &str) -> Stateful<Div> {
    metadata_badge(
        format!("mods-split-order-{id}"),
        tr!("Split load order"),
        tr!("Other layers sit between this collection’s options. See Advanced Load Order for their positions."),
    )
}

fn row_title(name: impl Into<SharedString>, version: Option<&str>) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.))
        .child(div().min_w_0().truncate().text_size(px(14.)).font_weight(theme::W_500).child(name.into()))
        .children(version.map(|version| div().flex_none().text_size(px(12.)).text_color(theme::text_dim()).child(version.to_string())))
}

fn row_meta(compact: bool) -> Div {
    div()
        .flex()
        .when(!compact, |row| row.flex_wrap().overflow_hidden())
        .items_center()
        .gap_x(px(7.))
        .gap_y(px(3.))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
}

fn row_details(thumb: Div, title: impl IntoElement, meta: Div, compact: bool) -> Div {
    let details = div().flex().flex_1().min_w_0();
    let details = if compact {
        details
            .items_center()
            .gap(px(6.))
            .child(div().min_w_0().overflow_hidden().child(title))
            .child(div().id("archive-badges").flex_none().max_w(relative(0.60)).overflow_x_scroll().child(meta))
    } else {
        details.flex_col().gap(px(3.)).child(title).child(meta)
    };
    div().flex().flex_1().min_w_0().items_center().gap(px(if compact { 7. } else { 12. })).child(thumb).child(details)
}

/// For each mod, the names of the mods that list it as a dependency
/// (Thunderstore: `Namespace-Name`).
pub(super) fn needed_by(g: &GameMods) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for m in &g.list.mods {
        for dep in &m.depends_on {
            let owner = g.list.mods.iter().find(|o| match &o.source {
                ModSource::Thunderstore { namespace, name, .. } => format!("{namespace}-{name}").eq_ignore_ascii_case(dep),
                _ => false,
            });
            if let Some(o) = owner {
                out.entry(o.id.clone()).or_default().push(m.name.clone());
            }
        }
    }
    out
}

impl ModsPanel {
    fn row_frame(&self, id: &str) -> Stateful<Div> {
        div().id(format!("mods-row-{id}")).flex().flex_col().rounded(px(theme::R_ITEM))
    }

    pub(super) fn layer_drop_target(
        &self,
        row: Stateful<Div>,
        position: usize,
        ids: Vec<LayerId>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let anchors = ids.clone();
        row.drag_over::<LayerDrag>(move |s, drag, _, _| match drag.placement(position, &anchors) {
            Some(true) => s.border_b_2().border_color(theme::accent()),
            Some(false) => s.border_t_2().border_color(theme::accent()),
            None => s,
        })
        .on_drop::<LayerDrag>(cx.listener(move |this, drag: &LayerDrag, _, cx| {
            cx.stop_propagation();
            if let Some(after) = drag.placement(position, &ids) {
                let key = this.key.clone();
                this.service.update(cx, |service, cx| service.move_layers(&key, &drag.ids, &ids, after, cx));
            }
        }))
    }

    fn configure_button(&self, id: String, configuring: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let label = if configuring { tr!("Hide options") } else { tr!("Configure") };
        let kind = if configuring { ButtonKind::Glass } else { ButtonKind::Ghost };
        button_sm(format!("mods-configure-{id}"), kind, label).on_click(cx.listener(move |this, _, _, cx| {
            this.configuring = (this.configuring.as_deref() != Some(id.as_str())).then(|| id.clone());
            cx.notify();
        }))
    }

    fn removal_prompt(&self, id: &str, message: impl Into<SharedString>, confirm: Stateful<Div>, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .py(px(14.))
            .child(div().flex_1().text_size(px(13.5)).line_height(px(19.)).child(message.into()))
            .child(button_sm(format!("mods-rm-no-{id}"), ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                this.confirm = None;
                cx.notify();
            })))
            .child(confirm)
    }

    fn more_button(&self, id: &str, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = id.to_string();
        div()
            .id(format!("mods-more-{id}"))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(32.))
            .rounded_full()
            .bg(if self.menu.as_ref().is_some_and(|m| m.id == id) { theme::white_a(0.10) } else { transparent_black() })
            .child(icon(Icon::MoreHoriz, px(20.), theme::text_muted()))
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::white_a(0.10)))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.open_menu(&id, ev.position(), cx)))
            })
            .when(!enabled, |button| button.opacity(0.4).tooltip(crate::ui::tooltip(paused_group_message())))
    }

    pub(super) fn mod_row(
        &mut self,
        v: &View,
        m: &ModEntry,
        needed: &[String],
        kind: ModRowKind,
        basic: Option<(usize, BasicRow<'_>)>,
        collection: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = m.id.clone();
        let conflicts = v.g.conflicts.as_ref().and_then(|c| c.per_mod.get(&m.id)).filter(|_| m.enabled);
        let conflict_row = ConflictRow::Mod(id.clone());
        let expanded = self.expanded.contains(&conflict_row);
        let download = kind != ModRowKind::Standalone;
        let paused = collection.is_some_and(|group| v.g.list.paused_groups.contains(group));
        let configurable = !download && m.fluffy.is_some();
        let configuring = configurable && self.configuring.as_deref() == Some(id.as_str());
        let name: SharedString = if download { m.download_name().to_string() } else { m.name.clone() }.into();
        let has_selected_parts = m.fluffy.as_ref().is_none_or(|parts| parts.iter().any(|part| part.enabled && !part.dummy));
        let enabled = m.enabled && has_selected_parts;

        let mut row = self.row_frame(&id);
        let split = basic.as_ref().is_some_and(|(_, basic)| basic.split);
        let handle = if let Some((position, basic)) = basic {
            row = self.layer_drop_target(row, position, basic.anchors, cx);
            Some(LayerDrag { ids: basic.layers, name: name.clone(), from: position })
        } else {
            None
        };

        if !paused && self.confirm == Some(Confirm::Remove(id.clone())) {
            let rid = id.clone();
            let confirm = button_sm(format!("mods-rm-yes-{id}"), ButtonKind::Danger, tr!("Remove"))
                .on_click(cx.listener(move |this, _, _, cx| this.remove_mod(&rid, cx)));
            return row
                .child(self.removal_prompt(
                    &id,
                    tr!("Remove {name}? Its files are deleted; the game is not touched.", name = name.to_string()),
                    confirm,
                    cx,
                ))
                .into_any_element();
        }

        let sw = (kind != ModRowKind::ManagedDownload).then(|| {
            let id = id.clone();
            let needs_choices =
                m.fluffy.as_ref().is_some_and(|parts| !has_selected_parts && !matches!(parts.as_slice(), [part] if !part.dummy));
            let collection = collection.map(str::to_owned);
            toggle(SharedString::from(format!("mods-sw-{id}")), enabled, paused || needs_choices)
                .when(paused, |switch| switch.tooltip(crate::ui::tooltip(paused_group_message())))
                .when(!paused, |switch| {
                    switch.on_click(cx.listener(move |this, _, _, cx| this.set_enabled(&id, collection.as_deref(), !enabled, cx)))
                })
        });
        let thumb = self.thumb(m, if download { FILE_THUMB_SIZE } else { MOD_THUMB_SIZE }, cx);

        let title: AnyElement = match &self.rename {
            Some(r) if r.id == id && !paused => div()
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" {
                        this.rename = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(fields::input_box(&r.input, false))
                .into_any_element(),
            _ => row_title(name.clone(), m.version.as_deref()).into_any_element(),
        };

        let mut meta = row_meta(download);
        if !download {
            meta = meta.child(metadata_badge(format!("mods-source-{id}"), format::source_label(&m.source), tr!("Download source")));
        }
        if m.fluffy.is_some() && kind != ModRowKind::ManagedDownload {
            meta = meta.child(metadata_badge(
                format!("mods-fluffy-{id}"),
                tr!("Fluffy"),
                tr!("Heronite manages this download as a Fluffy package."),
            ));
        }
        if let Some(author) = m.author.clone().filter(|a| !download && !a.is_empty()) {
            meta = meta.child(div().min_w_0().max_w(px(150.)).truncate().child(author));
        }
        if split {
            meta = meta.child(split_order_badge(&id));
        }
        if kind == ModRowKind::Download {
            if let Some([part]) = m.fluffy.as_deref() {
                if let Some(parent) = &part.addon_for {
                    meta = meta.child(div().truncate().child(tr!("Add-on for {name}", name = parent.clone())));
                }
                if !part.requirements.is_empty() {
                    let names = part.requirements.join(", ");
                    let waiting = enabled && v.g.conflicts.is_some() && conflicts.is_none();
                    let label = if waiting {
                        tr!("Waiting for required mods: {names}", names = names)
                    } else {
                        tr!("Requires {names}", names = names)
                    };
                    meta = meta.child(div().truncate().when(waiting, |d| d.text_color(theme::warning())).child(label));
                }
            }
        }
        let misplaced = v.misplaced.contains(&m.id);
        let checking = misplaced && self.checking.contains(&id);
        if misplaced {
            let id = id.clone();
            meta = meta.child(
                div()
                    .id(SharedString::from(format!("mods-check-{id}")))
                    .flex_none()
                    .cursor_pointer()
                    .opacity(if checking { 1. } else { 0.92 })
                    .hover(|s| s.opacity(1.))
                    .tooltip(crate::ui::tooltip(tr!("The game will probably not see this mod. Click to see why.")))
                    .child(status_pill(tr!("Check files"), theme::warning()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.checking.remove(&id) {
                            this.checking.insert(id.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        if let Some(c) = conflicts {
            meta = meta.children(self.conflict_badges(&id, &conflict_row, c, false, cx));
        }
        if !needed.is_empty() {
            meta = meta
                .child(div().min_w_0().truncate().text_color(theme::text_dim()).child(tr!("Needed by {names}", names = needed.join(", "))));
        }

        let update = m.update.as_ref().map(|u| {
            let id = id.clone();
            let label = match &m.version {
                Some(from) => tr!("Update {from} \u{2192} {to}", from = from.clone(), to = u.version.clone()),
                None => tr!("Update to {to}", to = u.version.clone()),
            };
            div()
                .id(SharedString::from(format!("mods-update-{id}")))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .h(px(26.))
                .px(px(10.))
                .rounded_full()
                .bg(theme::accent_tint())
                .text_size(px(12.5))
                .text_color(theme::accent())
                .child(icon(Icon::Update, px(14.), theme::accent()))
                .child(label)
                .when(!paused, |button| {
                    button.cursor_pointer().hover(|s| s.bg(theme::accent_tint_border())).on_click(cx.listener(move |this, _, _, cx| {
                        let key = this.key.clone();
                        this.service.update(cx, |s, cx| s.update(&key, &id, cx));
                    }))
                })
                .when(paused, |button| button.opacity(0.4).tooltip(crate::ui::tooltip(paused_group_message())))
        });

        let configure = configurable.then(|| self.configure_button(id.clone(), configuring, cx));
        let visibility = collection
            .or(configuring.then_some(id.as_str()))
            .filter(|_| m.fluffy.is_some())
            .map(|scope| self.fluffy_archive_visibility_button(v, scope, &id, cx));
        let more = self.more_button(&id, !paused, cx);

        row = row.child(
            div()
                .flex()
                .items_center()
                .gap(px(if download { 6. } else { 10. }))
                .px(px(if download { 4. } else { 6. }))
                .py(px(if download { 2. } else { 8. }))
                .children(handle.map(|drag| drag_handle(&id, drag)))
                .children(sw)
                .child(row_details(thumb, title, meta, download).when(!m.enabled || paused, |d| d.opacity(0.55)))
                .children(update)
                .children(configure)
                .children(visibility)
                .child(more),
        );
        if checking {
            row = row.child(self.check_files(m, paused, cx));
        }
        if expanded {
            if let Some(c) = conflicts {
                row = row.child(mod_conflict_list(&v.g, c));
            }
        }
        if configuring {
            row = row.child(self.fluffy_options(v, &id, &[id.as_str()], cx));
        }
        row.into_any_element()
    }

    fn check_files(&self, m: &ModEntry, paused: bool, cx: &mut Context<Self>) -> Div {
        let id = m.id.clone();
        let c: Hsla = theme::warning().into();
        let mut actions = div().flex().flex_wrap().gap(px(8.)).child({
            let id = id.clone();
            button_sm(SharedString::from(format!("mods-check-open-{id}")), ButtonKind::Glass, tr!("Open folder")).on_click(cx.listener(
                move |this, _, _, cx| {
                    let dir = this.mod_dir(&id, cx);
                    this.open_dir(dir, cx);
                },
            ))
        });
        if let Some(url) = m.source.page_url() {
            actions = actions.child(
                button_sm(SharedString::from(format!("mods-check-page-{id}")), ButtonKind::Glass, tr!("Open mod page"))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_url(url.clone(), cx))),
            );
        }
        if !paused && m.archive.is_some() {
            let id = id.clone();
            actions = actions.child(
                button_sm(SharedString::from(format!("mods-check-again-{id}")), ButtonKind::Glass, tr!("Reinstall")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let key = this.key.clone();
                        this.service.update(cx, |s, cx| s.reinstall(&key, &id, cx));
                    },
                )),
            );
        }
        if !paused {
            actions = actions.child(
                button_sm(SharedString::from(format!("mods-check-remove-{id}")), ButtonKind::Ghost, tr!("Remove"))
                    .on_click(cx.listener(move |this, _, _, cx| this.ask(Confirm::Remove(id.clone()), cx))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .mx(px(36.))
            .mb(px(8.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(12.))
            .bg(Hsla { a: 0.09, ..c })
            .border_1()
            .border_color(Hsla { a: 0.24, ..c })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(theme::W_500)
                            .text_color(theme::text_primary())
                            .child(tr!("The game will probably not see this mod")),
                    )
                    .child(div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_muted()).child(tr!(
                        "Its files were installed, but none of them is in a folder the game has, so they are not where the game looks. Compare the mod's folder with the instructions on its page. If they name a folder, set it in Game \u{2192} Mods go into and reinstall."
                    ))),
            )
            .child(actions)
    }

    fn thumb(&mut self, m: &ModEntry, size: f32, cx: &mut Context<Self>) -> Div {
        let (radius, initial_size) = if size == FILE_THUMB_SIZE { (6., 11.) } else { (10., 17.) };
        let dirs = self.service.read(cx).root().game(&self.key);
        let preview = m.fluffy.iter().flatten().enumerate().find_map(|(i, part)| part.preview(&dirs, &m.id, i));
        let mut chain: Vec<_> = preview.into_iter().map(ImageRef::File).collect();
        chain.extend(m.picture.as_ref().filter(|url| url.starts_with("http")).cloned().map(ImageRef::Url));
        let src = if chain.is_empty() {
            None
        } else {
            self.images.update(cx, |im, _| im.get(&format!("mod:{}:{}", m.id, m.installed_at), chain, size, size))
        };
        match src {
            Some(src) => picture(Some(src)).size(px(size)).flex_none().rounded(px(radius)),
            None => div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(size))
                .rounded(px(radius))
                .bg(theme::white_a(0.07))
                .text_size(px(initial_size))
                .font_family(theme::font_heading())
                .text_color(theme::text_muted())
                .child(format::initial(&m.name)),
        }
    }
}
