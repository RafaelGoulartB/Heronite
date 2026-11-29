//! What the themes dialog does off the UI thread: read a package, download
//! and check a list's entry, install (then apply), fetch the previews, and
//! add or remove a list. Each ends by updating the dialog and, when
//! something changed, the theme service.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use heronite_data::appearance::ThemeOptionsState;
use heronite_i18n::tr;
use heronite_themes::package::{self, MANIFEST};
use heronite_themes::{store, BaseScheme, InstallOutcome, ThemeError, ThemeInfo, ThemePackage};

use super::{decode_preview, render_image, words, Confirm, Extras, Face, Package, Tab, ThemesDialog};
use crate::services::themes::ThemeOffer;
use crate::ui::fields::choose_path;

/// The package a chosen file stands for: the `theme.toml` of a theme's
/// folder stands for the folder (the file chooser picks files only).
pub(crate) fn package_path(chosen: &Path) -> PathBuf {
    let name = chosen.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match chosen.parent() {
        Some(dir) if name == MANIFEST => dir.to_path_buf(),
        _ => chosen.to_path_buf(),
    }
}

/// What the installer shows of `pkg` beside its [`ThemeInfo`].
fn extras_of(pkg: &ThemePackage) -> Extras {
    let m = &pkg.manifest;
    let resolved = heronite_themes::resolve(pkg, &ThemeOptionsState::default(), None);
    Extras {
        icons: pkg.icons.len(),
        background: m.background.image.is_some() || m.background.home.is_some(),
        contrast_adjusted: resolved.contrast_adjusted,
    }
}

/// The preview of `pkg` on its base scheme's side.
fn preview_of(pkg: &ThemePackage) -> Option<image::RgbaImage> {
    let bytes = match pkg.manifest.base {
        BaseScheme::Light => pkg.preview_light.as_ref().or(pkg.preview.as_ref()),
        BaseScheme::Dark => pkg.preview.as_ref(),
    }?;
    decode_preview(bytes)
}

type Read = (ThemeInfo, Extras, Option<image::RgbaImage>);

impl ThemesDialog {
    /// The installer of `path`, reading it off the UI thread.
    pub(super) fn open_file(&mut self, path: PathBuf, return_to: Option<Tab>, cx: &mut Context<Self>) {
        self.open_package(Package::File(package_path(&path)), return_to, cx);
    }

