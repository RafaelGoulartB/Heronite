//! The Themes modal (opened from ☰ → Themes, the command palette, or a
//! dropped `.heronite-theme` file):
//!
//! - **Installed** (`installed.rs`): installed themes with their real preview
//!   pictures, live switching, active theme variant / options / recommended
//!   look, origin, a "⋯" menu on each card (Update, Open folder, Open
//!   repository, Remove), Install from a file…, From a repository… and Link
//!   folder… for theme development.
//! - **Get more themes** (`gallery.rs`): community gallery with search,
//!   filters, previews, detail pane, Install / Update / Apply, and Lists…
//!   (`lists_manager.rs`).
//! - **From a repository** (`repo.rs`): the address of a Git repository,
//!   whose theme is taken out and shown in the installer.
//! - **Installer** (`confirm.rs`): package inspection, trust badge, changes
//!   summary, and Cancel · Install only · Install and apply.
//!
//! The work runs off the UI thread (`actions.rs`); installing ends by
//! reading the lists again and, when asked, applying the theme, through
//! the theme service (`services::themes`).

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
use crate::icons::Icon;
use crate::services::themes::ThemeService;
use crate::theme;
use crate::ui::controls::tabs;
use crate::ui::dialog::{dialog, dialog_scrolled_with_back, DialogProps};
use crate::ui::fields::new_input;
use crate::ui::icon;

/// Which top-level tab of the Themes modal is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    /// Installed themes, active theme variant/options, recommended look, file/dev link.
    Installed,
    /// Community gallery, search, filters and lists.
    Community,
}

/// The filters above the gallery's entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Filter {
    All,
    Dark,
    Light,
    /// Themes that replace a layout of the app.
    Layouts,
    Updates,
}

/// Where the package being confirmed comes from.
enum Package {
    File(PathBuf),
    List {
        prepared: Arc<PreparedTheme>,
        origin: Origin,
    },
    /// A theme taken from a repository into the cache (`dir`).
    Repo {
        dir: PathBuf,
        address: RepoAddress,
    },
}

impl Package {
    /// Where its files are read from (`None`: a list's, in memory).
    fn path(&self) -> Option<&PathBuf> {
        match self {
            Self::File(path) | Self::Repo { dir: path, .. } => Some(path),
            Self::List { .. } => None,
        }
    }
}

/// What the installer shows beside [`ThemeInfo`], read from the package.
#[derive(Clone, Debug, Default)]
struct Extras {
    /// The icons it draws its own way.
    icons: usize,
    /// It brings a background picture.
    background: bool,
    /// Some of its colours are moved so text stays readable.
    contrast_adjusted: bool,
}

/// The installer's face.
struct Confirm {
    from: Package,
    /// Read (`None` while it is read, or when it could not be).
    info: Option<Box<ThemeInfo>>,
    extras: Extras,
    /// Its preview picture, decoded.
    preview: Option<Arc<RenderImage>>,
    /// Why it cannot be read or installed.
    error: Option<ThemeError>,
    /// Installing; `Some(true)`: and applying it after.
    installing: Option<bool>,
    /// Opened from one of the main tabs: the back arrow returns to it.
    return_to: Option<Tab>,
}

enum Face {
    Main(Tab),
    Confirm(Box<Confirm>),
    /// The address of a repository to take a theme from.
    Repo,
}

pub struct ThemesDialog {
    service: Entity<ThemeService>,
    face: Face,
    query: Entity<InputState>,
    filter: Filter,
    /// The id of the entry shown on the right.
    picked: Option<String>,
    /// The picked entry's large preview shows its light scheme.
    light_preview: bool,
    /// "Lists…" is open.
    lists_open: bool,
    list_input: Entity<InputState>,
    list_error: Option<String>,
    /// The entry whose package is being downloaded and checked.
    preparing: Option<String>,
    /// The last entry that could not be installed, and why.
    entry_error: Option<(String, ThemeError)>,
    /// The entries' previews, decoded, by [`gallery::preview_key`].
    previews: HashMap<String, Arc<RenderImage>>,
    /// The previews being fetched, and the ones that could not be.
    previews_loading: HashSet<String>,
    previews_failed: HashSet<String>,
    /// Installed themes' previews & resolved data for the Installed tab.
    installed_previews: HashMap<String, installed::InstalledPreview>,
    installed_loading: HashSet<String>,
    installed_failed: HashSet<String>,
    /// Decoded preview of the active linked dev folder, keyed by `sha256`.
    dev_preview: Option<(String, Option<Arc<RenderImage>>, Option<Arc<RenderImage>>)>,
    /// `sha256` of the linked dev preview currently decoding off the UI thread.
    dev_preview_loading: Option<String>,
    /// The broken installed theme whose Remove asks to be confirmed.
    confirm_remove: Option<String>,
    /// The installed theme whose "⋯" menu is open, and where it was clicked.
    card_menu: Option<(String, Point<Pixels>)>,
    /// The installed theme whose card asks to confirm its removal.
    card_remove: Option<String>,
    /// "From a repository…": its address, why the last one failed, and
    /// whether one is being downloaded.
    repo_input: Entity<InputState>,
    repo_error: Option<RepoError>,
    repo_fetching: bool,
    /// The lists are read from the network once what was read before shows.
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

    /// Every decoded preview the dialog holds.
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

    /// The id of the installed theme drawn now (`None`: the app's own look,
    /// or a theme folder being worked on).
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

/// The guide to making a theme, in the repository's docs.
const THEMES_GUIDE: &str = "https://github.com/RafaelGoulartB/Heronite/blob/main/docs/extension/themes.md";

/// "Make your own theme": a quiet link to the guide, next to the tabs.
fn make_your_own() -> Stateful<Div> {
    let ink = theme::text_dim();
    div()
        .id("theme-make-your-own")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(5.))
        .rounded(px(8.))
        .text_size(px(12.5))
        .text_color(ink)
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.05)).text_color(theme::text_primary()))
        .on_click(|_, _, _| crate::ui::open_external(THEMES_GUIDE))
        .child(icon(Icon::Edit, px(14.), ink))
        .child(tr!("Make your own theme"))
        .child(icon(Icon::OpenInNew, px(12.), ink))
        .tooltip(crate::ui::tooltip(tr!(
            "A theme is a folder with a theme.toml: colours first, then icons, fonts and layouts if you like. The guide shows how."
        )))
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
                let body_h = (vh * 0.62).clamp(340., 580.);
                let (content, footer): (AnyElement, Div) = match tab {
                    Tab::Installed => (self.render_installed(body_h, cx).into_any_element(), self.render_installed_footer(cx)),
                    Tab::Community => (self.render_gallery(body_h, cx).into_any_element(), self.render_gallery_footer(cx)),
                };
                let top = div().flex().items_center().gap(px(12.)).child(switcher).child(div().flex_1()).child(make_your_own());
                let body = div().flex().flex_col().gap(px(14.)).child(top).child(content);
                let main = dialog(
                    DialogProps { id: "themes".into(), title: tr!("Themes").into(), width: 1060f32.min(vw * 0.96), height: None },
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
