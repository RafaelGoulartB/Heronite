mod actions;
mod confirm;
mod gallery;
mod installed;
mod lists_manager;
mod repo;
pub mod words;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_themes::lists::Origin;
use heronite_themes::repo::{clear_repo_copy, RepoAddress, RepoError};
use heronite_themes::{PreparedTheme, ThemeError, ThemeInfo};

use super::DialogEvent;
use crate::services::themes::ThemeService;
use crate::ui::controls::tabs;
use crate::ui::dialog::{dialog, dialog_scrolled_with_back, DialogProps};
use crate::ui::fields::new_input;

/// Which top-level tab of the Themes modal is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Installed,
    Community,
}

/// The filters above the gallery's entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Filter {
    All,
    Dark,
    Light,
    Layouts,
    Updates,
}

enum Package {
    File(PathBuf),
    List { prepared: Arc<PreparedTheme>, origin: Origin },
    Repo { dir: PathBuf, address: RepoAddress },
}

impl Package {
    fn path(&self) -> Option<&PathBuf> {
        match self {
            Self::File(path) | Self::Repo { dir: path, .. } => Some(path),
            Self::List { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Extras {
    icons: usize,
    background: bool,
    contrast_adjusted: bool,
}

struct Confirm {
    from: Package,
    info: Option<Box<ThemeInfo>>,
    extras: Extras,
    preview: Option<Arc<RenderImage>>,
    error: Option<ThemeError>,
    installing: Option<bool>,
    return_to: Option<Tab>,
}

enum Face {
    Main(Tab),
    Confirm(Box<Confirm>),
    Repo,
}

pub struct ThemesDialog {
    service: Entity<ThemeService>,
    face: Face,
    query: Entity<InputState>,
    filter: Filter,
    picked: Option<String>,
    light_preview: bool,
    lists_open: bool,
    list_input: Entity<InputState>,
    list_error: Option<String>,
    preparing: Option<String>,
    entry_error: Option<(String, ThemeError)>,
    previews: HashMap<String, Arc<RenderImage>>,
    previews_loading: HashSet<String>,
    previews_failed: HashSet<String>,
    installed_previews: HashMap<String, installed::InstalledPreview>,
    installed_loading: HashSet<String>,
    installed_failed: HashSet<String>,
    dev_preview: Option<(String, Option<Arc<RenderImage>>, Option<Arc<RenderImage>>)>,
    dev_preview_loading: Option<String>,
    confirm_remove: Option<String>,
    card_menu: Option<(String, Point<Pixels>)>,
    card_remove: Option<String>,
    repo_input: Entity<InputState>,
    repo_error: Option<RepoError>,
    repo_fetching: bool,
    network_pending: bool,
    scroll: ScrollHandle,
    installed_scroll: ScrollHandle,
}

impl EventEmitter<DialogEvent> for ThemesDialog {}

impl ThemesDialog {
    fn build(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service = crate::services::themes(cx);
        cx.observe(&service, |d: &mut Self, service, cx| {
            if d.network_pending && service.read(cx).snapshot().read_at.is_some() {
                d.network_pending = false;
                service.update(cx, |s, cx| s.refresh_lists(true, cx));
            }
            cx.notify();
        })
        .detach();
        let query = new_input(window, cx, "", tr!("Search themes"));
        cx.subscribe_in(&query, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        // The previews are GPU textures: dropping the last handle does not free
        // them, so a dialog opened again and again would keep every set.
        cx.on_release_in(window, |d: &mut Self, window, cx| {
            for img in d.images() {
                let _ = window.drop_image(img);
            }
            // A theme taken from a repository and not installed.
            let data = d.service.read(cx).data_paths().clone();
            cx.background_executor().spawn(async move { clear_repo_copy(&data) }).detach();
        })
        .detach();
        let list_input = new_input(window, cx, "", "https://");
        cx.subscribe_in(&list_input, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.add_list(window, cx);
            }
        })
        .detach();
        let repo_input = new_input(window, cx, "", "https://github.com/\u{2026}");
        cx.subscribe_in(&repo_input, window, |this: &mut Self, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::PressEnter { .. } => this.fetch_repo(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        Self {
            service,
            face: Face::Main(Tab::Installed),
            query,
            filter: Filter::All,
            picked: None,
            light_preview: false,
            lists_open: false,
            list_input,
            list_error: None,
            preparing: None,
            entry_error: None,
            previews: HashMap::new(),
            previews_loading: HashSet::new(),
            previews_failed: HashSet::new(),
            installed_previews: HashMap::new(),
            installed_loading: HashSet::new(),
            installed_failed: HashSet::new(),
            dev_preview: None,
            dev_preview_loading: None,
            confirm_remove: None,
            card_menu: None,
            card_remove: None,
            repo_input,
            repo_error: None,
            repo_fetching: false,
            network_pending: false,
            scroll: ScrollHandle::new(),
            installed_scroll: ScrollHandle::new(),
        }
    }

    fn images(&mut self) -> Vec<Arc<RenderImage>> {
        let mut out: Vec<Arc<RenderImage>> = self.previews.drain().map(|(_, img)| img).collect();
        for p in std::mem::take(&mut self.installed_previews).into_values() {
            out.extend(p.image_dark);
            out.extend(p.image_light);
        }
        if let Some((_, dark, light)) = self.dev_preview.take() {
            out.extend(dark);
            out.extend(light);
        }
        if let Face::Confirm(c) = &mut self.face {
            out.extend(c.preview.take());
        }
        out
    }

    /// The Themes modal on the Installed tab (installed themes, variant,
    /// options, recommended look, file/dev link), also reading cached lists
    /// so update badges appear right away.
    pub fn manage(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = Self::build(window, cx);
        this.service.update(cx, |s, cx| s.refresh_lists(false, cx));
        this
    }

    /// The gallery tab: what was read before at once, then the lists from the
    /// network; `pick` shows that theme first.
    pub fn gallery(pick: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(window, cx);
        this.face = Face::Main(Tab::Community);
        this.picked = pick;
        // A read started now drops the one before it: the copies kept show
        // first, then the network's.
        if this.service.read(cx).snapshot().read_at.is_some() {
            this.service.update(cx, |s, cx| s.refresh_lists(true, cx));
        } else {
            this.network_pending = true;
            this.service.update(cx, |s, cx| s.refresh_lists(false, cx));
        }
        this
    }

    /// The installer of the package at `path` (a `.heronite-theme`, a zip,
    /// a folder or the `theme.toml` in it).
    pub fn file(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(window, cx);
        this.open_file(path, None, cx);
        this
    }

    /// "From a repository…" with `address` typed and downloading (empty:
    /// the field, to fill).
    pub fn repo(address: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(window, cx);
        this.repo_input.update(cx, |s, cx| s.set_value(address.to_owned(), window, cx));
        this.open_repo(window, cx);
        this.fetch_repo(cx);
        this
    }

    /// Esc closes a card's menu, cancels a removal, goes back from the
    /// installer and from "From a repository…", and closes "Lists…".
    pub fn on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.face {
            Face::Confirm(c) if c.installing.is_none() => {
                if let Some(tab) = c.return_to {
                    self.face = Face::Main(tab);
                    cx.notify();
                    return true;
                }
                false
            }
            Face::Repo if !self.repo_fetching => {
                self.repo_error = None;
                self.face = Face::Main(Tab::Installed);
                cx.notify();
                true
            }
            Face::Main(Tab::Installed) if self.card_menu.is_some() => {
                self.card_menu = None;
                cx.notify();
                true
            }
            Face::Main(Tab::Installed) if self.confirm_remove.is_some() || self.card_remove.is_some() => {
                self.confirm_remove = None;
                self.card_remove = None;
                cx.notify();
                true
            }
            Face::Main(Tab::Community) if self.lists_open => {
                self.lists_open = false;
                cx.notify();
                true
            }
            _ => false,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(DialogEvent::Close);
    }

    fn in_use(&self, cx: &App) -> Option<String> {
        let s = self.service.read(cx);
        if s.dev_dir().is_some() {
            return None;
        }
        s.active_resolved().map(|t| t.id.clone())
    }
}

/// A preview picture's bytes, scaled down and in the order GPUI draws
/// (BGRA); `None` when they are not a picture.
pub(crate) fn decode_preview(bytes: &[u8]) -> Option<image::RgbaImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let mut rgba = img.thumbnail(800, 500).to_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some(rgba)
}

/// [`decode_preview`]'s picture, ready to draw.
pub(crate) fn render_image(bgra: image::RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(bgra)]))
}

const THEMES_GUIDE: &str = "https://github.com/RafaelGoulartB/Heronite/blob/main/docs/extension/themes.md";

fn make_your_own() -> Stateful<Div> {
    crate::ui::dialog::make_your_own(
        "theme-make-your-own",
        tr!("Make your own theme"),
        THEMES_GUIDE,
        tr!("A theme is a folder with a theme.toml: colours first, then icons, fonts and layouts if you like. The guide shows how."),
    )
}

impl Render for ThemesDialog {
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
                let updates = self.service.read(cx).snapshot().updates.len();
                let community_label =
                    if updates > 0 { format!("{} ({updates})", tr!("Get more themes")) } else { tr!("Get more themes").to_string() };
                let switcher = {
                    let entity = cx.entity().downgrade();
                    tabs(
                        "themes-modal-tab",
                        &[(Tab::Installed, tr!("Installed").to_string()), (Tab::Community, community_label)],
                        tab,
                        move |next, _, cx| {
                            entity
                                .update(cx, |d, cx| {
                                    if next == Tab::Community {
                                        d.open_community(cx);
                                    } else {
                                        d.face = Face::Main(Tab::Installed);
                                        d.lists_open = false;
                                        cx.notify();
                                    }
                                })
                                .ok();
                        },
                    )
                };
                let body_h = crate::ui::dialog::addons_list_height(vh);
                let (content, footer): (AnyElement, Div) = match tab {
                    Tab::Installed => (self.render_installed(body_h, cx).into_any_element(), self.render_installed_footer(cx)),
                    Tab::Community => (self.render_gallery(body_h, cx).into_any_element(), self.render_gallery_footer(cx)),
                };
                let top = crate::ui::dialog::addons_top_row().child(switcher).child(div().flex_1()).child(make_your_own());
                let body = div().flex().flex_col().gap(px(14.)).child(top).child(crate::ui::dialog::addons_tab_area(vh, content));
                let main = dialog(
                    DialogProps {
                        id: "themes".into(),
                        title: tr!("Themes").into(),
                        width: crate::ui::dialog::ADDONS_DIALOG_WIDTH.min(vw * 0.96),
                        height: None,
                    },
                    body.into_any_element(),
                    Some(footer.into_any_element()),
                    on_close,
                );
                // A card's menu, over the dialog (the cards' scroll clips).
                let menu = (tab == Tab::Installed).then(|| self.render_card_menu(cx)).flatten();
                div().absolute().inset_0().child(main).children(menu).into_any_element()
            }
            Face::Repo => {
                let props = DialogProps {
                    id: "theme-repo".into(),
                    title: tr!("Install from a repository").into(),
                    width: 640f32.min(vw * 0.96),
                    height: None,
                };
                let entity = cx.entity().downgrade();
                dialog_scrolled_with_back(
                    props,
                    &self.scroll,
                    self.render_repo().into_any_element(),
                    Some(self.render_repo_footer(cx).into_any_element()),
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
            Face::Confirm(c) => {
                let back = c.return_to.is_some();
                let title = self.confirm_title();
                let body = self.render_confirm(cx);
                let footer = self.render_confirm_footer(cx);
                let props = DialogProps { id: "theme-install".into(), title: title.into(), width: 640f32.min(vw * 0.96), height: None };
                if back {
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
                } else {
                    crate::ui::dialog::dialog_scrolled(
                        props,
                        &self.scroll,
                        body.into_any_element(),
                        Some(footer.into_any_element()),
                        on_close,
                    )
                }
            }
        }
    }
}
