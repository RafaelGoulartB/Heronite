//! Extensions management modal (opened from ☰ → Extensions):
//!
//! - **Face 1 — Manage** (`installed.rs`, `browse.rs`): two tabs (`Installed`
//!   and `Browse`) for managing installed general extensions, toggling them on
//!   or off, updating, removing (keeping or wiping settings & secrets),
//!   installing from a `.heronite-ext` / `extension.toml` file, and browsing
//!   extension index lists.
//! - **Face 2 — Confirm Install & Update Permission Diff** (`confirm.rs`):
//!   risk-tiered permissions (`High`, `Medium`, `Low`), explicit update diff
//!   (`+ Added`, `- Removed`, `! Author changed`), and opt-in setting carry-over.
//! - **Face 3 — Lists Manager** (`lists_manager.rs`): Heronite's official list
//!   plus user-added HTTPS or local lists.
//! - **Face 4 — Standardized Extension Settings**: embeds the exact same
//!   [`ExtensionSettingsPanel`] used in Settings → Extensions.

mod actions;
mod browse;
mod confirm;
mod installed;
mod lists_manager;
mod permission_prompt;

use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::AppPaths;
use heronite_i18n::tr;

pub use permission_prompt::PermissionPromptDialog;

use super::DialogEvent;
use crate::pages::settings::extensions::{ExtensionSettingsPanel, PanelEvent};
use crate::services::extensions::{extensions_service, ExtensionsService, Inspected};
use crate::ui::controls::tabs;
use crate::ui::dialog::{dialog, dialog_scrolled_with_back, DialogProps};
use crate::ui::fields::new_input;

/// Which top-level tab of the Extensions modal is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtensionsModalTab {
    Installed,
    Browse,
}

/// Filter chips on the Browse (Gallery) tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BrowseFilter {
    All,
    Updates,
    Installed,
}

/// State of Face 2 (Confirm install / update permission diff).
pub(super) struct ConfirmState {
    pub inspected: Option<Inspected>,
    pub icon_image: Option<Arc<RenderImage>>,
    pub error: Option<String>,
    pub installing: bool,
    pub keep_settings: bool,
    pub return_to: ExtensionsModalTab,
}

pub(super) enum Face {
    Main(ExtensionsModalTab),
    Confirm(Box<ConfirmState>),
    Lists { return_to: ExtensionsModalTab },
    Settings { ext_name: String, panel: Entity<ExtensionSettingsPanel>, _sub: Subscription },
}

pub struct ExtensionsManagerDialog {
    pub(super) service: Entity<ExtensionsService>,
    pub(super) app_paths: AppPaths,
    pub(super) face: Face,
    pub(super) query: Entity<InputState>,
    pub(super) filter: BrowseFilter,
    /// Selected entry `(list_key, ext_id)` on the Browse tab.
    pub(super) picked: Option<(String, String)>,
    /// Entry id currently downloading for inspection.
    pub(super) downloading: Option<String>,
    /// Last download/inspect error on the Browse or Installed tab.
    pub(super) browse_error: Option<String>,
    /// Installed extension currently asking for removal confirmation.
    pub(super) remove_target: Option<String>,
    pub(super) remove_keep_settings: bool,
    pub(super) remove_busy: bool,
    /// Input & error on the Lists manager face.
    pub(super) list_input: Entity<InputState>,
    pub(super) list_error: Option<String>,
    pub(super) list_busy: bool,
    pub(super) scroll: ScrollHandle,
}

impl EventEmitter<DialogEvent> for ExtensionsManagerDialog {}

impl ExtensionsManagerDialog {
    pub fn open(tab: ExtensionsModalTab, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service = extensions_service(cx);
        // Off for this run: nothing to browse or install, only what is installed.
        let tab = if service.read(cx).disabled() { ExtensionsModalTab::Installed } else { tab };
        cx.observe(&service, |_, _, cx| cx.notify()).detach();

        let query = new_input(window, cx, "", tr!("Search extensions"));
        cx.subscribe_in(&query, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        let list_input = new_input(window, cx, "", "https://");
        cx.subscribe_in(&list_input, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.add_list(window, cx);
            }
        })
        .detach();

        cx.on_release_in(window, |d: &mut Self, window, _| {
            if let Face::Confirm(c) = &mut d.face {
                if let Some(img) = c.icon_image.take() {
                    let _ = window.drop_image(img);
                }
            }
        })
        .detach();