    /// The installer of a file or a theme taken from a repository, reading
    /// it off the UI thread.
    pub(super) fn open_package(&mut self, from: Package, return_to: Option<Tab>, cx: &mut Context<Self>) {
        let Some(path) = from.path().cloned() else { return };
        self.face = Face::Confirm(Box::new(Confirm {
            from,
            info: None,
            extras: Extras::default(),
            preview: None,
            error: None,
            installing: None,
            return_to,
        }));
        let data = self.service.read(cx).data_paths().clone();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    let pkg = package::read(&path)?;
                    Ok::<Read, ThemeError>((store::inspect_package(&data, &pkg), extras_of(&pkg), preview_of(&pkg)))
                })
                .await;
            this.update(cx, |d, cx| {
                if let Face::Confirm(c) = &mut d.face {
                    match read {
                        Ok((info, extras, preview)) => {
                            c.info = Some(Box::new(info));
                            c.extras = extras;
                            c.preview = preview.map(render_image);
                        }
                        Err(e) => c.error = Some(e),
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// "Install from a file…": the file chooser, then the installer.
    pub(super) fn pick_file(&mut self, return_to: Option<Tab>, window: &mut Window, cx: &mut Context<Self>) {
        choose_path(
            window,
            cx,
            false,
            tr!("Choose a theme: its .heronite-theme file, or the theme.toml in its folder"),
            move |d: &mut Self, p, _, cx| {
                d.open_file(PathBuf::from(p), return_to, cx);
            },
        );
    }

    /// Downloads and checks `offer`'s package, then shows the installer.
    pub(super) fn prepare(&mut self, offer: &ThemeOffer, cx: &mut Context<Self>) {
        if self.preparing.is_some() {
            return;
        }
        let id = offer.entry.id.clone();
        self.preparing = Some(id.clone());
        self.entry_error = None;
        let origin = words::list_origin(&offer.list, offer.builtin);
        let task = self.service.update(cx, |s, cx| s.prepare_entry(offer.list.clone(), offer.entry.clone(), cx));
        cx.spawn(async move |this, cx| {
            let prepared = task.await;
            let extra = match &prepared {
                Ok(p) => {
                    let p = p.clone();
                    Some(cx.background_spawn(async move { (extras_of(&p.package), preview_of(&p.package)) }).await)
                }
                Err(_) => None,
            };
            this.update(cx, |d, cx| {
                d.preparing = None;
                match prepared {
                    Ok(p) => {
                        let (extras, preview) = extra.unwrap_or_default();
                        let info = Some(Box::new(p.info.clone()));
                        d.face = Face::Confirm(Box::new(Confirm {
                            from: Package::List { prepared: p, origin },
                            info,
                            extras,
                            preview: preview.map(render_image),
                            error: None,
                            installing: None,
                            return_to: Some(Tab::Community),
                        }));
                    }
                    Err(e) => d.entry_error = Some((id, e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Installs what the installer shows (the user saw what it is, so the
    /// same or an older version goes ahead too), then applies it when
    /// `apply` or when it is the theme in use. From the gallery, "Install
    /// only" goes back to it; anything else closes the dialog.
    pub(super) fn install(&mut self, apply: bool, cx: &mut Context<Self>) {
        let in_use = self.in_use(cx);
        let Face::Confirm(c) = &mut self.face else { return };
        let Some(info) = &c.info else { return };
        if c.installing.is_some() {
            return;
        }
        c.installing = Some(apply);
        c.error = None;
        let return_to = c.return_to;
        let id = info.id.clone();
        let apply = apply || in_use.as_deref() == Some(id.as_str());
        let (data, lists) = {
            let s = self.service.read(cx);
            (s.data_paths().clone(), s.lists().clone())
        };
        let job: Box<dyn FnOnce() -> Result<InstallOutcome, ThemeError> + Send> = match &c.from {
            Package::File(path) => {
                let (path, sha) = (path.clone(), info.sha256.clone());
                Box::new(move || store::install_approved(&data, &path, &sha))
            }
            // Its page is kept as where it came from; the copy goes.
            Package::Repo { dir, address } => {
                let (dir, sha, page) = (dir.clone(), info.sha256.clone(), address.page.clone());
                Box::new(move || {
                    let out = store::install_approved_as(&data, &dir, &sha, &page);
                    if out.is_ok() {
                        heronite_themes::repo::clear_repo_copy(&data);
                    }
                    out
                })
            }
            Package::List { prepared, .. } => {
                let prepared = prepared.clone();
                Box::new(move || lists.install_prepared(&data, &prepared, true))
            }
        };
        cx.spawn(async move |this, cx| {
            let done = cx.background_spawn(async move { job() }).await;
            this.update(cx, |d, cx| {
                match done {
                    Ok(out) => {
                        d.service.update(cx, |s, cx| {
                            if apply {
                                s.activate_theme(Some(out.id.clone()), cx);
                            }
                            s.refresh_lists(false, cx);
                        });
                        if let Some(tab) = return_to.filter(|_| !apply) {
                            d.picked = Some(id);
                            d.face = Face::Main(tab);
                        } else {
                            d.close(cx);
                        }
                    }
                    Err(e) => {
                        if let Face::Confirm(c) = &mut d.face {
                            c.installing = None;
                            c.error = Some(e);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Uses the installed theme `id` (`None`: the app's own look) at once.
    pub(super) fn apply(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.service.update(cx, |s, cx| s.activate_theme(id, cx));
        cx.notify();
    }

    /// Fetches the preview of `offer` for `scheme` off the UI thread, once.
    pub(super) fn want_preview(&mut self, offer: &ThemeOffer, scheme: BaseScheme, cx: &mut Context<Self>) {
        let key = super::gallery::preview_key(offer, scheme);
        if self.previews.contains_key(&key) || self.previews_loading.contains(&key) || self.previews_failed.contains(&key) {
            return;
        }
        self.previews_loading.insert(key.clone());
        let (lists, data) = {
            let s = self.service.read(cx);
            (s.lists().clone(), s.data_paths().clone())
        };
        let (list, entry) = (offer.list.clone(), offer.entry.clone());
        cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_spawn(async move {
                    let path = lists
                        .load_preview(&data, &list, &entry, scheme)
                        .map_err(|e| log::debug!("theme preview {}: {e}", entry.id))
                        .ok()?;
                    decode_preview(&std::fs::read(path).ok()?)
                })
                .await;
            this.update(cx, |d, cx| {
                d.previews_loading.remove(&key);
                match decoded {
                    Some(img) => {
                        d.previews.insert(key, render_image(img));
                    }
                    None => {
                        d.previews_failed.insert(key);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the lists again from the network (previews that failed are
    /// tried again).
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.previews_failed.clear();
        self.service.update(cx, |s, cx| s.refresh_lists(true, cx));
    }

    /// Adds the list typed in "Lists…" and reads it.
    pub(super) fn add_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.list_input.read(cx).value().trim().to_string();
        if url.is_empty() {
            return;
        }
        let (lists, app) = {
            let s = self.service.read(cx);
            (s.lists().clone(), s.app_paths().clone())
        };
        cx.spawn_in(window, async move |this, cx| {
            let added = cx.background_spawn(async move { lists.add(&app, &url) }).await;
            this.update_in(cx, |d, window, cx| {
                match added {
                    Ok(_) => {
                        d.list_error = None;
                        d.list_input.update(cx, |s, cx| s.set_value("", window, cx));
                        d.refresh(cx);
                    }
                    Err(e) => d.list_error = Some(words::list_error(&e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stops reading the list at `url` (the themes installed from it stay).
    pub(super) fn remove_list(&mut self, url: String, cx: &mut Context<Self>) {
        self.list_error = None;
        self.service.update(cx, |s, cx| s.remove_list(url, cx));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::package_path;

    #[test]
    fn the_manifest_of_a_folder_stands_for_the_folder() {
        assert_eq!(package_path(Path::new("/x/nord/theme.toml")), Path::new("/x/nord"));
        assert_eq!(package_path(Path::new("/x/nord.heronite-theme")), Path::new("/x/nord.heronite-theme"));
        assert_eq!(package_path(Path::new("/x/nord.zip")), Path::new("/x/nord.zip"));
        assert_eq!(package_path(Path::new("/x/other.toml")), Path::new("/x/other.toml"));
    }
}
