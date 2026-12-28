use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_mods::conflicts::ModConflicts;

use super::{ConflictRow, ModsPanel};
use crate::pages::status_pill;
use crate::services::mods::GameMods;
use crate::theme;
use crate::ui::controls::{button_sm, ButtonKind};
use heronite_mods::{conflicts::Conflicts, order::LayerId, ModList};
use std::collections::{BTreeMap, HashMap, HashSet};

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

fn overridden_by(n: usize, layers: bool) -> String {
    if layers {
        tr!("Overridden by {n}", n = n)
    } else {
        trn!(n, "Overridden by {n} mod", "Overridden by {n} mods")
    }
}

fn overrides(n: usize, layers: bool) -> String {
    if layers {
        tr!("Overrides {n}", n = n)
    } else {
        trn!(n, "Overrides {n} mod", "Overrides {n} mods")
    }
}

fn conflict_badge_labels<Id>(c: &ModConflicts<Id>, show_both: bool, layers: bool) -> impl Iterator<Item = (&'static str, String, Rgba)> {
    let warning = if c.fully_overridden {
        Some(tr!("Fully overridden").to_string())
    } else if !c.overridden_by.is_empty() {
        Some(overridden_by(c.overridden_by.len(), layers))
    } else {
        None
    };
    let wins = (!c.overrides.is_empty() && (show_both || warning.is_none()))
        .then(|| ("wins", overrides(c.overrides.len(), layers), theme::accent()));
    let loses = warning.map(|text| ("loses", text, theme::warning()));
    let writes = (c.overwritten > 0).then(|| ("writes", format!("{} · {}", tr!("Overwrite"), c.overwritten), theme::warning()));
    let internal = (wins.is_none() && loses.is_none() && writes.is_none() && c.has_conflicts())
        .then(|| ("internal", tr!("Conflicts").to_string(), theme::warning()));
    wins.into_iter().chain(loses).chain(writes).chain(internal)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Direction {
    OverriddenBy,
    Overrides,
    Internal,
    Overwrite,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct PeerKey {
    direction: Direction,
    owner: Option<String>,
}

struct Peer {
    key: PeerKey,
    name: String,
    // Paths with the same participating layer slots share one list of writers.
    chains: BTreeMap<Vec<usize>, Vec<usize>>,
}

impl Peer {
    fn count(&self) -> usize {
        self.chains.values().map(Vec::len).sum()
    }
}

// Each logical mod appears once per direction even when it owns several
// packages. Use the last writer from each side to classify interleaved mods.
fn peers(
    list: &ModList,
    report: &Conflicts,
    files: &[usize],
    focus: &HashSet<LayerId>,
    order: &[heronite_mods::layers::Layer<'_>],
) -> Vec<Peer> {
    let positions: HashMap<_, _> = order.iter().enumerate().map(|(i, l)| (l.id(), i)).collect();
    let mut owners = HashMap::new();
    let mods = heronite_mods::catalog::installed_mods(list);
    for (i, m) in mods.iter().enumerate() {
        for id in m.layer_ids() {
            owners.insert(id, i);
        }
    }
    let mut peers = HashMap::new();
    for &index in files {
        let Some(file) = report.files.get(index) else { continue };
        let mut ours = Vec::new();
        let mut others = HashMap::<usize, Vec<usize>>::new();
        for id in &file.layers {
            let Some(&slot) = positions.get(id) else { continue };
            if focus.contains(id) {
                ours.push(slot);
            } else if let Some(&owner) = owners.get(id) {
                others.entry(owner).or_default().push(slot);
            }
        }
        let Some(&last) = ours.last() else { continue };
        let mut add = |key: PeerKey, name: &str, slots: Vec<usize>| {
            peers
                .entry(key.clone())
                .or_insert_with(|| Peer { key, name: name.to_owned(), chains: BTreeMap::new() })
                .chains
                .entry(slots)
                .or_default()
                .push(index);
        };
        if others.is_empty() && ours.len() > 1 && file.overwrite.is_none() {
            // Internal overlaps have no opposing mod to attach to.
            let name = file.layers.iter().find_map(|id| owners.get(id)).map_or(tr!("Conflicts"), |&idx| mods[idx].name());
            add(PeerKey { direction: Direction::Internal, owner: None }, name, ours.clone());
        }
        for (owner, mut slots) in others {
            let direction = if slots.last().is_some_and(|slot| *slot > last) { Direction::OverriddenBy } else { Direction::Overrides };
            slots.extend_from_slice(&ours);
            slots.sort_unstable();
            add(PeerKey { direction, owner: Some(mods[owner].id()) }, mods[owner].name(), slots);
        }
        if file.overwrite.is_some() {
            add(PeerKey { direction: Direction::Overwrite, owner: None }, tr!("Overwrite"), ours);
        }
    }
    let mut peers = peers.into_values().collect::<Vec<_>>();
    peers.sort_by_cached_key(|p| (p.key.direction, p.name.to_lowercase()));
    peers
}

impl ModsPanel {
    pub(super) fn close_conflicts(&mut self) {
        self.expanded = None;
        self.conflict_peers.clear();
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
        row.on_mouse_down_out(cx.listener(move |this, _, _, cx| {
            if this.expanded.as_ref() == Some(&current) {
                this.close_conflicts();
                cx.notify();
            }
        }))
        .child(self.file_details(game, key, files, cx))
    }

    fn file_details(&self, g: &GameMods, row: &ConflictRow, files: &[usize], cx: &mut Context<Self>) -> Div {
        let mut view = div().flex().flex_col().gap(px(4.)).mx(px(15.)).mb(px(8.));
        let Some(report) = &g.conflicts else { return view };
        let focus: std::collections::HashSet<_> = match row {
            ConflictRow::Layer(id) => [id.clone()].into_iter().collect(),
            ConflictRow::Mod(key) => heronite_mods::catalog::installed_mods(&g.list)
                .into_iter()
                .find(|m| m.id() == *key)
                .map(|m| m.layer_ids())
                .unwrap_or_else(|| g.list.get(key).into_iter().flat_map(heronite_mods::layers::layers).map(|l| l.id()).collect())
                .into_iter()
                .collect(),
        };
        let order = heronite_mods::order::installed_layers(&g.list);
        let peers = peers(&g.list, report, files, &focus, &order);
        if matches!(row, ConflictRow::Mod(_)) {
            let filtered = peers.iter().any(|p| self.conflict_peers.contains(&p.key));
            let highlight = peers
                .iter()
                .filter(|p| !filtered || self.conflict_peers.contains(&p.key))
                .flat_map(|p| p.chains.keys().flatten())
                .map(|&slot| order[slot].id())
                .collect::<HashSet<_>>();
            view = view.child(div().flex().justify_end().child(
                button_sm("conflict-order", ButtonKind::Glass, tr!("Advanced Load Order…")).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_order(highlight.clone(), cx);
                })),
            ));
        }
        for group in peers.chunk_by(|a, b| a.key.direction == b.key.direction) {
            let direction = group[0].key.direction;
            let (title, color) = match direction {
                Direction::OverriddenBy => (Some(overridden_by(group.len(), false)), theme::warning()),
                Direction::Overrides => (Some(overrides(group.len(), false)), theme::accent()),
                Direction::Internal => (Some(tr!("Conflicts").to_owned()), theme::text_muted()),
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
                let expanded = self.conflict_peers.contains(&key);
                let id = format!("conflict-{direction:?}-{i}");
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
                    .child(div().flex_1().min_w_0().truncate().child(peer.name.clone()))
                    .child(div().flex_none().text_color(theme::text_dim()).child(super::format::files(peer.count() as u64)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if !this.conflict_peers.remove(&key) {
                            this.conflict_peers.insert(key.clone());
                        }
                        cx.notify();
                    }));
                section = section.child(header);
                if !expanded {
                    continue;
                }
                let mut details = div()
                    .id(format!("{id}-details"))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .ml(px(15.))
                    .max_h(px(285.))
                    .overflow_y_scroll()
                    .on_click(|_, _, cx| cx.stop_propagation());
                for (slots, paths) in &peer.chains {
                    let mut chain = div().flex_none().flex().flex_col().gap(px(2.)).text_size(px(12.)).mb(px(4.));
                    for &slot in slots {
                        let layer = order[slot];
                        let name = if layer.name() == layer.entry.name {
                            layer.entry.name.clone()
                        } else {
                            format!("{} › {}", layer.entry.download_name(), layer.name())
                        };
                        chain = chain.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(6.))
                                .py(px(3.))
                                .rounded(px(5.))
                                .when(focus.contains(&layer.id()), |d| d.bg(theme::accent_wash()).text_color(theme::accent()))
                                .child(div().min_w(px(20.)).font_family(theme::font_mono()).child((slot + 1).to_string()))
                                .child(name),
                        );
                    }
                    for &index in paths {
                        let file = &report.files[index];
                        let path = match file.overwrite {
                            Some(heronite_mods::conflicts::Write::Deleted) => format!("{} · {}", file.path, tr!("Deleted by game")),
                            Some(heronite_mods::conflicts::Write::File) => format!("{} · {}", file.path, tr!("Overwrite")),
                            None => file.path.clone(),
                        };
                        chain = chain.child(div().ml(px(34.)).py(px(2.)).text_color(theme::text_muted()).child(path));
                    }
                    details = details.child(chain);
                }
                section = section.child(details);
            }
            view = view.child(section);
        }
        view
    }

    pub(super) fn conflict_badges<Id>(
        &self,
        id: &str,
        row: &ConflictRow,
        c: &ModConflicts<Id>,
        show_both: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let expanded = self.expanded.as_ref() == Some(row);
        conflict_badge_labels(c, show_both, matches!(row, ConflictRow::Layer(_)))
            .map(|(direction, text, color)| {
                let row = row.clone();
                div()
                    .id(format!("mods-conf-{direction}-{id}"))
                    .flex_none()
                    .cursor_pointer()
                    .opacity(if expanded { 1. } else { 0.92 })
                    .hover(|s| s.opacity(1.))
                    .child(status_pill(text, color))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_conflicts();
                        if !expanded {
                            this.expanded = Some(row.clone());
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
    use super::{peers, Conflicts, Direction, HashSet, LayerId, ModList};
    use heronite_mods::conflicts::{ConflictFile, Write};
    use heronite_mods::{ModSource, Package};

    #[test]
    fn peer_rows_group_interleaved_layers_and_paths_by_mod_and_direction() {
        let mut list = ModList::new("g", "Game");
        for (id, file_id) in [("target", 0), ("base", 1), ("patch", 2)] {
            let source = if file_id == 0 { ModSource::File } else { ModSource::Nexus { domain: "game".into(), mod_id: 21, file_id } };
            list.put_installed(Package { id: id.into(), name: id.into(), enabled: true, source, ..Default::default() }, None);
        }
        let layer = |name: &str| LayerId { mod_id: name.into(), option: None };
        list.layer_order = vec![layer("base"), layer("target"), layer("patch")];
        let file = |path: &str, ids: &[&str]| ConflictFile {
            path: path.into(),
            layers: ids.iter().map(|id| layer(id)).collect(),
            overwrite: None,
        };
        let report = Conflicts {
            files: vec![
                file("coat", &["base", "target", "patch"]),
                file("helm", &["base", "target"]),
                ConflictFile { overwrite: Some(Write::File), ..file("cache", &["target"]) },
            ],
            ..Default::default()
        };
        let focus = HashSet::from([layer("target")]);
        let order = heronite_mods::order::installed_layers(&list);
        let mods = peers(&list, &report, &[0, 1, 2], &focus, &order);
        assert_eq!(mods.len(), 3);
        assert_eq!(mods[0].key.direction, Direction::OverriddenBy);
        assert_eq!(mods[0].chains[&vec![0, 1, 2]], [0]);
        assert_eq!(mods[1].key.direction, Direction::Overrides);
        assert_eq!(mods[1].chains[&vec![0, 1]], [1]);
        assert_eq!(mods[0].key.owner, mods[1].key.owner);
        assert_eq!(mods[2].key.direction, Direction::Overwrite);
        assert_eq!(mods[2].chains[&vec![1]], [2]);
        let focus = HashSet::from([layer("base"), layer("patch")]);
        let mods = peers(&list, &report, &[0, 1], &focus, &order);
        assert_eq!(mods[0].chains[&vec![0, 1]], [1]);
        assert_eq!(mods[1].chains[&vec![0, 1, 2]], [0]);
    }
}
