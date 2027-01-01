use std::sync::Mutex;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use serde_json::json;

use super::{Page, PageEvent};
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::services::extensions::{self, ActiveSurfaceId};
use crate::theme;
use crate::ui::hui::{self, HuiSurfaceView};

struct Known {
    ext_id: String,
    page_id: String,
    title: &'static str,
    icon: Icon,
}

static PAGES: Mutex<Vec<Known>> = Mutex::new(Vec::new());

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ExtPage(u32);

// A manifest's page id must start with a letter or digit. Even an extension
// that already has a page called "store" gets its own, distinct store sheet.
const STORE: &str = "@store";

/// `ext:<extension id>/<page id>` into its two ids.
pub fn parse_route(route: &str) -> Option<(&str, &str)> {
    let rest = route.strip_prefix("ext:")?;
    let (ext, page) = rest.split_once('/')?;
    (!ext.is_empty() && !page.is_empty() && !page.contains('/')).then_some((ext, page))
}

impl ExtPage {
    /// A store has a native sheet even when it contributes no navigation pages.
    pub fn store(m: &heronite_ext::Manifest) -> Option<Self> {
        let library = m.library.as_ref()?;
        let icon = match library.store.as_str() {
            "psn" => Icon::BrandPlayStation,
            "humble" | "humble-bundle" => Icon::BrandHumble,
            "nintendo" => Icon::SportsEsports,
            "google-play" => Icon::PlayArrow,
            _ => Icon::Storefront,
        };
        Some(Self::of(&m.id, STORE, &library.name, icon))
    }

    pub fn is_store(self) -> bool {
        self.with(|k| k.page_id == STORE).unwrap_or(false)
    }

    /// The handle of the page `page_id` of `ext_id` (made the first time).
    pub fn of(ext_id: &str, page_id: &str, label: &str, icon: Icon) -> ExtPage {
        let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = pages.iter().position(|k| k.ext_id == ext_id && k.page_id == page_id) {
            // A new label (an update) is a new title; the old one stays leaked.
            if pages[i].title != label {
                pages[i].title = Box::leak(label.to_owned().into_boxed_str());
            }
            pages[i].icon = icon;
            return ExtPage(i as u32);
        }
        pages.push(Known {
            ext_id: ext_id.to_owned(),
            page_id: page_id.to_owned(),
            title: Box::leak(label.to_owned().into_boxed_str()),
            icon,
        });
        ExtPage((pages.len() - 1) as u32)
    }

    /// The page a `ext:<id>/<page>` route names, when an enabled extension
    /// contributes it.
    pub fn from_route(route: &str) -> Option<ExtPage> {
        let (ext_id, page_id) = parse_route(route)?;
        for m in hui::cached_manifests() {
            if m.id != ext_id {
                continue;
            }
            if page_id == STORE {
                return Self::store(&m);
            }
            let page = m.contributes.nav_pages.iter().find(|p| p.id == page_id)?;
            let icon = page.icon.as_deref().map_or(Icon::Extension, hui::ext_icon);
            return Some(ExtPage::of(&m.id, &page.id, &page.label, icon));
        }
        None
    }

    fn with<T>(self, f: impl FnOnce(&Known) -> T) -> Option<T> {
        PAGES.lock().unwrap_or_else(|e| e.into_inner()).get(self.0 as usize).map(f)
    }

    pub fn ids(self) -> Option<(String, String)> {
        self.with(|k| (k.ext_id.clone(), k.page_id.clone()))
    }

    pub fn title(self) -> &'static str {
        self.with(|k| k.title).unwrap_or("")
    }

    pub fn icon(self) -> Icon {
        self.with(|k| k.icon).unwrap_or(Icon::Extension)
    }

    /// The extension is enabled and still contributes the page.
    pub fn available(self) -> bool {
        let Some((ext_id, page_id)) = self.ids() else { return false };
        hui::cached_manifests().iter().any(|m| {
            m.id == ext_id && if page_id == STORE { m.library.is_some() } else { m.contributes.nav_pages.iter().any(|p| p.id == page_id) }
        })
    }
}

pub struct ExtPageView {
    page: ExtPage,
    surface: Option<ActiveSurfaceId>,
    view: Option<Entity<HuiSurfaceView>>,
    error: Option<String>,
    closed: bool,
    _sub: Option<Subscription>,
}

impl EventEmitter<PageEvent> for ExtPageView {}

impl ExtPageView {
    pub fn new(page: ExtPage, cx: &mut Context<Self>) -> Self {
        let mut this = Self { page, surface: None, view: None, error: None, closed: false, _sub: None };
        this.open(cx);
        this
    }

    /// The surface ended (closed by the user or the script): a new visit opens it again.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let Some((ext_id, page_id)) = self.page.ids() else { return };
        let surface_name = hui::cached_manifests()
            .iter()
            .find(|m| m.id == ext_id)
            .and_then(|m| m.contributes.nav_pages.iter().find(|p| p.id == page_id))
            .map(|p| p.surface.clone());
        let (Some(service), Some(surface_name)) = (extensions::extensions_started(cx), surface_name) else {
            self.error = Some(tr!("This page is not available.").to_string());
            return;
        };
        let props = json!({ "pageId": page_id });
        // Hosted here: it must not also open as a dialog.
        match service.update(cx, |s, cx| s.open_surface_with(&ext_id, &surface_name, props, true, true, cx)) {
            Ok(id) => {
                let view = cx.new(|cx| HuiSurfaceView::new_page(id, cx));
                self._sub = Some(cx.subscribe(&view, |this, _, ev: &DialogEvent, cx| {
                    if matches!(ev, DialogEvent::Close) {
                        this.closed = true;
                        cx.emit(PageEvent::Navigate(Page::Collection));
                    }
                }));
                self.surface = Some(id);
                self.view = Some(view);
            }
            Err(e) => self.error = Some(e),
        }
    }
}

impl Render for ExtPageView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_frame = self
            .surface
            .zip(extensions::extensions_started(cx))
            .is_some_and(|(id, svc)| svc.read(cx).surface(id).is_some_and(|s| s.surface.is_some()));
        let note = |text: String| {
            div().size_full().flex().items_center().justify_center().text_size(px(13.)).text_color(theme::text_muted()).child(text)
        };
        match (&self.view, &self.error) {
            (Some(view), _) if has_frame => div().size_full().child(view.clone()).into_any_element(),
            (_, Some(e)) => note(e.clone()).into_any_element(),
            _ => note(tr!("Loading\u{2026}").to_string()).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ExtPage, Icon, Page};

    #[test]
    fn a_store_route_does_not_take_over_a_contributed_store_page() {
        let manifest = heronite_ext::manifest::parse(
            r#"api = 1
id = "route-test"
name = "Sample extension"
version = "1.0.0"
author = "Tests"
main = "main.js"
[permissions.library]
store = true
[library]
store = "sample"
name = "Sample Shop"
[[contributes.nav_pages]]
id = "store"
label = "Account"
surface = "account"
"#,
        )
        .unwrap();
        let store = ExtPage::store(&manifest).unwrap();
        let page = ExtPage::of(&manifest.id, "store", "Account", Icon::Extension);
        assert!(store.is_store());
        assert!(!page.is_store());
        assert_eq!(Page::Ext(store).route(), "ext:route-test/@store");
        assert_eq!(Page::Ext(page).route(), "ext:route-test/store");
        assert_eq!(store.title(), "Sample Shop");
        assert_eq!(page.title(), "Account");
    }
}
