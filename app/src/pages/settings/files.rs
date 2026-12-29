//! The files the settings read and write where the person says.

use std::future::Future;
use std::path::{Path, PathBuf};

use gpui_kit::*;
use heronite_i18n::tr;

use super::SettingsPage;

/// Asks for a file (or also a folder, with `directories`); `None` when none is picked.
pub(super) fn pick(directories: bool, cx: &App) -> impl Future<Output = Option<PathBuf>> {
    let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories, multiple: false, prompt: Some(tr!("Select").into()) });
    async move { rx.await.ok()?.ok()??.into_iter().next() }
}

/// Asks where to save a file, in the Downloads folder at first.
pub(super) fn save_as(suggested: &str, cx: &App) -> impl Future<Output = Option<PathBuf>> {
    let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
    let rx = cx.prompt_for_new_path(&dir, Some(suggested));
    async move { rx.await.ok()?.ok()? }
}

/// Writes a file where the person says; `write` gets its path and its name without the extension.
pub(super) fn export(
    suggested: &str,
    cx: &mut Context<SettingsPage>,
    write: impl FnOnce(&Path, &str) -> anyhow::Result<()> + Send + 'static,
) {
    let place = save_as(suggested, cx);
    cx.spawn(async move |this, cx| {
        let Some(path) = place.await else { return };
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let res = cx.background_spawn(async move { write(&path, &name) }).await;
        if let Err(err) = res {
            this.update(cx, |d, cx| {
                d.error = Some(format!("{err:#}").into());
                cx.notify();
            })
            .ok();
        }
    })
    .detach();
}

/// Reads a picked file off the UI thread; `keep` gets what `read` made of it.
pub(super) fn import<T: Send + 'static>(
    cx: &mut Context<SettingsPage>,
    read: impl FnOnce(&Path) -> anyhow::Result<T> + Send + 'static,
    keep: impl FnOnce(&mut SettingsPage, T, &mut Window, &mut Context<SettingsPage>) + 'static,
) {
    let picked = pick(false, cx);
    cx.spawn(async move |this, cx| {
        let Some(path) = picked.await else { return };
        let res = cx.background_spawn(async move { read(&path) }).await;
        this.update_in(cx, |d, window, cx| match res {
            Ok(found) => keep(d, found, window, cx),
            Err(err) => {
                d.error = Some(format!("{err:#}").into());
                cx.notify();
            }
        })
        .ok();
    })
    .detach();
}
