use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_mods::fluffy::{self, InstalledGroup};
use heronite_mods::order::BasicRow;

use super::super::render_conflicts::{mod_conflict_list, title_with_conflicts};
use super::super::render_fluffy::paused_group_message;
use super::super::{format, Confirm, ConflictRow, ModsPanel, View};
use super::{
    drag_handle, metadata_badge, row_details, row_meta, row_title, split_order_badge, LayerDrag, ModRowKind, FILE_THUMB_SIZE,
    MOD_THUMB_SIZE,
};
use crate::theme;
use crate::ui::controls::{button_sm, caption, toggle, ButtonKind};

impl ModsPanel {
    pub(in crate::dialogs::mods) fn group_row(
        &mut self,
        v: &View,
        basic: BasicRow<'_>,
        position: usize,
        needed: &HashMap<String, Vec<String>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let BasicRow { group, layers, anchors, split } = basic;
        let id = group.id();
        let title = group.name();
        let members = group.members();
        let downloads = members.len();
        let has_fluffy = members.iter().any(|(_, entry)| entry.fluffy.is_some());
        let source = format::source_label(&members[0].1.source);
        let mixed_sources = members.iter().any(|(_, entry)| format::source_label(&entry.source) != source);
        let author = members[0]
            .1
            .author
            .as_deref()
            .filter(|author| !author.is_empty() && members.iter().all(|(_, entry)| entry.author.as_deref() == Some(*author)));
        let (first, files, kind, options) = match &group {
            InstalledGroup::Downloads(files) => (files[0].1, files, ModRowKind::Download, None),
            InstalledGroup::Fluffy { options, downloads } => (options.rows[0].entry, downloads, ModRowKind::ManagedDownload, Some(options)),
        };
        let drag = LayerDrag { ids: layers, name: title.to_string().into(), from: position };
        let mut row = self.layer_drop_target(self.row_frame(&id), position, anchors, cx);
        if self.confirm == Some(Confirm::RemoveGroup(id.clone())) {
            let ids: Vec<_> = members.iter().map(|(_, entry)| entry.id.clone()).collect();
            let shared = fluffy::installed_groups(&v.g.list, true)
                .into_iter()
                .any(|group| group.id() != id && group.members().iter().any(|(_, entry)| ids.contains(&entry.id)));
            let mut message =
                trn!(ids.len(), "Remove {name} and its {n} download?", "Remove {name} and its {n} downloads?", name = title.to_string());
            if shared {
                message.push(' ');
                message.push_str(tr!("This also removes options from other menus that use these downloads."));
            }
            let confirm =
                button_sm(format!("mods-rm-yes-{id}"), ButtonKind::Danger, tr!("Remove")).on_click(cx.listener(move |this, _, _, cx| {
                    this.confirm = None;
                    let key = this.key.clone();
                    this.service.update(cx, |service, cx| service.remove_downloads(&key, ids.clone(), cx));
                    cx.notify();
                }));
            return row.child(self.removal_prompt(&id, message, confirm, cx));
        }
        let paused = v.g.list.paused_groups.contains(&id);
        let switch = {
            let id = id.clone();
            let label = if paused { tr!("Resume mod group") } else { tr!("Pause mod group") };
            toggle(format!("mods-sw-{id}"), !paused, false).tooltip(crate::ui::tooltip(label)).on_click(cx.listener(
                move |this, _, _, cx| {
                    let key = this.key.clone();
                    this.service.update(cx, |service, cx| service.set_group_paused(&key, &id, !paused, cx));
                },
            ))
        };
        let configuring = self.configuring.as_deref() == Some(id.as_str());
        let conflicts =
            v.g.conflicts
                .as_ref()
                .and_then(|c| c.per_group.get(&id))
                .filter(|c| !paused && (!c.overrides.is_empty() || !c.overridden_by.is_empty()));
        let conflict_row = ConflictRow::Mod(id.clone());
        let expanded = self.expanded.contains(&conflict_row);
        let thumb = self.thumb(first, MOD_THUMB_SIZE, cx);
        let mut meta = row_meta(false).child(metadata_badge(
            format!("mods-source-{id}"),
            if mixed_sources { tr!("Mixed sources") } else { source },
            if mixed_sources { tr!("This group contains downloads from multiple sources.") } else { tr!("Download source") },
        ));
        if has_fluffy {
            meta = meta.child(metadata_badge(
                format!("mods-fluffy-{id}"),
                tr!("Fluffy"),
                tr!("Contains downloads Heronite manages as Fluffy packages."),
            ));
        }
        if downloads > 1 {
            meta = meta.child(div().flex_none().child(trn!(downloads, "{n} download", "{n} downloads")));
        }
        if split {
            meta = meta.child(split_order_badge(&id));
        }
        if let Some(author) = author {
            meta = meta.child(div().min_w_0().max_w(px(150.)).truncate().child(author.to_string()));
        }
        let badges = conflicts.map(|c| self.conflict_badges(&id, &conflict_row, c, true, cx)).unwrap_or_default();
        let heading = title_with_conflicts(row_title(title.to_owned(), None).min_w_0(), badges);
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(6.))
                .py(px(8.))
                .child(drag_handle(&id, drag))
                .child(switch)
                .child(row_details(thumb, heading, meta, false))
                .child(self.configure_button(id.clone(), configuring, cx))
                .child(self.more_button(&id, true, cx)),
        );
        if expanded {
            if let Some(c) = conflicts {
                row = row.child(mod_conflict_list(&v.g, c));
            }
        }
        if configuring {
            if paused {
                row = row
                    .child(div().mx(px(16.)).mb(px(8.)).text_size(px(12.5)).text_color(theme::text_muted()).child(paused_group_message()));
            }
            let mut downloads = div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .mx(px(6.))
                .ml(px(20.))
                .mb(px(6.))
                .child(caption(tr!("Files")).m_0().ml(px(4.)).mb(px(2.)));
            for &(_, entry) in &members {
                if !files.iter().any(|(_, file)| file.id == entry.id) {
                    // Shared archives have file actions in one collection.
                    // Keep the visibility button within reach in each.
                    let thumb = self.thumb(entry, FILE_THUMB_SIZE, cx);
                    downloads = downloads.child(
                        div()
                            .id(format!("mods-shared-file-{}", entry.id))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(4.))
                            .py(px(2.))
                            .child(row_details(
                                thumb,
                                row_title(entry.download_name().to_owned(), entry.version.as_deref()),
                                row_meta(true),
                                true,
                            ))
                            .child(self.fluffy_archive_visibility_button(v, &id, &entry.id, cx))
                            .child(div().w(px(32.)).flex_none()),
                    );
                    continue;
                }
                let by = needed.get(&entry.id).map(Vec::as_slice).unwrap_or(&[]);
                let fluffy = entry.fluffy.is_some();
                let kind = if fluffy { ModRowKind::ManagedDownload } else { kind };
                downloads = downloads.child(self.mod_row(v, entry, by, kind, None, Some(&id), cx));
            }
            row = row.child(downloads);
            if let Some(options) = options {
                row = row.child(self.fluffy_group_options(v, options, cx));
            } else if files.iter().any(|(_, entry)| entry.fluffy.is_some()) {
                let ids = files.iter().map(|(_, entry)| entry.id.as_str()).collect::<Vec<_>>();
                row = row.child(self.fluffy_options(v, &id, &ids, cx));
            }
        }
        row
    }
}
