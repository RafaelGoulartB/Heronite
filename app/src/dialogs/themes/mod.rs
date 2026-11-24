//! "Get more themes": the gallery of the desktop themes the lists offer,
//! and the installer every theme goes through before it is installed,
//! from a list or from a file. One dialog with two faces, as the metadata
//! sources' (`dialogs/extensions`):
//!
//! - The gallery (`gallery.rs`): a search field and filters (All, Dark,
//!   Light, Custom layout, and "Updates N"), the entries with their
//!   previews on the left, the picked one's panel on the right (a large
//!   preview, what it customizes, where it comes from, Install / Update /
//!   Apply). Its footer says which lists were read and when, and holds
//!   "Refresh", "Install from a file…", "Lists…" (the inline manager,
//!   `lists_manager.rs`) and Done.
//! - The installer (`confirm.rs`): what the package is and changes, where
//!   it comes from, and Cancel · Install only · Install and apply. Opened
//!   from the gallery it has a back arrow; opened for a file (Settings →
//!   Appearance's "Install from a file…", a file opened with the app) it
//!   stands alone, and a package that does not read shows why.
//!
//! The work runs off the UI thread (`actions.rs`); installing ends by
//! reading the lists again and, when asked, applying the theme, through
//! the theme service (`services::themes`).

mod actions;
mod confirm;
mod gallery;
mod lists_manager;
pub mod words;

pub(crate) use actions::package_path;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_themes::lists::Origin;
use heronite_themes::{PreparedTheme, ThemeError, ThemeInfo};

use super::DialogEvent;
use crate::services::themes::ThemeService;
use crate::ui::dialog::{dialog, dialog_scrolled_with_back, DialogProps};
use crate::ui::fields::new_input;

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
    List { prepared: Arc<PreparedTheme>, origin: Origin },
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
    /// Opened from the gallery: the back arrow returns to it.
    back: bool,
}

enum Face {
    Gallery,
    Confirm(Box<Confirm>),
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
    /// The lists are read from the network once what was read before shows.
    network_pending: bool,
    scroll: ScrollHandle,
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
        let list_input = new_input(window, cx, "", "https://");
        cx.subscribe_in(&list_input, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.add_list(window, cx);
            }
        })
        .detach();
        Self {
            service,
            face: Face::Gallery,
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
            network_pending: false,
            scroll: ScrollHandle::new(),
        }
    }

    /// The gallery: what was read before at once, then the lists from the
    /// network; `pick` shows that theme first.
    pub fn gallery(pick: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::build(window, cx);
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
        this.open_file(path, false, cx);
        this
    }

    /// Esc goes back to the gallery from the installer, and closes "Lists…".
    pub fn on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.face {
            Face::Confirm(c) if c.back && c.installing.is_none() => {
                self.face = Face::Gallery;
                cx.notify();
                true
            }
            Face::Gallery if self.lists_open => {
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

impl Render for ThemesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let area = crate::ui::content_size(window);
        let (vw, vh) = (f32::from(area.width), f32::from(area.height));
        let entity = cx.entity().downgrade();
        let on_close = move |_: &mut Window, cx: &mut App| {
            entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
        };
        match &self.face {
            Face::Gallery => {
                let body = self.render_gallery((vh * 0.64).clamp(340., 580.), cx);
                let footer = self.render_gallery_footer(cx);
                dialog(
                    DialogProps { id: "themes".into(), title: tr!("Get more themes").into(), width: 1060f32.min(vw * 0.96), height: None },
                    body.into_any_element(),
                    Some(footer.into_any_element()),
                    on_close,
                )
            }
            Face::Confirm(c) => {
                let back = c.back;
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
