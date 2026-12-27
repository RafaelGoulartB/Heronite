use std::collections::HashMap;
use std::path::Path;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_mods::conflicts::Conflicts;
use heronite_mods::fluffy::{self, InstalledGroup, Layer};
use heronite_mods::order::LayerId;
use heronite_mods::{ModList, ModSource};

use super::render_conflicts::conflict_list;
use super::render_row::{drag_handle, LayerDrag};
use super::{ConflictRow, ModsPanel, View};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{card_box, panel_button};
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::{scroll_of, tooltip, tooltip_titled};

const LAYER_CONTROL_SIZE: f32 = 24.;

fn breadcrumbs(list: &ModList) -> HashMap<LayerId, String> {
    let mut result = HashMap::new();
    for group in fluffy::installed_groups(list, true) {
        match group {
            InstalledGroup::Downloads(files) => {
                let collection = files[0].1.name.as_str();
                for (_, entry) in files {
                    for layer in fluffy::layers(entry).filter(|layer| layer.name() != collection) {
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

impl ModsPanel {
    pub(super) fn advanced_order_dialog(&self, v: &View, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.advanced_order {
            return None;
        }
        let layers = fluffy::enabled_layers(&v.g.list);
        let paths = breadcrumbs(&v.g.list);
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
        for layer in &layers {
            let label = labels.get_mut(&layer.id()).expect("each enabled layer has a label");
            if path_counts.get(label).is_some_and(|&count| count > 1) {
                if let Some(source) = layer_source(layer) {
                    label.push_str(" · ");
                    label.push_str(source);
                }
            }
        }
        let mut body = div().flex().flex_col().gap(px(12.));
        if !v.g.list.active {
            body = body
                .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("Turn on Play with mods to use this order.")));
        }
        if layers.is_empty() {
            body = body.child(card_box().py(px(24.)).items_center().text_size(px(14.)).child(tr!("No enabled layers")));
        } else {
            let mut rows = card_box().p(px(5.));
            for i in 0..layers.len() {
                if i > 0 {
                    rows = rows.child(div().h(px(1.)).mx(px(8.)).bg(theme::row_separator()));
                }
                rows = rows.child(self.advanced_layer(&layers, i, &labels, v.g.conflicts.as_deref(), cx));
            }
            body = body.child(rows);
        }
        let scroll = scroll_of(format!("mods-advanced-order:{}", self.key), cx);
        let width = (f32::from(crate::ui::content_size(window).width) - 24.).clamp(310., 800.);
        let entity = cx.entity().downgrade();
        Some(dialog_scrolled(
            DialogProps::new("mods-advanced-order", Icon::DragIndicator, tr!("Advanced Load Order"), width)
                .lead(tr!("Specify the order individual mod components load"))
                .priority(50),
            &scroll,
            body.into_any_element(),
            None,
            move |_, cx| {
                entity
                    .update(cx, |this, cx| {
                        this.advanced_order = false;
                        cx.notify();
                    })
                    .ok();
            },
        ))
    }

    fn advanced_layer(
        &self,
        layers: &[Layer<'_>],
        position: usize,
        labels: &HashMap<LayerId, String>,
        conflicts: Option<&Conflicts>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let layer = layers[position];
        let layer_id = layer.id();
        let id = format!("advanced-{}-{}", layer.entry.id, layer.part.map_or_else(|| "mod".into(), |(i, _)| i.to_string()));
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
        let conflicts = conflicts.and_then(|conflicts| conflicts.per_layer.get(&layer_id));
        let badges = conflicts.map(|c| self.conflict_badges(&id, &conflict_row, c, true, cx)).unwrap_or_default();
        let drag = LayerDrag { ids: vec![layer_id.clone()], name: layer.name().to_owned().into(), from: position };
        let title = div().id(format!("{id}-label")).min_w_0().truncate().text_size(px(12.5)).child(label.clone());
        let title = if details.is_empty() {
            title.tooltip(tooltip(label.clone()))
        } else {
            title.tooltip(tooltip_titled(label.clone(), details.trim().to_owned()))
        };
        let name_and_badges = div().flex().flex_1().items_center().min_w_0().gap(px(6.)).child(title).when(!badges.is_empty(), |row| {
            row.child(
                div()
                    .id("layer-badges")
                    .flex_none()
                    .max_w(relative(0.72))
                    .overflow_x_scroll()
                    .child(div().flex().gap(px(5.)).children(badges)),
            )
        });
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(5.))
            .py(px(1.))
            .child(drag_handle(&id, drag).w(px(16.)).h(px(LAYER_CONTROL_SIZE)))
            .child(
                div()
                    .flex_none()
                    .min_w(px(20.))
                    .text_size(px(11.5))
                    .font_family(theme::font_mono())
                    .text_color(theme::text_dim())
                    .child((position + 1).to_string()),
            )
            .child(name_and_badges)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(3.))
                    .child(self.layer_step(&id, &layer_id, position.checked_sub(1).map(|i| layers[i].id()), false, cx))
                    .child(self.layer_step(&id, &layer_id, layers.get(position + 1).map(Layer::id), true, cx)),
            );
        let mut row = div().id(id).flex().flex_col().rounded(px(theme::R_ITEM)).child(header);
        if let Some(conflicts) = conflicts.filter(|_| self.expanded.contains(&conflict_row)) {
            row = row.child(conflict_list(conflicts, true, |peer| labels.get(peer).cloned()));
        }
        self.layer_drop_target(row, position, vec![layer_id], cx)
    }

    fn layer_step(&self, id: &str, layer: &LayerId, target: Option<LayerId>, after: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(target) = target else { return div().size(px(LAYER_CONTROL_SIZE)).into_any_element() };
        let (direction, icon, label) =
            if after { ("down", Icon::ArrowDownward, tr!("Move down")) } else { ("up", Icon::ArrowUpward, tr!("Move up")) };
        let layer = layer.clone();
        panel_button(format!("{id}-{direction}"), icon, 13.)
            .size(px(LAYER_CONTROL_SIZE))
            .tooltip(tooltip(label))
            .on_click(cx.listener(move |this, _, _, cx| {
                let key = this.key.clone();
                this.service.update(cx, |service, cx| {
                    service.move_layers(&key, std::slice::from_ref(&layer), std::slice::from_ref(&target), after, cx);
                });
            }))
            .into_any_element()
    }
}
