use std::collections::HashMap;
use std::path::Path;

use crate::ui::controls::{button_sm, ButtonKind};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_mods::catalog::InstalledMod as InstalledGroup;

use heronite_mods::layers::{self, Layer};
use heronite_mods::order::LayerId;
use heronite_mods::order::{self, Level, Run};
use heronite_mods::{GameDirs, ModList, ModSource};
use std::collections::HashSet;

use super::render_conflicts::title_with_conflicts;
use super::reorder::{OrderList, OrderRow, OrderView};
use super::{ConflictRow, ModsPanel, View};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{card_box, toggle, toggle_inactive};
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::{icon, scroll_of, tooltip, tooltip_titled};

// Handles, numbers (or expanders), and switches use the same columns at
// every depth. Only the name reflects the nesting level.
fn order_header() -> Div {
    div().flex().items_center().gap(px(6.)).px(px(5.)).h(px(26.)).flex_none()
}

fn number_width(total: usize) -> Pixels {
    px(((total + 1).ilog10() as f32 + 1.).max(3.) * 8.)
}

fn order_number(position: usize, total: usize) -> Div {
    div()
        .flex_none()
        .w(number_width(total))
        .text_center()
        .text_size(px(11.5))
        .font_family(theme::font_mono())
        .text_color(theme::text_dim())
        .child((position + 1).to_string())
}

fn breadcrumbs(list: &ModList) -> HashMap<LayerId, String> {
    let mut result = HashMap::new();
    for group in heronite_mods::catalog::installed_mods(list) {
        match group {
            InstalledGroup::Downloads(files) => {
                let collection = files[0].1.name.as_str();
                for (_, entry) in files {
                    for layer in heronite_mods::layers::layers(entry).filter(|layer| layer.name() != collection) {
                        result.insert(layer.id(), collection.to_string());
                    }
                }
            }
            InstalledGroup::Fluffy { options, .. } => {
                let mut parents = Vec::new();
                for row in options.rows {
                    parents.truncate(row.depth);
                    if !row.part.dummy {
                        let path = std::iter::once(options.name).chain(parents.iter().copied());
                        let mut path: Vec<_> = path.collect();
                        path.dedup();
                        if path.last() == Some(&row.part.name.as_str()) {
                            path.pop();
                        }
                        let layer = Layer { entry: row.entry, part: Some((row.index, row.part)) };
                        result.insert(layer.id(), path.join(" › "));
                    }
                    parents.push(row.part.name.as_str());
                }
            }
        }
    }
    result
}

fn layer_source<'a>(layer: &'a Layer<'_>) -> Option<&'a str> {
    let name = layer.name();
    let download = layer.entry.download_name();
    if download != name {
        return Some(download);
    }
    layer.entry.archive.as_deref().and_then(|archive| Path::new(archive).file_stem()?.to_str()).filter(|stem| *stem != name)
}

