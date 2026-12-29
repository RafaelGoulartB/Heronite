use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{AppPaths, DataPaths};
use heronite_i18n::tr;
use heronite_images::{ImageRef, Variant};
use heronite_metadata::picture_size::resolution_label;
use heronite_metadata::{MetadataService, WebImage};

use super::DialogCtx;
use crate::icons::Icon;
use crate::images::ImageStore;
use crate::ui::icon;

pub struct DialogImages {
    store: ImageStore,
    scale: f32,
}

impl DialogImages {
    pub fn new(ctx: &DialogCtx, cx: &mut Context<Self>) -> Self {
        Self::for_paths(&ctx.data_paths, &ctx.app, cx)
    }

    /// [`DialogImages::new`] for a dialog that opens without a library.
    pub fn for_paths(data_paths: &DataPaths, app: &AppPaths, cx: &mut Context<Self>) -> Self {
        let (store, mut rx) = ImageStore::new(data_paths.images_cache_dir(), app);
        cx.spawn(async move |this, cx| {
            while let Some(first) = rx.next().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let alive = this
                    .update(cx, |this, cx| {
                        for item in batch {
                            this.store.on_loaded(item);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
        // The dialog closed: its textures leave the GPU atlas with it.
        cx.on_release(|this, cx| {
            for img in this.store.drain_all() {
                cx.drop_image(img, None);
            }
        })
        .detach();
        Self { store, scale: 1. }
    }

    /// Call from `render` (needs the window for the scale and GPU cleanup).
    pub fn frame(&mut self, window: &mut Window) {
        self.scale = window.scale_factor();
        self.store.drop_evicted(window);
    }

    /// Texture of `chain` fitted to `w`×`h` logical px (loaded on demand).
    pub fn get(&mut self, id: &str, chain: Vec<ImageRef>, w: f32, h: f32) -> Option<ImageSource> {
        self.request(id, chain, w, h, Variant::Cover)
    }

    /// A cover with separate textures for the two fit choices.
    pub fn get_cover(&mut self, id: &str, chain: Vec<ImageRef>, w: f32, h: f32, whole: bool) -> Option<ImageSource> {
        let (variant, suffix) = crate::collection::whole_cover::variant(whole);
        self.request(&format!("{id}{suffix}"), chain, w, h, variant)
    }

    /// Texture of a logo of `chain` inside `w`×`h` logical px, whole and
    /// transparent around it (draw it with [`logo_picture`]).
    pub fn get_logo(&mut self, id: &str, chain: Vec<ImageRef>, w: f32, h: f32) -> Option<ImageSource> {
        self.request(id, chain, w, h, Variant::Fit { ink: None })
    }

    /// Texture of `chain` whole inside `w`×`h` logical px, its shape kept
    /// (draw it with [`whole_picture`]).
    pub fn get_whole(&mut self, id: &str, chain: Vec<ImageRef>, w: f32, h: f32) -> Option<ImageSource> {
        self.request(id, chain, w, h, Variant::Fit { ink: None })
    }

    /// The texture `id` of that size could not be loaded.
    pub fn failed(&self, id: &str, w: f32, h: f32) -> bool {
        self.store.is_failed(&self.key(id, w, h).0)
    }

    fn key(&self, id: &str, w: f32, h: f32) -> (SharedString, u32, u32) {
        let (pw, ph) = ((w * self.scale).round().max(1.) as u32, (h * self.scale).round().max(1.) as u32);
        (format!("{id}:{pw}x{ph}").into(), pw, ph)
    }

    fn request(&mut self, id: &str, chain: Vec<ImageRef>, w: f32, h: f32, variant: Variant) -> Option<ImageSource> {
        let (key, pw, ph) = self.key(id, w, h);
        self.store.get_or_request(&key, || chain, pw, ph, variant, 100).map(ImageSource::Render)
    }
}

/// Chain for a stored image URL (`http(s)`, `localart://`, `file:`, path).
pub fn chain_for_url(data_paths: &DataPaths, screenshots: Option<&std::path::Path>, url: &str) -> Vec<ImageRef> {
    if url.is_empty() {
        return Vec::new();
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        return vec![ImageRef::Url(url.to_string())];
    }
    let path = if url.starts_with("localart:") {
        data_paths.resolve_localart(url, screenshots)
    } else if let Some(rest) = url.strip_prefix("file://") {
        Some(std::path::PathBuf::from(heronite_data::paths::percent_decode(rest)))
    } else if let Some(rest) = url.strip_prefix("file:") {
        Some(std::path::PathBuf::from(heronite_data::paths::percent_decode(rest)))
    } else if url.starts_with('/') || std::path::Path::new(url).is_absolute() {
        Some(std::path::PathBuf::from(url))
    } else {
        None
    };
    path.filter(|p| p.exists()).map(|p| vec![ImageRef::File(p)]).unwrap_or_default()
}

pub fn loading_line(spin: &'static str, label: &'static str, colour: impl Into<Hsla>, text: Pixels) -> Div {
    let colour = colour.into();
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(9.6))
        .text_size(text)
        .text_color(colour)
        .child(icon(Icon::FaSpinner, px(16.), colour).with_animation(
            spin,
            Animation::new(Duration::from_secs(1)).repeat().with_max_fps(30.),
            |s, t| s.with_transformation(Transformation::rotate(percentage(t))),
        ))
        .child(label)
}

/// Asks for a picture's file; `failed` hears why no file dialog could open.
pub fn ask_picture<T: 'static>(
    cx: &mut Context<T>,
    failed: fn(&mut T, String),
    picked: impl FnOnce(&mut T, String, &mut Context<T>) + 'static,
) {
    let rx =
        cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr!("Select").into()) });
    cx.spawn(async move |this, cx| {
        let paths = match rx.await {
            Ok(Ok(Some(paths))) => paths,
            // No file dialog could open: said, or the button seems dead.
            Ok(Err(e)) => {
                log::warn!("file dialog: {e:#}");
                this.update(cx, |this, cx| {
                    failed(this, format!("{e:#}"));
                    cx.notify();
                })
                .ok();
                return;
            }
            _ => return,
        };
        let Some(path) = paths.into_iter().next() else { return };
        this.update(cx, |this, cx| picked(this, path.to_string_lossy().into_owned(), cx)).ok();
    })
    .detach();
}

