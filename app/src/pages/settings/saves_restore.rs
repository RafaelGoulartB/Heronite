use std::cell::RefCell;
use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_emulation::saves::roots;
use heronite_emulation::settings_ext::SavesSettingsPatch;
use heronite_i18n::tr;

use super::saves::{save, set_backup_folder};
use super::SettingsPage;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button_sm, caption, card_box, ButtonKind};
use crate::ui::fields::{choose_path, meta_text};
use crate::ui::icon;

#[derive(Default)]
pub struct State {
    folders: RefCell<Option<(FoldersKey, Vec<Folder>)>>,
}

#[derive(Clone, PartialEq)]
struct FoldersKey {
    backup_root: PathBuf,
    restore_paths: Vec<String>,
}

#[derive(Clone)]
struct Folder {
    path: PathBuf,
    is_backup: bool,
    extra: Vec<String>,
}

fn expand(path: &str, home: &str) -> PathBuf {
    let p = path.trim();
    match p.strip_prefix("~/") {
        Some(rest) => Path::new(home).join(rest),
        None if p == "~" => PathBuf::from(home),
        None => PathBuf::from(p),
    }
}

/// `~/` expanded and the trailing `/` dropped, to compare folders.
fn normalized(path: &str, home: &str) -> PathBuf {
    let p = expand(path, home);
    PathBuf::from(p.to_string_lossy().trim_end_matches('/'))
}

/// Adds a folder to restore from (a folder already listed is left alone).
pub(super) fn add_folder(d: &mut SettingsPage, path: String, cx: &mut Context<SettingsPage>) {
    let home = crate::env::home().unwrap_or_default();
    let at = normalized(&path, &home);
    if folders(d).iter().any(|f| normalized(&f.path.to_string_lossy(), &home) == at) {
        return;
    }
    let mut paths = d.settings.saves.restore_paths.clone();
    paths.push(path);
    save(d, SavesSettingsPatch { restore_paths: Some(paths), ..Default::default() }, cx);
}

fn open(path: &Path) {
    if let Err(e) = super::open_folder(path) {
        log::error!("could not open {}: {e}", path.display());
    }
}

/// Takes the given entries (as saved, `~/…` and all) out of the list.
fn remove_folder(d: &mut SettingsPage, entries: &[String], cx: &mut Context<SettingsPage>) {
    let paths = d.settings.saves.restore_paths.iter().filter(|p| !entries.contains(p)).cloned().collect();
    save(d, SavesSettingsPatch { restore_paths: Some(paths), ..Default::default() }, cx);
}

/// The folders read for backups: where new backups go, then the added ones;
/// read again only when the backup folder or the added folders change.
fn folders(d: &SettingsPage) -> Vec<Folder> {
    let home = crate::env::home().unwrap_or_default();
    let root = roots::backup_root(&d.ctx.data_paths, &d.settings.saves, &home);
    let restore_paths = d.settings.saves.restore_paths.clone();
    let key = FoldersKey { backup_root: root.clone(), restore_paths: restore_paths.clone() };
    {
        let cache = d.saves_restore.folders.borrow();
        if let Some((_, list)) = cache.as_ref().filter(|(k, _)| *k == key) {
            return list.clone();
        }
    }
    let mut out = vec![Folder { path: root, is_backup: true, extra: Vec::new() }];
    for p in restore_paths {
        let path = expand(&p, &home);
        let at = normalized(&path.to_string_lossy(), &home);
        if out.iter().any(|f| normalized(&f.path.to_string_lossy(), &home) == at) {
            continue;
        }
        out.push(Folder { path, is_backup: false, extra: vec![p] });
    }
    *d.saves_restore.folders.borrow_mut() = Some((key, out.clone()));
    out
}