pub(super) fn layer_labels(list: &ModList, layers: &[Layer<'_>]) -> HashMap<LayerId, String> {
    let paths = breadcrumbs(list);
    let mut path_counts = HashMap::new();
    let mut labels: HashMap<_, _> = layers
        .iter()
        .map(|layer| {
            let id = layer.id();
            let path = paths.get(&id).filter(|path| !path.is_empty());
            let label = path.map_or_else(|| layer.name().to_owned(), |path| format!("{path} › {}", layer.name()));
            *path_counts.entry(label.clone()).or_insert(0) += 1;
            (id, label)
        })
        .collect();
    for layer in layers {
        let label = labels.get_mut(&layer.id()).expect("each enabled layer has a label");
        if path_counts.get(label).is_some_and(|&count| count > 1) {
            if let Some(source) = layer_source(layer) {
                label.push_str(" · ");
                label.push_str(source);
            }
        }
    }
    labels
}

fn run_key(run: &Run, layers: &[Layer<'_>]) -> String {
    format!("{:?}-{}-{}", run.level, advanced_id(layers[run.range.start]), run.range.len())
}

fn flatten<'a>(
    runs: &'a [Run],
    depth: usize,
    layers: &[Layer<'_>],
    open: &HashSet<String>,
    visible: &[bool],
    rows: &mut Vec<(&'a Run, usize)>,
) {
    for run in runs {
        if !visible[run.range.clone()].iter().any(|v| *v) {
            continue;
        }
        rows.push((run, depth));
        if open.contains(&run_key(run, layers)) {
            flatten(&run.children, depth + 1, layers, open, visible, rows);
        }
    }
}

impl ModsPanel {
    pub(super) fn order_shortcuts(window: &Window, cx: &mut Context<Self>) -> Subscription {
        let handle = window.window_handle();
        let weak = cx.entity().downgrade();
        cx.intercept_keystrokes(move |ev, window, cx| {
            let key = &ev.keystroke;
            let mods = &key.modifiers;
            if handle != window.window_handle() || !mods.control || mods.alt || mods.shift || mods.platform {
                return;
            }
            let redo = match key.key.as_str() {
                "z" => false,
                "y" => true,
                _ => return,
            };
            let Some(panel) = weak.upgrade() else { return };
            if !panel.read(cx).advanced_order
                || panel.read(cx).confirm.is_some()
                || panel.read(cx).order_filter.input.focus_handle(cx).is_focused(window)
            {
                return;
            }
            cx.stop_propagation();
            panel.update(cx, |this, cx| {
                if !this.reorder.dragging() {
                    this.history(redo, cx);
                }
            });
        })
    }

    pub(super) fn open_order(&mut self, selection: HashSet<LayerId>, cx: &mut Context<Self>) {
        self.menu = None;
        self.confirm = None;
        self.reorder.clear_selection(OrderList::Advanced);
        self.reorder.pending_selection = selection;
        self.advanced_order = true;
        cx.notify();
    }

    pub(super) fn close_order(&mut self) {
        self.advanced_order = false;
        self.layer_conflicts = Default::default();
        self.reorder.pending_selection.clear();
        self.reorder.pending_overwrite = None;
        self.reorder.clear_selection(OrderList::Advanced);
        self.reorder.cancel();
    }

    fn history(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.reorder.history.step(redo, |current, next| self.service.update(cx, |s, cx| s.restore_order(&self.key, current, next, cx))) {
            self.reorder.clear_selection(OrderList::Advanced);
        }
        cx.notify();
    }

    pub(super) fn advanced_order_dialog(&mut self, v: &View, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.advanced_order {
            return None;
        }
        let layers = order::installed_layers(&v.g.list);
        let ids: Vec<_> = layers.iter().map(Layer::id).collect();
        if self.reorder.history.invalidate_if_changed(&ids) {
            self.reorder.clear_selection(OrderList::Advanced);
        }
        let active: HashSet<_> = layers::enabled_layers(&v.g.list).into_iter().map(|l| l.id()).collect();
        // Split runs of a mod share its switch, including when a single
        // archive supplies options to several different Fluffy menus.
        let mut owners = HashMap::new();
        for group in heronite_mods::catalog::installed_mods(&v.g.list) {
            if !group.is_standalone(&v.g.list) {
                let id = group.id();
                owners.extend(group.layer_ids().into_iter().map(|layer| (layer, id.clone())));
            }
        }
        let labels = layer_labels(&v.g.list, &layers);
        let query = self.order_filter.query(cx);
        let terms: Vec<_> = query.split_whitespace().collect();
        let visible: Vec<_> = ids
            .iter()
            .zip(&layers)
            .map(|(id, layer)| {
                let conflict = v.g.conflicts.as_ref().and_then(|c| c.per_layer.get(id)).is_some_and(|c| c.has_conflicts());
                self.order_filter.mode.matches_layer(layer.entry, &labels[id], &terms, active.contains(id), conflict)
            })
            .collect();
        let tree = order::hierarchy(&v.g.list, &layers);
        let groups: HashSet<_> = tree
            .iter()
            .flat_map(|r| std::iter::once(r).chain(&r.children))
            .filter(|r| !r.children.is_empty())
            .map(|r| run_key(r, &layers))
            .collect();
        self.reorder.search_groups(&query, &groups);
        // Resolve the conflict shortcut once. From here on it is an ordinary
        // selection, with only visible leaf rows as drag and bulk-action targets.
        let pending = std::mem::take(&mut self.reorder.pending_selection);
        if !pending.is_empty() {
            for run in tree.iter().flat_map(|run| std::iter::once(run).chain(&run.children)) {
                if !run.children.is_empty() && ids[run.range.clone()].iter().any(|id| pending.contains(id)) {
                    self.reorder.open.insert(run_key(run, &layers));
                }
            }
        }
        let mut shown = Vec::new();
        flatten(&tree, 0, &layers, &self.reorder.open, &visible, &mut shown);
        if !pending.is_empty() {
            self.reorder.select_layers(
                shown
                    .iter()
                    .filter(|(run, _)| run.level == Level::Layer && pending.contains(&ids[run.range.start]))
                    .map(|(run, _)| run_key(run, &layers)),
            );
        }
        let keys: Vec<_> = shown.iter().map(|(run, _)| run_key(run, &layers)).collect();
        // The Overwrite shortcut originates on a visible leaf. Resolve its
        // row key without ever manufacturing a layer ID for the writable folder.
        let mut reveal_overwrite = false;
        if let Some(source) = self.reorder.pending_overwrite.take() {
            if let Some(index) = shown.iter().position(|(run, _)| run.level == Level::Layer && ids[run.range.start] == source) {
                self.reorder.select_overwrite(keys[index].clone());
                reveal_overwrite = true;
            }
        }
        self.reorder.retain_visible(OrderList::Advanced, &keys);
        let scroll = scroll_of(format!("mods-advanced-order:{}", self.key), cx);
        let mut body =
            div().id("mods-order-body").flex().flex_col().gap(px(12.)).min_h(relative(1.)).on_click(cx.listener(|this, _, _, cx| {
                this.reorder.clear_selection(OrderList::Advanced);
                cx.notify();
            }));
        if !v.g.list.active {
            body = body
                .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("Turn on Play with mods to use this order.")));
        }
        body = body.child(self.filters(OrderList::Advanced, cx));
        let mut tools = div().flex().flex_wrap().items_center().gap(px(6.));
        if !groups.is_empty() {
            let open = groups.is_subset(&self.reorder.open);
            tools = tools.child(
                button_sm("mods-all-groups", ButtonKind::Ghost, if open { tr!("Collapse all") } else { tr!("Expand all") }).on_click(
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.reorder.open = if open { HashSet::new() } else { groups.clone() };
                        cx.notify();
                    }),
                ),
            );
        }
        let mut selected = Vec::new();
        let mut inherited = Vec::with_capacity(shown.len());
        let mut selected_end = 0;
        // In preorder, descendants occupy the rest of their parent's span.
        // They get the same visual selection without becoming extra targets.
        for ((run, _), key) in shown.iter().zip(&keys) {
            inherited.push(run.range.start < selected_end);
            if self.reorder.selected(OrderList::Advanced, key) {
                selected.push(run);
                selected_end = selected_end.max(run.range.end);
            }
        }
        if selected.len() > 1 {
            let ids = std::rc::Rc::new(selected.iter().flat_map(|run| ids[run.range.clone()].iter().cloned()).collect::<HashSet<_>>());
            let mut actions = div().flex().flex_1().flex_wrap().justify_end().gap(px(5.));
            for (on, label) in [(true, tr!("Enable")), (false, tr!("Disable"))] {
                let ids = ids.clone();
                actions = actions.child(button_sm(format!("mods-layers-{on}"), ButtonKind::Glass, label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.service.update(cx, |service, cx| service.set_layers_enabled(&this.key, &ids, on, cx));
                        this.reorder.clear_selection(OrderList::Advanced);
                        cx.notify();
                    },
                )));
            }
            let packages = ids.iter().map(|id| id.mod_id.clone()).collect();
            tools = tools.child(actions.child(self.delete_button(packages, cx)));
        } else {
            tools = tools.child(div().flex().flex_1().min_w(px(195.)).justify_end().child(super::render_selection::selection_hint()));
        }
        body = body.child(tools);
        let has_writes = v.g.conflicts.as_ref().is_some_and(|c| c.per_layer.values().any(|row| row.overwritten > 0));
        let show_overwrite = self.reorder.overwrite_selected() || self.order_filter.mode.matches_overwrite(&terms, has_writes);
        if shown.is_empty() && !show_overwrite {
            body = body.child(self.no_matches(OrderList::Advanced, cx));
        } else {
            let dirs = self.service.read(cx).root().game(&self.key);
            let view = self.order_view(
                OrderList::Advanced,
                shown
                    .iter()
                    .zip(&keys)
                    .map(|((r, _), key)| {
                        let span = ids[r.range.clone()].to_vec();
                        OrderRow { key: key.clone(), layers: span.clone(), anchors: span }
                    })
                    .collect(),
                scroll.clone(),
            );
            if !pending.is_empty() && self.layer_conflicts.expanded.is_none() {
                if let Some(index) = shown.iter().position(|(run, _)| run.level == Level::Layer && pending.contains(&ids[run.range.start]))
                {
                    view.reveal(index, window);
                }
            }
            let mut rows = card_box().p(px(5.));
            for (position, &index) in view.order.iter().enumerate() {
                let (run, depth) = shown[index];
                let first = run.range.start;
                let indent = px(depth as f32 * 16.);
                let key = &keys[index];
                let open = self.reorder.open.contains(key);
                let owner = owners.get(&ids[first]).map(String::as_str);
                let paused = owner.is_some_and(|id| v.g.list.paused_groups.contains(id));
                let row = if run.level == Level::Layer {
                    self.advanced_layer(
                        layers[first],
                        &view,
                        index,
                        first,
                        indent,
                        &dirs,
                        &labels,
                        &v.g,
                        active.contains(&ids[first]),
                        paused,
                        cx,
                    )
                    .into_any_element()
                } else {
                    let switch_id = format!("mods-order-toggle-{key}");
                    let switch = match (run.level, owner) {
                        (Level::Mod, Some(id)) => self.group_switch(switch_id, id, paused, cx),
                        _ => self.package_switch(switch_id, layers[first].entry, owner, paused, cx).0,
                    };
                    let key = key.clone();
                    let n = run.range.len();
                    let shown = visible[run.range.clone()].iter().filter(|x| **x).count();
                    let label = if run.level == Level::Mod { tr!("Mod") } else { tr!("Package") };
                    order_header()
                        .child(self.reorder_handle(&key, &view, index, run.name.clone().into(), cx).h(px(24.)))
                        .child(
                            button_sm(format!("open-{key}"), ButtonKind::Ghost, if open { "▾" } else { "▸" })
                                .flex_none()
                                .h(px(24.))
                                .w(number_width(ids.len()))
                                .px_0()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if !this.reorder.open.remove(&key) {
                                        this.reorder.open.insert(key.clone());
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(div().ml(indent).text_xs().text_color(theme::text_dim()).child(label))
                        .child(div().flex_1().min_w_0().truncate().text_sm().child(run.name.clone()))
                        .child(div().text_xs().text_color(theme::text_muted()).child(if shown == n {
                            format!("{n}")
                        } else {
                            format!("{shown} / {n}")
                        }))
                        .child(switch)
                        .into_any_element()
                };
                let row = div()
                    .rounded(px(theme::R_ITEM))
                    .when(depth > 0 || open, |row| row.bg(theme::white_a(0.045)))
                    .when(inherited[index], |row| row.bg(theme::accent_alpha(0.18)))
                    .child(row)
                    .into_any_element();
                rows = rows.child(self.order_row(&view, index, position, row, cx));
            }
            // Render in the same card, outside the movable row indices.
            if show_overwrite {
                rows = rows.child(self.overwrite_row(ids.len(), !shown.is_empty(), &dirs, cx));
                if reveal_overwrite {
                    scroll.scroll_to_bottom();
                }
            }
            body = body.child(self.order_drop_area(rows, &view, cx));
        }
        let width = (f32::from(crate::ui::content_size(window).width) - 24.).clamp(310., 800.);
        let entity = cx.entity().downgrade();
        Some(dialog_scrolled(
            DialogProps::new("mods-advanced-order", Icon::DragIndicator, tr!("Load Order"), width)
                .lead(tr!("Mods load from top to bottom. If two mods provide the same file, the later mod overrides the earlier one."))
                .height(super::MOD_DIALOG_HEIGHT)
                .priority(50),
            &scroll,
            body.into_any_element(),
            None,
            move |_, cx| {
                entity
                    .update(cx, |this, cx| {
                        this.close_order();
                        cx.notify();
                    })
                    .ok();
            },
        ))
    }

    fn overwrite_row(&self, total: usize, separator: bool, dirs: &GameDirs, cx: &mut Context<Self>) -> Div {
        let title = div()
            .id("mods-overwrite-title")
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(px(12.5))
            .child(tr!("Overwrite"))
            .tooltip(tooltip_titled(
                tr!("Overwrite · Always last"),
                tr!("Some games and mods write cache files, logs, settings and other data to the game folder. Since the other layers are read-only, Heronite saves those changes here and keeps them between launches."),
            ));
        let header = order_header()
            .rounded(px(theme::R_ITEM))
            .when(self.reorder.overwrite_selected(), |row| row.bg(theme::accent_alpha(0.18)))
            .child(div().flex_none().flex().items_center().justify_center().w(px(20.)).child(icon(Icon::Lock, px(15.), theme::text_dim())))
            .child(order_number(total, total))
            .child(title)
            .child(self.layer_files_button("mods-overwrite", dirs.overwrite(), cx).h(px(24.)))
            .child(toggle("mods-overwrite-toggle", true, true).tooltip(tooltip(tr!("Always enabled"))));
        div().flex_none().when(separator, |row| row.border_t_1().border_color(theme::row_separator())).child(header)
    }

    fn advanced_layer(
        &self,
        layer: Layer<'_>,
        view: &OrderView,
        index: usize,
        position: usize,
        indent: Pixels,
        dirs: &GameDirs,
        labels: &HashMap<LayerId, String>,
        game: &crate::services::mods::GameMods,
        active: bool,
        paused: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let layer_id = layer.id();
        let id = advanced_id(layer);
        let label = &labels[&layer_id];
        let mut details = String::new();
        if let Some((_, part)) = layer.part {
            if !part.key.is_empty() {
                details.push_str(&format!("\n{}", tr!("Option folder: {path}", path = part.key.clone())));
            }
        }
        if let Some(archive) = &layer.entry.archive {
            details.push_str(&format!("\n{}", tr!("Archive: {name}", name = archive.clone())));
        }
        if let ModSource::Nexus { file_id, .. } = layer.entry.source {
            details.push_str(&format!("\n{}", tr!("Nexus file ID: {id}", id = file_id)));
        }
        let conflict_row = ConflictRow::Layer(layer_id.clone());
        let conflicts = game.conflicts.as_ref().and_then(|conflicts| conflicts.per_layer.get(&layer_id));
        let badges = conflicts.map(|c| self.conflict_badges(&id, &conflict_row, c, true, cx)).unwrap_or_default();
        let title = div()
            .id(format!("{id}-label"))
            .min_w_0()
            .truncate()
            .text_size(px(12.5))
            .when(!active, |title| title.text_color(theme::text_dim()))
            .child(label.clone());
        let title = if details.is_empty() {
            title.tooltip(tooltip(label.clone()))
        } else {
            title.tooltip(tooltip_titled(label.clone(), details.trim().to_owned()))
        };
        // Reflect the saved switch even when a paused group, a package lock
        // or an unmet requirement keeps the layer out of the overlay.
        let requested = layer.part.map_or(layer.entry.enabled, |(_, part)| part.enabled);
        let locked = paused || (layer.part.is_some() && !layer.entry.enabled);
        let switch_id = format!("{id}-toggle");
        let switch = if requested && !active && !locked { toggle_inactive(switch_id, true) } else { toggle(switch_id, requested, locked) };
        let tip = if paused {
            super::render_fluffy::paused_group_message().to_owned()
        } else if locked {
            tr!(
                "To configure {option}, you must enable {package}.",
                option = layer.name().to_owned(),
                package = layer.entry.download_name().to_owned()
            )
        } else if let Some((_, part)) = layer.part.filter(|(_, part)| requested && !active && !part.requirements.is_empty()) {
            tr!("Waiting for required mods: {names}", names = part.requirements.join(", "))
        } else if requested {
            tr!("Disable").to_owned()
        } else {
            tr!("Enable").to_owned()
        };
        let switch = switch.tooltip(tooltip(tip)).on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            if locked {
                return;
            }
            this.reorder.clear_selection(OrderList::Advanced);
            this.close_conflicts();
            this.service
                .update(cx, |service, cx| service.set_layers_enabled(&this.key, &HashSet::from([layer_id.clone()]), !requested, cx));
            cx.notify();
        }));
        let header = order_header()
            .child(self.reorder_handle(&id, view, index, layer.name().to_owned().into(), cx).h(px(24.)))
            .child(order_number(position, labels.len()))
            .child(title_with_conflicts(title, badges).ml(indent).flex_1())
            .child(self.layer_files_button(&id, layer.path(dirs), cx).h(px(24.)))
            .child(switch);
        let mut row = div().id(id).flex().flex_col().rounded(px(theme::R_ITEM)).child(header);
        if let Some(conflicts) = conflicts.filter(|_| self.layer_conflicts.expanded.as_ref() == Some(&conflict_row)) {
            row = self.expanded_row(row, game, &conflict_row, &conflicts.files, cx);
        }
        row
    }
}

fn advanced_id(layer: Layer<'_>) -> String {
    format!("advanced-{}-{}", layer.entry.id, layer.part.map_or_else(|| "mod".into(), |(i, _)| i.to_string()))
}