/// `<img>` filling its box with the texture (cover crop), or a placeholder.
pub fn picture(src: Option<ImageSource>) -> Div {
    framed(src, ObjectFit::Cover)
}

/// `<img>` whole inside its box (a texture of [`DialogImages::get_whole`]),
/// on the placeholder where their shapes differ, or a placeholder: a picture
/// found, whose sides are judged before it is picked.
pub fn whole_picture(src: Option<ImageSource>) -> Div {
    framed(src, ObjectFit::Contain)
}

fn framed(src: Option<ImageSource>, fit: ObjectFit) -> Div {
    let d = div().relative().overflow_hidden().bg(crate::theme::recess_a(0.28));
    match src {
        Some(src) => d.child(img(src).absolute().inset_0().size_full().object_fit(fit)),
        None => d,
    }
}

/// A logo whole inside its box, on console mode's background (where it
/// shows): most logos are light, made for dark art.
pub fn logo_picture(src: Option<ImageSource>) -> Div {
    let d = div().relative().flex().overflow_hidden().bg(crate::theme::console_bg()).p(px(10.));
    match src {
        Some(src) => d.child(div().relative().size_full().child(img(src).absolute().inset_0().size_full().object_fit(ObjectFit::Contain))),
        None => d,
    }
}

/// What a game shows for each of its pictures, with `art` (its pictures set
/// by hand, maybe changed since the library was read) in place of the ones
/// the library holds: each chain is the picture set by hand, then what the
/// game shows without it. Checks local files: build it on a change, not
/// per frame.
#[derive(Clone, Default)]
pub struct GameChains {
    pub tall: Vec<ImageRef>,
    pub stage: Vec<ImageRef>,
    /// The game's own square and wide covers (empty: none).
    pub square: Vec<ImageRef>,
    pub wide: Vec<ImageRef>,
    /// The game's logo (empty: none).
    pub logo: Vec<ImageRef>,
}