        let should_fetch = {
            let s = service.read(cx);
            !s.disabled() && s.lists().read_at.is_none() && !s.lists().reading
        };
        if should_fetch {
            service.update(cx, |s, cx| s.fetch_lists(cx));
        }

        Self {
            service,
            app_paths: AppPaths::detect(),
            face: Face::Main(tab),
            query,
            filter: BrowseFilter::All,
            picked: None,
            downloading: None,
            browse_error: None,
            remove_target: None,
            remove_keep_settings: true,
            remove_busy: false,
            list_input,
            list_error: None,
            list_busy: false,
            scroll: ScrollHandle::new(),
        }
    }

    /// The installer of a package or an extension's folder, as "Install from
    /// file…" opens it (`HERONITE_DEBUG_DIALOG=extension-package:<path>`).
    pub fn open_package(path: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut dialog = Self::open(ExtensionsModalTab::Installed, window, cx);
        dialog.inspect_file(actions::package_path(&path), ExtensionsModalTab::Installed, cx);
        dialog
    }

    pub fn on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.face {
            Face::Confirm(c) if !c.installing => {
                let back = c.return_to;
                self.face = Face::Main(back);
                cx.notify();
                true
            }
            Face::Lists { return_to } => {
                let back = *return_to;
                self.list_error = None;
                self.face = Face::Main(back);
                cx.notify();
                true
            }
            Face::Settings { .. } => {
                self.face = Face::Main(ExtensionsModalTab::Installed);
                cx.notify();
                true
            }
            Face::Main(ExtensionsModalTab::Installed) if self.remove_target.is_some() => {
                self.remove_target = None;
                cx.notify();
                true
            }
            _ => false,
        }
    }

    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(DialogEvent::Close);
    }

    pub(super) fn open_settings(&mut self, ext_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let ext_name = self.service.read(cx).installed_ext(&ext_id).map(|e| e.name().to_owned()).unwrap_or_else(|| ext_id.clone());
        let app_paths = self.app_paths.clone();
        let panel = cx.new(|cx| ExtensionSettingsPanel::new(ext_id.clone(), app_paths, window, cx));
        let sub = cx.subscribe_in(&panel, window, |this: &mut Self, _, ev: &PanelEvent, _, cx| match ev {
            PanelEvent::UpdateRequested(id) => {
                let target = this.service.read(cx).updates().iter().find(|u| u.id == *id).map(|u| (u.list.clone(), u.id.clone()));
                if let Some((list_key, id)) = target {
                    this.download_entry(list_key, id, ExtensionsModalTab::Installed, cx);
                }
            }
            PanelEvent::Removed => {
                this.face = Face::Main(ExtensionsModalTab::Installed);
                cx.notify();
            }
        });
        self.face = Face::Settings { ext_name, panel, _sub: sub };
        cx.notify();
    }
}