pub fn render(d: &mut SettingsPage, _window: &mut Window, cx: &mut Context<SettingsPage>) -> AnyElement {
    let folders = folders(d);
    let mut list = card_box().py(px(6.));
    for (i, f) in folders.into_iter().enumerate() {
        let label = if f.is_backup { tr!("New backups go here.") } else { tr!("Added folder: only read to restore.") };
        let text = f.path.to_string_lossy().into_owned();
        let path = f.path.clone();
        let open_button = button_sm(SharedString::from(format!("restore-folder-open-{i}")), ButtonKind::Ghost, tr!("Open"))
            .on_click(move |_, _, _| open(&path));
        let manage = if f.is_backup {
            Some(button_sm(SharedString::from(format!("restore-folder-change-{i}")), ButtonKind::Ghost, tr!("Change…")).on_click(
                cx.listener(|_, _, window, cx| {
                    choose_path(window, cx, true, tr!("Save backup folder"), |d: &mut SettingsPage, p, window, cx| {
                        set_backup_folder(d, p, window, cx)
                    });
                }),
            ))
        } else {
            let extra = f.extra.clone();
            (!extra.is_empty()).then(|| {
                button_sm(SharedString::from(format!("restore-folder-remove-{i}")), ButtonKind::Ghost, tr!("Remove"))
                    .on_click(cx.listener(move |d, _, _, cx| remove_folder(d, &extra, cx)))
            })
        };
        let kind_icon = if f.is_backup { Icon::Save } else { Icon::Folder };
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(8.))
                .when(i > 0, |r| r.border_t_1().border_color(theme::row_separator()))
                .child(icon(kind_icon, px(16.), theme::text_muted()))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(13.)).text_color(theme::text_primary()).truncate().child(text))
                        .child(div().text_size(px(12.)).text_color(theme::text_dim()).child(label)),
                )
                .child(open_button)
                .children(manage),
        );
    }
    let add = action_button(
        "restore-folder-add",
        ButtonKind::Glass,
        tr!("Add folder…"),
        true,
        cx.listener(|_, _, window, cx| {
            choose_path(window, cx, true, tr!("Choose a folder"), |d: &mut SettingsPage, p, _, cx| add_folder(d, p, cx));
        }),
    );
    let about = if cfg!(windows) {
        tr!(
            "The Saves tab of each game lists the backups in these folders: the one new backups go to, and only the folders you add. It puts a backup back where the game keeps its saves on this PC, even one made by another Windows user, in another Steam library or on Linux."
        )
    } else {
        tr!(
            "The Saves tab of each game lists the backups in these folders: the one new backups go to, and only the folders you add. It puts a backup back into the game's prefix as it is now, even one made in another Steam library or on Windows."
        )
    };
    div()
        .flex()
        .flex_col()
        .child(caption(tr!("Restoring saves")))
        .child(div().px(px(6.)).pb(px(8.)).child(meta_text(about)))
        .child(list)
        .child(div().mt(px(10.)).flex().child(add))
        .into_any_element()
}

/// Console mode rows, after the engine's.
pub(super) fn console_rows(d: &SettingsPage) -> Vec<crate::console::list::Row> {
    use crate::console::list::Row;
    let mut rows = vec![Row::header(tr!("Restoring saves"))];
    for (i, f) in folders(d).into_iter().enumerate() {
        let text = f.path.to_string_lossy().into_owned();
        if f.is_backup {
            rows.push(Row::action("rs-change", text).icon(Icon::Save).desc(tr!("New backups go here.")));
        } else {
            rows.push(
                Row::action(SharedString::from(format!("rs-remove-{i}")), text)
                    .icon(Icon::DeleteOutline)
                    .desc(tr!("Added folder: only read to restore.")),
            );
        }
    }
    rows.push(Row::action("rs-add", tr!("Add folder…")).icon(Icon::Add));
    rows
}

/// Handles a console row of [`console_rows`]; `false` when it is not one.
pub(super) fn console_apply(
    d: &mut SettingsPage,
    outcome: &crate::console::list::Outcome,
    window: &mut Window,
    cx: &mut Context<SettingsPage>,
) -> bool {
    use crate::console::browser::PickKind;
    use crate::console::list::Outcome;
    match outcome {
        Outcome::Activate(id) if id.as_ref() == "rs-add" => {
            d.console_browse(tr!("Choose a folder"), PickKind::Folder, None, window, cx, |d, path, _, cx| add_folder(d, path, cx));
        }
        Outcome::Activate(id) if id.as_ref() == "rs-change" => {
            d.console_browse(tr!("Save backup folder"), PickKind::Folder, None, window, cx, |d, path, window, cx| {
                set_backup_folder(d, path, window, cx)
            });
        }
        Outcome::Activate(id) if id.starts_with("rs-remove-") => {
            let Some(i) = id.strip_prefix("rs-remove-").and_then(|n| n.parse::<usize>().ok()) else { return true };
            if let Some(f) = folders(d).into_iter().nth(i).filter(|f| !f.is_backup) {
                remove_folder(d, &f.extra, cx);
            }
        }
        _ => return false,
    }
    true
}