impl GameChains {
    pub fn of(ctx: &DialogCtx, game: &heronite_data::CollectionGame, art: &heronite_data::models::CollectionGameArt) -> Self {
        use heronite_data::art as data_art;
        use heronite_data::cover_family::CoverFamily;
        use heronite_metadata::ArtKind;
        let shots = ctx.lib.settings.screenshots_folder();
        let art_ctx = heronite_data::ArtContext::new(&ctx.data_paths, shots);
        let url_chain = |a: Option<&heronite_data::models::CollectionGameArt>, kind: ArtKind| {
            a.and_then(|a| kind.of_art(a)).map(|u| chain_for_url(&ctx.data_paths, shots, u)).unwrap_or_default()
        };
        let chain = |kind: ArtKind, defaults: Vec<heronite_data::ImageRef>| {
            let old = url_chain(game.art.as_deref(), kind);
            let mut out = url_chain(Some(art), kind);
            for r in crate::images::to_chain(&defaults) {
                if !old.contains(&r) && !out.contains(&r) {
                    out.push(r);
                }
            }
            out
        };
        let home = dirs::home_dir();
        let logo = {
            let mut out = url_chain(Some(art), ArtKind::Logo);
            let sources = heronite_data::console_art::default_logo_sources(&ctx.data_paths, shots, home.as_deref(), game);
            for r in crate::images::logo_chain(&sources) {
                if !out.contains(&r) {
                    out.push(r);
                }
            }
            out
        };
        Self {
            tall: chain(ArtKind::Cover, data_art::card_cover(&art_ctx, game)),
            stage: chain(ArtKind::Hero, data_art::stage_art(&art_ctx, game)),
            square: chain(ArtKind::CoverSquare, data_art::family_art(&art_ctx, game, CoverFamily::Square)),
            wide: chain(ArtKind::CoverWide, data_art::family_art(&art_ctx, game, CoverFamily::Wide)),
            logo,
        }
    }

    pub fn family(&self, family: heronite_data::cover_family::CoverFamily) -> (Vec<ImageRef>, heronite_data::art::CoverOrigin) {
        use heronite_data::cover_family::CoverFamily;
        let own = match family {
            CoverFamily::Tall => &[][..],
            CoverFamily::Square => &self.square,
            CoverFamily::Wide => &self.wide,
        };
        heronite_data::art::pick_family(family, own, &self.stage, &self.tall)
    }
}

/// The sizes of the pictures a dialog lists, for the captions under them.
/// A source says the size of most of its pictures; the others are read from
/// the picture's own first bytes (`MetadataService::picture_sizes`, off the
/// UI thread). The texture of a thumbnail is no help: it is made to fit its
/// box, whatever the picture measures.
pub struct PictureSizes {
    service: Arc<MetadataService>,
    known: HashMap<String, Option<(u32, u32)>>,
    asked: HashSet<String>,
}

impl PictureSizes {
    pub fn new(service: Arc<MetadataService>) -> Self {
        Self { service, known: HashMap::new(), asked: HashSet::new() }
    }

    pub fn read(&self, url: &str) -> Option<(u32, u32)> {
        self.known.get(url).copied().flatten()
    }

    /// The caption of a found picture: the size its source gave, else the
    /// one read; `None` while neither is known.
    pub fn caption(&self, image: &WebImage) -> Option<String> {
        resolution_label(image.width, image.height).or_else(|| self.read(&image.image_url).and_then(|(w, h)| resolution_label(w, h)))
    }

    /// The caption of a picture of the game (a web address, `localart://`, a
    /// file) once read.
    pub fn caption_of(&self, url: &str) -> Option<String> {
        self.read(url).and_then(|(w, h)| resolution_label(w, h))
    }

    /// Drops what was read of local pictures: a save writes a new one under
    /// the same name.
    pub fn forget_local(&mut self) {
        let web = |u: &String| u.starts_with("http://") || u.starts_with("https://");
        self.known.retain(|u, _| web(u));
        self.asked.retain(web);
    }

    /// Reads the sizes of `urls` not asked yet; each is asked once.
    pub fn ask(&mut self, urls: impl IntoIterator<Item = String>, cx: &mut Context<Self>) {
        let urls: Vec<String> = urls.into_iter().filter(|u| !u.is_empty() && self.asked.insert(u.clone())).collect();
        if urls.is_empty() {
            return;
        }
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let sizes = cx.background_spawn(async move { service.picture_sizes(&urls) }).await;
            this.update(cx, |this, cx| {
                this.known.extend(sizes);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// The address `chain` starts with, as `PictureSizes` asks for it.
pub fn first_address(chain: &[ImageRef]) -> Option<String> {
    match chain.first()? {
        ImageRef::Url(u) => Some(u.clone()),
        ImageRef::File(p) => Some(p.to_string_lossy().into_owned()),
        _ => None,
    }
}
