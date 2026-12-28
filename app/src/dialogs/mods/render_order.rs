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
use crate::ui::controls::card_box;
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::{scroll_of, tooltip, tooltip_titled};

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
            if !panel.read(cx).advanced_order || panel.read(cx).confirm.is_some() {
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

    pub(super) fn open_order(&mut self, highlighted: HashSet<LayerId>, cx: &mut Context<Self>) {
        self.menu = None;
        self.confirm = None;
        self.close_conflicts();
        self.reorder.clear_selection(OrderList::Advanced);
        self.reorder.reveal_highlights = !highlighted.is_empty();
        self.reorder.highlighted = highlighted;
        self.advanced_order = true;
        cx.notify();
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
        let visible: Vec<_> = ids
            .iter()
            .map(|id| {
                (self.reorder.show_inactive || active.contains(id))
                    && (!self.reorder.conflicts_only
                        || v.g.conflicts.as_ref().and_then(|c| c.per_layer.get(id)).is_some_and(|c| c.has_conflicts()))
            })
            .collect();
        let tree = order::hierarchy(&v.g.list, &layers);
        let reveal = std::mem::take(&mut self.reorder.reveal_highlights);
        // In-place highlights keep the open file list and its scroll position.
        let scroll_to_highlight = reveal && self.expanded.is_none();
        if reveal {
            for run in tree.iter().flat_map(|run| std::iter::once(run).chain(&run.children)) {
                if !run.children.is_empty() && ids[run.range.clone()].iter().any(|id| self.reorder.highlighted.contains(id)) {
                    self.reorder.open.insert(run_key(run, &layers));
                }
            }
        }
        let mut shown = Vec::new();
        flatten(&tree, 0, &layers, &self.reorder.open, &visible, &mut shown);
        let labels = layer_labels(&v.g.list, &layers);
        let scroll = scroll_of(format!("mods-advanced-order:{}", self.key), cx);
        let mut body = div().flex().flex_col().gap(px(12.));
        if !v.g.list.active {
            body = body
                .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("Turn on Play with mods to use this order.")));
        }
        let mut tools = div().flex().flex_wrap().items_center().gap(px(6.));
        for (kind, label, checked) in
            [(0, tr!("Active only"), !self.reorder.show_inactive), (1, tr!("Conflicts only"), self.reorder.conflicts_only)]
        {
            tools = tools.child(
                button_sm(format!("mods-filter-{kind}"), if checked { ButtonKind::Primary } else { ButtonKind::Glass }, label).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if kind == 0 {
                            this.reorder.show_inactive = checked
                        } else {
                            this.reorder.conflicts_only = !checked
                        }
                        this.reorder.clear_selection(OrderList::Advanced);
                        cx.notify();
                    }),
                ),
            );
        }
        let groups: HashSet<_> = tree
            .iter()
            .flat_map(|r| std::iter::once(r).chain(&r.children))
            .filter(|r| !r.children.is_empty())
            .map(|r| run_key(r, &layers))
            .collect();
        if !groups.is_empty() {
            let open = groups.is_subset(&self.reorder.open);
            tools = tools.child(
                button_sm("mods-all-groups", ButtonKind::Ghost, if open { tr!("Collapse all") } else { tr!("Expand all") }).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.reorder.open = if open { HashSet::new() } else { groups.clone() };
                        this.reorder.clear_selection(OrderList::Advanced);
                        cx.notify();
                    }),
                ),
            );
        }
        let selected: Vec<_> = shown.iter().filter(|(run, _)| self.reorder.selected(OrderList::Advanced, &run_key(run, &layers))).collect();
        if selected.len() > 1 {
            let ids = std::rc::Rc::new(selected.iter().flat_map(|(run, _)| ids[run.range.clone()].iter().cloned()).collect::<HashSet<_>>());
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
        if shown.is_empty() {
            body = body.child(card_box().py(px(24.)).items_center().text_size(px(14.)).child(tr!("No matching layers")));
        } else {
            let dirs = self.service.read(cx).root().game(&self.key);
            let view = self.order_view(
                OrderList::Advanced,
                shown
                    .iter()
                    .map(|(r, _)| {
                        let span = ids[r.range.clone()].to_vec();
                        OrderRow { key: run_key(r, &layers), layers: span.clone(), anchors: span }
                    })
                    .collect(),
                scroll.clone(),
            );
            if scroll_to_highlight {
                if let Some(index) =
                    shown.iter().position(|(run, _)| run.level == Level::Layer && self.reorder.highlighted.contains(&ids[run.range.start]))
                {
                    view.reveal(index, window);
                }
            }
            let mut rows = card_box().p(px(5.));
            for (position, &index) in view.order.iter().enumerate() {
                let (run, depth) = shown[index];
                let first = run.range.start;
                let indent = px(depth as f32 * 16.);
                let row = if run.level == Level::Layer {
                    let enabled = active.contains(&ids[first]);
                    self.advanced_layer(layers[first], &view, index, first, indent, &dirs, &labels, &v.g, cx)
                        .when(self.reorder.highlighted.contains(&ids[first]), |r| r.bg(theme::accent_alpha(0.21)))
                        .when(!enabled, |r| r.opacity(0.52).child(div().pl(px(52.)).text_xs().child(tr!("Disabled"))))
                        .into_any_element()
                } else {
                    let key = run_key(run, &layers);
                    let open = self.reorder.open.contains(&key);
                    let n = run.range.len();
                    let shown = visible[run.range.clone()].iter().filter(|x| **x).count();
                    let label = if run.level == Level::Mod { tr!("Mod") } else { tr!("Package") };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(5.))
                        .py(px(3.))
                        .child(self.reorder_handle(&key, &view, index, run.name.clone().into(), cx).h(px(28.)))
                        .child(button_sm(format!("open-{key}"), ButtonKind::Ghost, if open { "▾" } else { "▸" }).ml(indent).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if !this.reorder.open.remove(&key) {
                                    this.reorder.open.insert(key.clone());
                                }
                                this.reorder.clear_selection(OrderList::Advanced);
                                cx.notify();
                            }),
                        ))
                        .child(div().text_xs().text_color(theme::text_dim()).child(label))
                        .child(div().flex_1().min_w_0().truncate().text_sm().child(run.name.clone()))
                        .child(div().text_xs().text_color(theme::text_muted()).child(if shown == n {
                            format!("{n}")
                        } else {
                            format!("{shown} / {n}")
                        }))
                        .into_any_element()
                };
                rows = rows.child(self.order_row(&view, index, position, row, cx));
            }
            body = body.child(self.order_drop_area(rows, &view, cx));
        }
        body = body.child(div().text_sm().text_color(theme::text_muted()).child(tr!("Overwrite · Always last")));
        let width = (f32::from(crate::ui::content_size(window).width) - 24.).clamp(310., 800.);
        let entity = cx.entity().downgrade();
        Some(dialog_scrolled(
            DialogProps::new("mods-advanced-order", Icon::DragIndicator, tr!("Load Order"), width)
                .lead(tr!("Specify the order individual mod components load"))
                .height(super::MOD_DIALOG_HEIGHT)
                .priority(50),
            &scroll,
            body.into_any_element(),
            None,
            move |_, cx| {
                entity
                    .update(cx, |this, cx| {
                        this.close_conflicts();
                        this.advanced_order = false;
                        this.reorder.cancel();
                        cx.notify();
                    })
                    .ok();
            },
        ))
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
        let title = div().id(format!("{id}-label")).min_w_0().truncate().text_size(px(12.5)).child(label.clone());
        let title = if details.is_empty() {
            title.tooltip(tooltip(label.clone()))
        } else {
            title.tooltip(tooltip_titled(label.clone(), details.trim().to_owned()))
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(5.))
            .py(px(1.))
            .child(self.reorder_handle(&id, view, index, layer.name().to_owned().into(), cx).h(px(24.)))
            .child(
                div()
                    .flex_none()
                    .ml(indent)
                    .min_w(px(20.))
                    .text_size(px(11.5))
                    .font_family(theme::font_mono())
                    .text_color(theme::text_dim())
                    .child((position + 1).to_string()),
            )
            .child(title_with_conflicts(title, badges).flex_1())
            .child(self.layer_files_button(&id, layer, dirs, cx).h(px(24.)));
        let mut row = div().id(id).flex().flex_col().rounded(px(theme::R_ITEM)).child(header);
        if let Some(conflicts) = conflicts.filter(|_| self.expanded.as_ref() == Some(&conflict_row)) {
            row = self.expanded_row(row, game, &conflict_row, &conflicts.files, cx);
        }
        row
    }
}

fn advanced_id(layer: Layer<'_>) -> String {
    format!("advanced-{}-{}", layer.entry.id, layer.part.map_or_else(|| "mod".into(), |(i, _)| i.to_string()))
}
