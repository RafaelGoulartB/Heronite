use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_mods::conflicts::ModConflicts;

use super::reorder::ConflictSelection;
use super::{ConflictRow, ModsPanel};
use crate::pages::status_pill;
use crate::services::mods::GameMods;
use crate::theme;
use crate::ui::controls::{button_sm, ButtonKind};
use heronite_mods::{conflicts::Conflicts, order::LayerId};
use std::collections::{HashMap, HashSet};

pub(super) fn title_with_conflicts(title: impl IntoElement, badges: Vec<AnyElement>) -> Div {
    div().flex().items_center().min_w_0().gap(px(6.)).child(title).when(!badges.is_empty(), |row| {
        row.child(
            div()
                .id("inline-conflict-badges")
                .flex_none()
                .max_w(relative(0.72))
                .overflow_x_scroll()
                .child(div().flex().gap(px(5.)).children(badges)),
        )
    })
}

fn conflict_badge_labels<Id>(c: &ModConflicts<Id>) -> impl Iterator<Item = (&'static str, String, Rgba)> {
    let counts = c.counts;
    let wins = match (counts.mods_overridden, counts.layers_overridden) {
        (0, 0) => None,
        (0, n) => Some(trn!(n, "Overrides {n} layer", "Overrides {n} layers")),
        (n, _) => Some(trn!(n, "Overrides {n} mod", "Overrides {n} mods")),
    };
    let loses = match (counts.overriding_mods, counts.overriding_layers) {
        (0, 0) => None,
        (0, n) => Some(trn!(n, "Overridden by {n} layer", "Overridden by {n} layers")),
        (n, _) => Some(trn!(n, "Overridden by {n} mod", "Overridden by {n} mods")),
    };
    let wins = wins.map(|text| ("wins", text, theme::accent()));
    let loses = loses.map(|text| ("loses", text, theme::warning()));
    let writes = (c.overwritten > 0).then(|| ("writes", format!("{} · {}", tr!("Overwrite"), c.overwritten), theme::warning()));
    wins.into_iter().chain(loses).chain(writes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Direction {
    OverriddenBy,
    Overrides,
    Overwrite,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct PeerKey {
    direction: Direction,
    layer: Option<LayerId>,
}

struct Peer {
    key: PeerKey,
    name: String,
    files: Vec<usize>,
}

impl Peer {
    fn selection(&self, report: &Conflicts, focus: &HashSet<LayerId>) -> ConflictSelection {
        let mut layers = HashSet::new();
        let internal = self.key.layer.as_ref().is_some_and(|peer| focus.contains(peer));
        for &index in &self.files {
            let writers = &report.files[index].layers;
            // An internal peer is already in focus. Select it and the final
            // writer, excluding unrelated siblings that also supply the path.
            if internal {
                layers.extend(writers.last().cloned());
            } else {
                layers.extend(writers.iter().filter(|id| focus.contains(*id)).cloned());
            }
        }
        layers.extend(self.key.layer.clone());
        ConflictSelection { layers, overwrite: self.key.direction == Direction::Overwrite }
    }
}

fn peers(
    report: &Conflicts,
    files: &[usize],
    focus: &HashSet<LayerId>,
    package: Option<&str>,
    labels: &HashMap<LayerId, String>,
) -> Vec<Peer> {
    let mut peers = HashMap::new();
    for &index in files {
        let Some(file) = report.files.get(index) else { continue };
        // Writers are already in load order. Compare each other layer with
        // the current mod's last writer for this particular file.
        let Some(last) = file.layers.iter().rposition(|id| focus.contains(id)) else { continue };
        let mut add = |direction, layer: Option<&LayerId>| {
            let key = PeerKey { direction, layer: layer.cloned() };
            let name = match layer {
                Some(id) => {
                    let Some(name) = labels.get(id) else { return };
                    name.as_str()
                }
                None => tr!("Overwrite"),
            };
            peers.entry(key.clone()).or_insert_with(|| Peer { key, name: name.to_owned(), files: Vec::new() }).files.push(index);
        };
        let mut internal = true;
        for (position, id) in file.layers.iter().enumerate() {
            if !focus.contains(id) {
                internal = false;
                add(if position > last { Direction::OverriddenBy } else { Direction::Overrides }, Some(id));
            }
        }
        if file.overwrite.is_some() {
            add(Direction::Overwrite, None);
        }
        if internal && file.layers.len() > 1 {
            let winner = &file.layers[last];
            if package.is_some_and(|id| id != winner.mod_id) {
                add(Direction::OverriddenBy, Some(winner));
            } else {
                for earlier in &file.layers[..last] {
                    add(Direction::Overrides, Some(earlier));
                }
            }
        }
    }
    let mut peers = peers.into_values().collect::<Vec<_>>();
    peers.sort_by_cached_key(|p| (p.key.direction, p.name.to_lowercase(), p.files[0]));
    peers
}

impl ModsPanel {
    fn details_for(&self, row: &ConflictRow) -> &super::ConflictDetails {
        match row {
            ConflictRow::Mod(_) | ConflictRow::Package { .. } => &self.mod_conflicts,
            ConflictRow::Layer(_) => &self.layer_conflicts,
        }
    }

    fn active_details(&mut self) -> &mut super::ConflictDetails {
        if self.advanced_order {
            &mut self.layer_conflicts
        } else {
            &mut self.mod_conflicts
        }
    }

    pub(super) fn close_conflicts(&mut self) {
        *self.active_details() = super::ConflictDetails::default();
    }

    pub(super) fn expanded_row(
        &self,
        row: Stateful<Div>,
        game: &GameMods,
        key: &ConflictRow,
        files: &[usize],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let current = key.clone();
        // Closing on press would move the next badge out from under the
        // cursor before it can receive the click.
        row.on_mouse_up_out(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                if this.placement.is_none()
                    && this.fluffy_screenshot.is_none()
                    && this.menu.is_none()
                    && this.active_details().expanded.as_ref() == Some(&current)
                {
                    this.close_conflicts();
                    cx.notify();
                }
            }),
        )
        .child(self.file_details(game, key, files, cx))
    }

    fn file_details(&self, g: &GameMods, row: &ConflictRow, files: &[usize], cx: &mut Context<Self>) -> Div {
        let mut view = div().flex().flex_col().gap(px(4.)).mx(px(15.)).mb(px(8.));
        let Some(report) = &g.conflicts else { return view };
        let mut focus: HashSet<_> = match row {
            ConflictRow::Layer(id) => [id.clone()].into_iter().collect(),
            ConflictRow::Mod(key) | ConflictRow::Package { group: key, .. } => heronite_mods::catalog::installed_mods(&g.list)
                .into_iter()
                .find(|m| m.id() == *key)
                .map(|m| m.layer_ids())
                .unwrap_or_else(|| g.list.get(key).into_iter().flat_map(heronite_mods::layers::layers).map(|l| l.id()).collect())
                .into_iter()
                .collect(),
        };
        let labels = super::render_order::layer_labels(&g.list, &heronite_mods::order::installed_layers(&g.list));
        let package = match row {
            ConflictRow::Package { id, .. } => Some(id.as_str()),
            _ => None,
        };
        let peers = peers(report, files, &focus, package, &labels);
        // Compare the mod's final writer, but only select writers from the
        // package the user opened. A third writer may share the same file.
        if let Some(id) = package {
            focus.retain(|layer| layer.mod_id == id);
        }
        for group in peers.chunk_by(|a, b| a.key.direction == b.key.direction) {
            let direction = group[0].key.direction;
            let (title, color) = match direction {
                Direction::OverriddenBy => (Some(tr!("Overridden by")), theme::warning()),
                Direction::Overrides => (Some(tr!("Overrides")), theme::accent()),
                Direction::Overwrite => (None, theme::warning()),
            };
            let mut section = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .mt(px(4.))
                .p(px(8.))
                .rounded(px(12.))
                .border_1()
                .border_color(Rgba { a: 0.38, ..color })
                .bg(Rgba { a: 0.035, ..color });
            if let Some(title) = title {
                section = section.child(div().pl(px(3.)).text_xs().font_weight(theme::W_500).text_color(color).child(title));
            }
            for (i, peer) in group.iter().enumerate() {
                let key = peer.key.clone();
                let expanded = self.details_for(row).peers.contains(&key);
                let id = format!("conflict-{direction:?}-{i}");
                let selection = peer.selection(report, &focus);
                let button = button_sm(format!("{id}-order"), ButtonKind::Glass, tr!("Show conflicts"))
                    .flex_none()
                    .max_w(relative(0.52))
                    .h_auto()
                    .min_h(px(theme::BUTTON_H_SM))
                    .py(px(4.))
                    .whitespace_normal()
                    .text_center()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        // A conflict shortcut must reveal both sides, even when a
                        // previous search or the disabled-only filter hid one.
                        if this.order_filter.mode == super::filters::Filter::Disabled {
                            this.order_filter.mode = super::filters::Filter::Enabled;
                        }
                        if !this.order_filter.input.read(cx).value().is_empty() {
                            this.order_filter.input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        this.open_order(selection.clone(), cx);
                    }));
                let header = div()
                    .id(id.clone())
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(5.))
                    .cursor_pointer()
                    .rounded(px(6.))
                    .bg(theme::white_a(0.04))
                    .hover(|s| s.bg(theme::accent_wash()))
                    .text_size(px(12.5))
                    .child(if expanded { "▾" } else { "▸" })
                    .child(div().flex_1().min_w_0().child(peer.name.clone()))
                    .child(button)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let peers = &mut this.active_details().peers;
                        if !peers.remove(&key) {
                            peers.insert(key.clone());
                        }
                        cx.notify();
                    }));
                section = section.child(header);
                if !expanded {
                    continue;
                }
                if direction == Direction::Overwrite {
                    section = section.child(
                        div()
                            .ml(px(24.))
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(tr!("Changes saved during play take priority over mods in any load order.")),
                    );
                }
                let paths = div()
                    .id(format!("{id}-files"))
                    .flex()
                    .flex_col()
                    .ml(px(24.))
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .text_size(px(12.))
                    .text_color(theme::text_muted())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .children(peer.files.iter().map(|&index| {
                        let file = &report.files[index];
                        let path = match file.overwrite {
                            Some(heronite_mods::conflicts::Write::Deleted) => format!("{} · {}", file.path, tr!("Deleted by game")),
                            Some(heronite_mods::conflicts::Write::File) if direction != Direction::Overwrite => {
                                format!("{} · {}", file.path, tr!("Overwrite"))
                            }
                            _ => file.path.clone(),
                        };
                        div().flex_none().py(px(2.)).child(path)
                    }));
                section = section.child(paths);
            }
            view = view.child(section);
        }
        view
    }

    pub(super) fn conflict_badges<Id>(&self, id: &str, row: &ConflictRow, c: &ModConflicts<Id>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let expanded = self.details_for(row).expanded.as_ref() == Some(row);
        conflict_badge_labels(c)
            .map(|(direction, text, color)| {
                let row = row.clone();
                div()
                    .id(format!("mods-conf-{direction}-{id}"))
                    .flex_none()
                    .cursor_pointer()
                    .opacity(if expanded { 1. } else { 0.92 })
                    .hover(|s| s.opacity(1.))
                    .when(direction == "loses" && c.fully_overridden, |badge| badge.tooltip(crate::ui::tooltip(tr!("Fully overridden"))))
                    .child(status_pill(text, color))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_conflicts();
                        if !expanded {
                            let details = this.active_details();
                            details.expanded = Some(row.clone());
                            if direction == "writes" {
                                details.peers.insert(PeerKey { direction: Direction::Overwrite, layer: None });
                            }
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{peers, Conflicts, Direction, HashMap, HashSet, LayerId};
    use heronite_mods::conflicts::{ConflictFile, Write};

    fn layer(name: &str) -> LayerId {
        LayerId { mod_id: "pack".into(), option: Some(name.into()) }
    }

    fn file(path: &str, ids: &[&str]) -> ConflictFile {
        ConflictFile { path: path.into(), layers: ids.iter().map(|id| layer(id)).collect(), overwrite: None }
    }

    fn labels() -> HashMap<LayerId, String> {
        ["base", "target", "patch"].into_iter().map(|name| (layer(name), name.to_owned())).collect()
    }

    #[test]
    fn badges_show_both_directions_even_when_fully_overridden() {
        use heronite_mods::conflicts::{ConflictCounts, ModConflicts};
        let mut c = ModConflicts::<String> {
            counts: ConflictCounts { mods_overridden: 2, overriding_mods: 1, ..Default::default() },
            fully_overridden: true,
            ..Default::default()
        };
        let labels = |c: &ModConflicts| super::conflict_badge_labels(c).map(|(_, text, _)| text).collect::<Vec<_>>();
        assert_eq!(labels(&c), ["Overrides 2 mods", "Overridden by 1 mod"]);
        c.counts = ConflictCounts { layers_overridden: 1, overriding_layers: 2, ..Default::default() };
        assert_eq!(labels(&c), ["Overrides 1 layer", "Overridden by 2 layers"]);
        c.counts = ConflictCounts::default();
        c.overwritten = 2;
        assert_eq!(labels(&c), ["Overwrite · 2"]);
    }

    #[test]
    fn an_internal_override_selects_only_the_chosen_layer_and_the_winner() {
        let report = Conflicts { files: vec![file("coat", &["base", "target", "patch"])], ..Default::default() };
        let focus = HashSet::from([layer("base"), layer("target"), layer("patch")]);
        let rows = peers(&report, &[0], &focus, None, &labels());
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row.key.direction, Direction::Overrides);
            assert_eq!(row.selection(&report, &focus).layers, HashSet::from([layer(&row.name), layer("patch")]));
        }
    }

    #[test]
    fn sibling_packages_see_opposite_directions_for_internal_conflicts() {
        let base = LayerId { mod_id: "base".into(), option: None };
        let patch = LayerId { mod_id: "patch".into(), option: None };
        let focus = HashSet::from([base.clone(), patch.clone()]);
        let labels = HashMap::from([(base.clone(), "Base".into()), (patch.clone(), "Patch".into())]);
        let file = ConflictFile { layers: vec![base, patch], ..Default::default() };
        let report = Conflicts { files: vec![file], ..Default::default() };
        for (package, direction, name) in [
            (None, Direction::Overrides, "Base"),
            (Some("patch"), Direction::Overrides, "Base"),
            (Some("base"), Direction::OverriddenBy, "Patch"),
        ] {
            let rows = peers(&report, &[0], &focus, package, &labels);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].key.direction, direction);
            assert_eq!(rows[0].name, name);
        }
    }

    #[test]
    fn each_layer_gets_its_own_files_and_shortcut_even_within_one_package() {
        let report = Conflicts {
            files: vec![
                file("coat", &["base", "target", "patch"]),
                file("helm", &["base", "target"]),
                ConflictFile { overwrite: Some(Write::File), ..file("cache", &["target"]) },
            ],
            ..Default::default()
        };
        let focus = HashSet::from([layer("target")]);
        let rows = peers(&report, &[0, 1, 2], &focus, None, &labels());
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].key.direction, Direction::OverriddenBy);
        assert_eq!(rows[0].name, "patch");
        assert_eq!(rows[0].files, [0]);
        assert_eq!(rows[0].selection(&report, &focus).layers, HashSet::from([layer("target"), layer("patch")]));
        assert_eq!(rows[1].key.direction, Direction::Overrides);
        assert_eq!(rows[1].name, "base");
        assert_eq!(rows[1].files, [0, 1]);
        assert_eq!(rows[1].selection(&report, &focus).layers, HashSet::from([layer("base"), layer("target")]));
        assert_eq!(rows[2].key.direction, Direction::Overwrite);
        assert_eq!(rows[2].files, [2]);
        let selection = rows[2].selection(&report, &focus);
        assert!(selection.overwrite);
        assert_eq!(selection.layers, focus);
    }

    #[test]
    fn overwrite_does_not_select_a_third_party_writer_of_the_same_path() {
        let report = Conflicts {
            files: vec![
                ConflictFile { overwrite: Some(Write::File), ..file("language.json", &["base", "patch"]) },
                ConflictFile { overwrite: Some(Write::Deleted), ..file("old.json", &["base"]) },
            ],
            ..Default::default()
        };
        let focus = HashSet::from([layer("base")]);
        let rows = peers(&report, &[0, 1], &focus, None, &labels());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].selection(&report, &focus).layers, HashSet::from([layer("base"), layer("patch")]));
        assert_eq!(rows[1].key.direction, Direction::Overwrite);
        assert_eq!(rows[1].files, [0, 1]);
        assert!(!rows[0].selection(&report, &focus).overwrite);
        let selection = rows[1].selection(&report, &focus);
        assert!(selection.overwrite);
        assert_eq!(selection.layers, focus);
    }

    #[test]
    fn overwrite_from_a_mod_or_package_only_selects_its_affected_layers() {
        let report = Conflicts {
            files: vec![
                ConflictFile { overwrite: Some(Write::File), ..file("settings", &["base", "other"]) },
                ConflictFile { overwrite: Some(Write::Deleted), ..file("cache", &["patch"]) },
            ],
            ..Default::default()
        };
        let focus = HashSet::from([layer("base"), layer("patch"), layer("target")]);
        let rows = peers(&report, &[0, 1], &focus, None, &labels());
        let writes = rows.iter().find(|row| row.key.direction == Direction::Overwrite).unwrap();
        let selection = writes.selection(&report, &focus);
        assert!(selection.overwrite);
        assert_eq!(selection.layers, HashSet::from([layer("base"), layer("patch")]));
        let package = HashSet::from([layer("patch")]);
        let selection = writes.selection(&report, &package);
        assert!(selection.overwrite);
        assert_eq!(selection.layers, package);
    }

    #[test]
    fn selecting_one_conflict_excludes_other_writers_of_the_same_file() {
        let report = Conflicts { files: vec![file("coat", &["base", "target", "patch"])], ..Default::default() };
        let focus = HashSet::from([layer("base")]);
        let rows = peers(&report, &[0], &focus, None, &labels());
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row.selection(&report, &focus).layers, HashSet::from([layer("base"), layer(&row.name)]));
        }
    }

    #[test]
    fn interleaved_layers_split_by_direction_and_select_only_their_writers() {
        let report = Conflicts {
            files: vec![file("coat", &["base", "target", "patch"]), file("helm", &["base", "target"]), file("trim", &["base", "patch"])],
            ..Default::default()
        };
        let focus = HashSet::from([layer("base"), layer("patch")]);
        let rows = peers(&report, &[0, 1, 2], &focus, None, &labels());
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].key.direction, Direction::OverriddenBy);
        assert_eq!(rows[0].files, [1]);
        assert_eq!(rows[0].selection(&report, &focus).layers, HashSet::from([layer("base"), layer("target")]));
        assert_eq!(rows[1].key.direction, Direction::Overrides);
        assert_eq!(rows[1].name, "base");
        assert_eq!(rows[1].files, [2]);
        assert_eq!(rows[1].selection(&report, &focus).layers, focus);
        assert_eq!(rows[2].key.direction, Direction::Overrides);
        assert_eq!(rows[2].name, "target");
        assert_eq!(rows[2].files, [0]);
        assert_eq!(rows[2].selection(&report, &focus).layers, HashSet::from([layer("base"), layer("target"), layer("patch")]));
    }
}
