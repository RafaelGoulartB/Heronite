use std::path::Path;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::launchers::Launcher;
use heronite_i18n::{tr, trn};
use heronite_import::playnite::Backup;
use heronite_import::Include;

use super::{store_games_label, SettingsPage};
use crate::console::browser::PickKind;
use crate::console::list::Row;
use crate::icons::Icon;
use crate::services::launcher_imports::BackupStatus;
use crate::theme;
use crate::ui::controls::{button_sm, button_sm_enabled, error_box_with, help_text, icon_button_sm, row_with, toggle_row, ButtonKind};
use crate::ui::fields::choose_path;

#[derive(Default)]
pub(super) struct State {
    reading: Option<Task<()>>,
    preview: Option<Preview>,
    error: Option<String>,
    pub(super) reveal: bool,
}

struct Preview {
    file: String,
    backup: Backup,
    include: Include,
    count: usize,
}

impl State {
    pub(super) fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    pub(super) fn dismiss(&mut self) -> bool {
        let active = self.reading.is_some() || self.preview.is_some() || self.error.is_some();
        *self = Self::default();
        active
    }
}

pub(super) fn open(d: &mut SettingsPage, path: String, cx: &mut Context<SettingsPage>) {
    d.launchers.confirm = None;
    let removed = d.launchers.svc.update(cx, |s, _| {
        s.backup = None;
        s.prefs.removed.get(&Launcher::Playnite).cloned().unwrap_or_default()
    });
    let reading = cx.spawn(async move |this, cx| {
        let result = cx
            .background_spawn(async move {
                let path = Path::new(&path);
                let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let mut backup = Backup::open(path)?;
                backup.skip_removed(&removed);
                let include = Include { not_installed: true, store_games: true };
                let count = backup.count(include);
                anyhow::Ok(Preview { file, backup, include, count })
            })
            .await;
        this.update(cx, |d, cx| {
            let state = &mut d.launchers.backup;
            state.reading = None;
            state.reveal = true;
            match result {
                Ok(preview) => state.preview = Some(preview),
                Err(e) => {
                    log::warn!("Reading a Playnite backup: {e:#}");
                    state.error = Some(format!("{e:#}"));
                }
            }
            cx.notify();
        })
        .ok();
    });
    d.launchers.backup = State { reading: Some(reading), ..Default::default() };
    cx.notify();
}

fn pick(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let done = |d: &mut SettingsPage, path, _: &mut Window, cx: &mut Context<SettingsPage>| open(d, path, cx);
    if crate::console::active() {
        d.console_browse(title(), PickKind::File(vec!["zip".into()]), None, window, cx, done);
    } else {
        choose_path(window, cx, false, tr!("Open"), done);
    }
}

fn toggle(d: &mut SettingsPage, id: &str, cx: &mut Context<SettingsPage>) {
    let Some(p) = &mut d.launchers.backup.preview else { return };
    match id {
        "zip-uninstalled" => p.include.not_installed = !p.include.not_installed,
        "zip-stores" => p.include.store_games = !p.include.store_games,
        _ => return,
    }
    p.count = p.backup.count(p.include);
    cx.notify();
}

fn import(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    if d.launchers.svc.read(cx).busy.contains(&Launcher::Playnite) || d.launchers.backup.preview.as_ref().is_none_or(|p| p.count == 0) {
        return;
    }
    if let Some(p) = d.launchers.backup.preview.take() {
        d.launchers.svc.update(cx, |s, cx| s.import_backup(p.backup, p.include, cx));
    }
}

pub(super) fn title() -> &'static str {
    tr!("Playnite ZIP backup")
}

fn description() -> &'static str {
    tr!("Import games, artwork and play history from a ZIP backup without installing Playnite.")
}

fn installation() -> &'static str {
    tr!("New games appear as uninstalled. Use Edit game to choose an executable on this PC.")
}

fn uninstalled() -> &'static str {
    tr!("Include games marked as uninstalled in Playnite")
}

fn stores() -> &'static str {
    tr!("Games you also import from a store may appear twice.")
}

fn selected(p: &Preview) -> String {
    if p.count == 0 && p.include.store_games && p.include.not_installed {
        tr!("No games here.").into()
    } else {
        trn!(p.count, "{n} game selected", "{n} games selected")
    }
}

fn notice(d: &SettingsPage, cx: &App) -> Option<(String, Option<String>)> {
    let state = &d.launchers.backup;
    if let Some(error) = &state.error {
        return Some((tr!("Choose a Playnite ZIP backup that includes the game library.").into(), Some(error.clone())));
    }
    if state.reading.is_some() {
        return Some((tr!("Reading the backup…").into(), None));
    }
    match d.launchers.svc.read(cx).backup.as_ref()? {
        BackupStatus::Importing => Some((tr!("Importing…").into(), None)),
        BackupStatus::Done { added, known } => {
            let mut parts = vec![tr!("Playnite backup imported").to_owned()];
            if *added > 0 {
                parts.push(trn!(*added, "{n} game added", "{n} games added"));
            }
            if *known > 0 {
                parts.push(trn!(*known, "{n} already in Collection", "{n} already in Collection"));
            }
            Some((parts.join(" · "), None))
        }
        BackupStatus::Failed(error) => Some((tr!("Could not import the Playnite backup.").into(), Some(error.clone()))),
    }
}

