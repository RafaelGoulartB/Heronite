//! Settings → Extensions: hosts the standardized [`ExtensionSettingsPanel`]
//! for every installed general extension, with a sidebar/selector to switch
//! between them.

mod activity_tab;
mod config_collections;
mod config_tab;
mod panel;
mod permissions_tab;
mod sources;
mod validate;

pub(crate) use panel::{origin_badge_text, risk_pill};
pub use panel::{ExtensionSettingsPanel, PanelEvent};
pub(crate) use permissions_tab::render_permission_row;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::SettingsPage;
use crate::icons::Icon;
use crate::services::extensions::{extensions_service, ExtensionsEvent};
use crate::theme;
use crate::ui::controls::{card, nav_pill};
use crate::ui::fields::meta_text;

/// Extension id requested by another view before opening Settings → Extensions.
struct PendingExtension(String);
impl Global for PendingExtension {}

/// Selects `ext_id` the next time Settings → Extensions is shown.
#[allow(dead_code, reason = "entry point for jumping directly to an extension's settings")]
pub fn request_extension(ext_id: String, cx: &mut App) {
    cx.set_global(PendingExtension(ext_id));
}

fn take_requested_extension(cx: &mut App) -> Option<String> {
    cx.has_global::<PendingExtension>().then(|| cx.remove_global::<PendingExtension>().0)
}

#[derive(Default)]
pub struct State {
    selected: Option<String>,
    panel: Option<Entity<ExtensionSettingsPanel>>,
    svc_sub: Option<Subscription>,
    panel_sub: Option<Subscription>,
}

pub(super) fn shown(page: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let service = extensions_service(cx);
    if page.extensions.svc_sub.is_none() {
        page.extensions.svc_sub = Some(cx.subscribe_in(&service, window, |page, _, ev: &ExtensionsEvent, window, cx| {
            if matches!(ev, ExtensionsEvent::Changed) {
                sync_selection(page, window, cx);
                cx.notify();
            }
        }));
    }
    if let Some(req) = take_requested_extension(cx) {
        page.extensions.selected = Some(req);
    }
    sync_selection(page, window, cx);
}

fn sync_selection(page: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let installed = extensions_service(cx).read(cx).installed().to_vec();
    let keep = page.extensions.selected.as_deref().filter(|id| installed.iter().any(|e| e.id == *id)).map(str::to_owned);
    let target = keep.or_else(|| installed.first().map(|e| e.id.clone()));
    page.extensions.selected = target.clone();
    match target {
        Some(id) => {
            if let Some(panel) = &page.extensions.panel {
                panel.update(cx, |p, cx| p.set_ext(id, window, cx));
            } else {
                let app_paths = page.ctx.app.clone();
                let panel = cx.new(|cx| ExtensionSettingsPanel::new(id, app_paths, window, cx));
                page.extensions.panel_sub = Some(cx.subscribe_in(&panel, window, |page, _, ev: &PanelEvent, window, cx| {
                    if let PanelEvent::Removed = ev {
                        sync_selection(page, window, cx);
                    }
                    cx.notify();
                }));
                page.extensions.panel = Some(panel);
            }
        }
        None => {
            page.extensions.panel = None;
            page.extensions.panel_sub = None;
        }
    }
}

pub(super) fn render(page: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) -> AnyElement {
    let service = extensions_service(cx);
    let (installed, disabled) = {
        let s = service.read(cx);
        (s.installed().to_vec(), s.disabled())
    };

    if disabled {
        return card([meta_text(tr!("Extensions are disabled for this session.")).py(px(14.)).into_any_element()]).into_any_element();
    }

    if installed.is_empty() {
        return card([div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .py(px(16.))
            .child(div().text_size(px(14.)).text_color(theme::text_primary()).child(tr!("No extensions installed yet")))
            .child(meta_text(tr!("Open Extensions from the ☰ menu to browse the gallery or install an extension from a file.")))
            .into_any_element()])
        .into_any_element();
    }

    sync_selection(page, window, cx);

    let wide = super::room(window) >= 720.;
    let mut selector = div().flex().gap(px(4.)).when(wide, |d| d.flex_col().w(px(210.)).flex_none()).when(!wide, |d| d.flex_wrap());
    for ext in &installed {
        let active = page.extensions.selected.as_deref() == Some(ext.id.as_str());
        let id = ext.id.clone();
        selector = selector.child(
            nav_pill(SharedString::from(format!("settings-ext-pick-{}", ext.id)), Icon::Extension, ext.name().to_owned(), active).on_click(
                cx.listener(move |page, _, window, cx| {
                    page.extensions.selected = Some(id.clone());
                    sync_selection(page, window, cx);
                    cx.notify();
                }),
            ),
        );
    }

    let panel_el = page.extensions.panel.as_ref().map(|p| p.clone().into_any_element()).unwrap_or_else(|| div().into_any_element());

    if wide {
        div().flex().items_start().gap(px(18.)).child(selector).child(div().flex_1().min_w_0().child(panel_el)).into_any_element()
    } else {
        div().flex().flex_col().gap(px(14.)).child(selector).child(panel_el).into_any_element()
    }
}