impl Render for ExtensionsManagerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let area = crate::ui::content_size(window);
        let (vw, vh) = (f32::from(area.width), f32::from(area.height));
        let entity = cx.entity().downgrade();
        let on_close = move |_: &mut Window, cx: &mut App| {
            entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
        };

        match &self.face {
            Face::Main(tab) => {
                let tab = *tab;
                let updates = self.service.read(cx).updates().len();
                let browse_label = if updates > 0 { format!("{} ({updates})", tr!("Browse")) } else { tr!("Browse").to_owned() };
                // Off for this run: no Browse tab (nothing can be installed).
                let mut tab_list = vec![(ExtensionsModalTab::Installed, tr!("Installed").to_owned())];
                if !self.service.read(cx).disabled() {
                    tab_list.push((ExtensionsModalTab::Browse, browse_label));
                }
                let switcher = {
                    let entity = cx.entity().downgrade();
                    tabs("ext-modal-tabs", &tab_list, tab, move |next, _, cx| {
                        entity
                            .update(cx, |d, cx| {
                                d.face = Face::Main(next);
                                d.browse_error = None;
                                if next == ExtensionsModalTab::Browse {
                                    let need_fetch = {
                                        let s = d.service.read(cx);
                                        s.lists().read_at.is_none() && !s.lists().reading
                                    };
                                    if need_fetch {
                                        d.service.update(cx, |s, cx| s.fetch_lists(cx));
                                    }
                                }
                                cx.notify();
                            })
                            .ok();
                    })
                };

                let body_h = crate::ui::dialog::addons_list_height(vh);
                let (content, footer): (AnyElement, Div) = match tab {
                    ExtensionsModalTab::Installed => {
                        (self.render_installed(body_h, cx).into_any_element(), self.render_installed_footer(cx))
                    }
                    ExtensionsModalTab::Browse => (self.render_browse(body_h, cx).into_any_element(), self.render_browse_footer(cx)),
                };

                let top = crate::ui::dialog::addons_top_row()
                    .child(switcher)
                    .child(div().flex_1())
                    .child(crate::ui::dialog::make_your_own(
                        "ext-make-your-own",
                        tr!("Make your own extension"),
                        EXTENSIONS_GUIDE,
                        tr!("An extension is a folder with an extension.toml and a script. heronite-rs ext new makes one to start from; the guide shows the rest."),
                    ));
                let body = div().flex().flex_col().gap(px(14.)).child(top).child(crate::ui::dialog::addons_tab_area(vh, content));
                dialog(
                    DialogProps {
                        id: "extensions-manager".into(),
                        title: tr!("Extensions").into(),
                        width: crate::ui::dialog::ADDONS_DIALOG_WIDTH.min(vw * 0.96),
                        height: None,
                    },
                    body.into_any_element(),
                    Some(footer.into_any_element()),
                    on_close,
                )
            }
            Face::Confirm(_) => {
                let title = self.confirm_title();
                let body = self.render_confirm(cx);
                let footer = self.render_confirm_footer(cx);
                let props = DialogProps { id: "ext-confirm".into(), title: title.into(), width: 680f32.min(vw * 0.96), height: None };
                let entity = cx.entity().downgrade();
                dialog_scrolled_with_back(
                    props,
                    &self.scroll,
                    body.into_any_element(),
                    Some(footer.into_any_element()),
                    move |_, cx| {
                        entity
                            .update(cx, |d, cx| {
                                d.on_escape(cx);
                            })
                            .ok();
                    },
                    on_close,
                )
            }
            Face::Lists { .. } => {
                let body = self.render_lists_face(cx);
                let footer = self.render_lists_footer(cx);
                let props = DialogProps {
                    id: "ext-lists".into(),
                    title: tr!("Extension lists").into(),
                    width: 680f32.min(vw * 0.96),
                    height: None,
                };
                let entity = cx.entity().downgrade();
                dialog_scrolled_with_back(
                    props,
                    &self.scroll,
                    body.into_any_element(),
                    Some(footer.into_any_element()),
                    move |_, cx| {
                        entity
                            .update(cx, |d, cx| {
                                d.on_escape(cx);
                            })
                            .ok();
                    },
                    on_close,
                )
            }
            Face::Settings { ext_name, panel, .. } => {
                let title = tr!("{name} settings", name = ext_name.clone());
                let panel_el = panel.clone().into_any_element();
                let props = DialogProps {
                    id: "ext-settings-modal".into(),
                    title: title.into(),
                    width: 920f32.min(vw * 0.96),
                    height: Some((vh * 0.72).clamp(380., 680.)),
                };
                let entity = cx.entity().downgrade();
                dialog_scrolled_with_back(
                    props,
                    &self.scroll,
                    panel_el,
                    None,
                    move |_, cx| {
                        entity
                            .update(cx, |d, cx| {
                                d.on_escape(cx);
                            })
                            .ok();
                    },
                    on_close,
                )
            }
        }
    }
}

/// The guide to making an extension, in the repository's docs.
const EXTENSIONS_GUIDE: &str = "https://github.com/RafaelGoulartB/Heronite/blob/main/docs/extension/extensions.md";

/// The one reminder of what extensions are, in the dialog's footer beside
/// its buttons (and in the install confirmation): a quiet line that wraps
/// when the footer is narrow, the warning colour only on its small icon.
pub(crate) fn stability_note() -> Div {
    use crate::icons::Icon;
    use crate::theme;
    use crate::ui::icon;
    div().flex().flex_1().min_w_0().items_center().gap(px(6.)).child(icon(Icon::Warning, px(13.), theme::readable(theme::warning()))).child(
        div()
            .flex_1()
            .min_w_0()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme::text_dim())
            .child(tr!("Extensions are made by their authors, not by Heronite; a faulty one can make it unstable.")),
    )
}