/// Selecting a ZIP expands this card in place. Only scroll on that first
/// frame and only if the preview or its confirmation would be out of view.
pub(super) fn reveal(card: Div, scroll: ScrollHandle) -> Div {
    card.on_children_prepainted(move |bounds, window, _| {
        let Some(row) = bounds.first() else { return };
        let view = scroll.bounds();
        let margin = px(18.);
        let above = row.top() - view.top() - margin;
        let below = row.bottom() - view.bottom() + margin;
        let delta = if below > px(0.) { below } else { above.min(px(0.)) };
        if delta != px(0.) {
            scroll.set_offset(point(px(0.), scroll.offset().y - delta));
            window.request_animation_frame();
        }
    })
}

pub(super) fn render(d: &SettingsPage, live: bool, busy: bool, cx: &Context<SettingsPage>) -> Div {
    let state = &d.launchers.backup;
    let mut body = div().tab_group().flex().flex_col().min_w_0().gap(px(6.));
    if let Some(p) = &state.preview {
        let enabled = !busy && p.count > 0;
        let cancel = button_sm("zip-cancel", ButtonKind::Ghost, tr!("Cancel"))
            .tab_index(0)
            .focus_visible(|s| s.bg(theme::accent_tint()))
            .on_click(cx.listener(|d, _, _, cx| {
                d.launchers.backup.dismiss();
                cx.notify();
            }));
        let confirm = button_sm_enabled("zip-import", ButtonKind::Primary, tr!("Import"), enabled).when(enabled, |b| {
            b.tab_index(0)
                .focus_visible(|s| s.border_1().border_color(theme::text_primary()))
                .on_click(cx.listener(|d, _, _, cx| import(d, cx)))
        });
        return body
            .child(div().text_size(px(13.)).text_color(theme::text_primary()).truncate().child(p.file.clone()))
            .child(help_text(installation()))
            .child(
                toggle_row("zip-uninstalled", uninstalled(), None, p.include.not_installed)
                    .py(px(5.))
                    .tab_index(0)
                    .focus_visible(|s| s.bg(theme::accent_tint()))
                    .on_click(cx.listener(|d, _, _, cx| toggle(d, "zip-uninstalled", cx))),
            )
            .child(
                toggle_row("zip-stores", store_games_label(Launcher::Playnite), Some(stores()), p.include.store_games)
                    .py(px(5.))
                    .tab_index(0)
                    .focus_visible(|s| s.bg(theme::accent_tint()))
                    .on_click(cx.listener(|d, _, _, cx| toggle(d, "zip-stores", cx))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(help_text(selected(p)).flex_grow(1.))
                    .child(cancel)
                    .child(confirm),
            );
    }
    let enabled = !busy && state.reading.is_none();
    let choose = icon_button_sm(
        "zip-choose",
        ButtonKind::Glass,
        Icon::FolderOpen,
        tr!("Choose ZIP…"),
        enabled,
        cx.listener(|d, _, window, cx| pick(d, window, cx)),
    )
    .when(enabled, |b| b.tab_index(0).focus_visible(|s| s.border_1().border_color(theme::accent())));
    if live {
        let optional = div().text_size(px(12.)).text_color(theme::text_dim()).child(tr!("Optional"));
        body = body.child(row_with(title().into(), None, Some(optional.into_any_element()), choose).py(px(4.)));
    } else {
        body = body.child(
            div().flex().items_center().flex_wrap().gap(px(12.)).child(help_text(description()).flex_1().min_w(px(180.))).child(choose),
        );
    }
    if let Some((text, detail)) = notice(d, cx) {
        body = body.child(if detail.is_some() { error_box_with(text, detail) } else { help_text(text) });
    }
    body
}

pub(super) fn rows(d: &SettingsPage, live: bool, cx: &App, rows: &mut Vec<Row>) {
    let state = &d.launchers.backup;
    let busy = d.launchers.svc.read(cx).busy.contains(&Launcher::Playnite);
    if let Some(p) = &state.preview {
        rows.push(Row::info("zip-preview", p.file.clone(), selected(p)).desc(installation()));
        rows.push(Row::toggle("zip-uninstalled", uninstalled(), p.include.not_installed));
        rows.push(Row::toggle("zip-stores", store_games_label(Launcher::Playnite), p.include.store_games).desc(stores()));
        rows.push(Row::action("zip-import", tr!("Import")).enabled(!busy && p.count > 0));
        rows.push(Row::action("zip-cancel", tr!("Cancel")));
    } else {
        let label = if live { format!("{} · {}", title(), tr!("Optional")) } else { title().into() };
        let mut choose = Row::action("zip-choose", label).icon(Icon::FolderOpen).enabled(!busy && state.reading.is_none());
        if let Some((text, _)) = notice(d, cx) {
            choose = choose.desc(text);
        } else if !live {
            choose = choose.desc(description());
        }
        rows.push(choose);
    }
}

pub(super) fn apply(d: &mut SettingsPage, id: &str, window: &mut Window, cx: &mut Context<SettingsPage>) {
    match id {
        "zip-choose" => pick(d, window, cx),
        "zip-import" | "zip-cancel" => {
            if id == "zip-import" {
                import(d, cx);
            } else {
                d.launchers.backup.dismiss();
            }
            // The preview rows disappeared. Keep the focus on Playnite.
            let rows = super::console_rows(d, cx);
            d.console.list.focus_id(&rows, "zip-choose");
            cx.notify();
        }
        _ => toggle(d, id, cx),
    }
}
