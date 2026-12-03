//! Off-UI-thread actions for [`ExtensionsManagerDialog`]: picking & inspecting
//! a package file, downloading a list entry, installing what was approved,
//! removing an extension, and adding/removing lists.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::*;
use heronite_ext::manifest::MANIFEST_FILE;
use heronite_i18n::tr;

use super::{ConfirmState, ExtensionsManagerDialog, ExtensionsModalTab, Face};
use crate::services::extensions::Inspected;
use crate::ui::fields::choose_path;

/// Choosing `extension.toml` inside a folder stands for that folder.
pub(super) fn package_path(chosen: &Path) -> PathBuf {
    let name = chosen.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match chosen.parent() {
        Some(dir) if name == MANIFEST_FILE => dir.to_path_buf(),
        _ => chosen.to_path_buf(),
    }
}

/// Decodes a PNG icon from a package into BGRA for GPUI.
fn decode_icon_png(icon: &Option<(String, Vec<u8>)>) -> Option<image::RgbaImage> {
    let (name, bytes) = icon.as_ref()?;
    if name != "icon.png" {
        return None;
    }
    let img = image::load_from_memory(bytes).ok()?;
    let mut rgba = img.thumbnail(128, 128).to_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some(rgba)
}

fn to_render_image(bgra: image::RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(bgra)]))
}

/// Default value of "Keep existing settings and secrets": UNCHECKED when the
/// author changed or when new public hosts were added.
pub(super) fn default_keep_settings(inspected: &Inspected) -> bool {
    let Some(diff) = &inspected.diff else {
        return true;
    };
    let hosts_added = diff.added.iter().any(|i| i.key.starts_with("network.hosts."));
    !(diff.author_changed || hosts_added)
}

impl ExtensionsManagerDialog {
    pub(super) fn pick_file(&mut self, return_to: ExtensionsModalTab, window: &mut Window, cx: &mut Context<Self>) {
        choose_path(
            window,
            cx,
            false,
            tr!("Choose an extension: its .heronite-ext file, or the extension.toml in its folder"),
            move |d: &mut Self, chosen, _, cx| {
                d.inspect_file(package_path(Path::new(&chosen)), return_to, cx);
            },
        );
    }

    pub(super) fn inspect_file(&mut self, path: PathBuf, return_to: ExtensionsModalTab, cx: &mut Context<Self>) {
        self.face = Face::Confirm(Box::new(ConfirmState {
            inspected: None,
            icon_image: None,
            error: None,
            installing: false,
            keep_settings: true,
            return_to,
        }));
        let task = self.service.update(cx, |s, cx| s.inspect_file(path, cx));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let icon = match &res {
                Ok(insp) => {
                    let ic = insp.package.icon.clone();
                    cx.background_spawn(async move { decode_icon_png(&ic) }).await
                }
                Err(_) => None,
            };
            this.update(cx, |d, cx| {
                if let Face::Confirm(c) = &mut d.face {
                    match res {
                        Ok(insp) => {
                            c.keep_settings = default_keep_settings(&insp);
                            c.inspected = Some(insp);
                            c.icon_image = icon.map(to_render_image);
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

    pub(super) fn download_entry(&mut self, list_key: String, ext_id: String, return_to: ExtensionsModalTab, cx: &mut Context<Self>) {
        if self.downloading.is_some() {
            return;
        }
        self.downloading = Some(ext_id.clone());
        self.browse_error = None;
        let task = self.service.update(cx, |s, cx| s.download_entry(&list_key, &ext_id, cx));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let icon = match &res {
                Ok(insp) => {
                    let ic = insp.package.icon.clone();
                    cx.background_spawn(async move { decode_icon_png(&ic) }).await
                }
                Err(_) => None,
            };
            this.update(cx, |d, cx| {
                d.downloading = None;
                match res {
                    Ok(insp) => {
                        let keep = default_keep_settings(&insp);
                        d.face = Face::Confirm(Box::new(ConfirmState {
                            inspected: Some(insp),
                            icon_image: icon.map(to_render_image),
                            error: None,
                            installing: false,
                            keep_settings: keep,
                            return_to,
                        }));
                    }
                    Err(e) => {
                        d.browse_error = Some(e);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn install_confirmed(&mut self, cx: &mut Context<Self>) {
        let Face::Confirm(c) = &mut self.face else { return };
        if c.installing {
            return;
        }
        let Some(insp) = c.inspected.clone() else { return };
        c.installing = true;
        c.error = None;
        let keep = c.keep_settings;
        let task = self.service.update(cx, |s, cx| s.install_approved(insp, keep, cx));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |d, cx| {
                match res {
                    Ok(_) => {
                        d.face = Face::Main(ExtensionsModalTab::Installed);
                    }
                    Err(e) => {
                        if let Face::Confirm(c) = &mut d.face {
                            c.installing = false;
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

    pub(super) fn remove_ext(&mut self, id: String, keep_settings: bool, cx: &mut Context<Self>) {
        if self.remove_busy {
            return;
        }
        self.remove_busy = true;
        let task = self.service.update(cx, |s, cx| s.remove(&id, keep_settings, cx));
        cx.spawn(async move |this, cx| {
            let _ = task.await;
            this.update(cx, |d, cx| {
                d.remove_busy = false;
                d.remove_target = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn toggle_enabled(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        let task = self.service.update(cx, |s, cx| s.set_enabled(&id, enabled, cx));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                // Shown above the list (a revoked or damaged extension cannot be turned on).
                this.browse_error = result.err();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn add_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.list_busy {
            return;
        }
        let text = self.list_input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.list_busy = true;
        self.list_error = None;
        let task = self.service.update(cx, |s, cx| s.add_list(&text, cx));
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            this.update_in(cx, |d, window, cx| {
                d.list_busy = false;
                match res {
                    Ok(()) => {
                        d.list_error = None;
                        d.list_input.update(cx, |st, cx| st.set_value("", window, cx));
                    }
                    Err(e) => d.list_error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn remove_list(&mut self, key: String, cx: &mut Context<Self>) {
        if self.list_busy {
            return;
        }
        self.list_busy = true;
        self.list_error = None;
        let task = self.service.update(cx, |s, cx| s.remove_list(&key, cx));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |d, cx| {
                d.list_busy = false;
                if let Err(e) = res {
                    d.list_error = Some(e);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}
