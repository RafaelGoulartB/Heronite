//! The pictures of HUI frames (an `Image`, an `ExternalGrid` item, a
//! `GameGrid` cover): one texture store for every surface, so a picture is
//! decoded once and the render path never reads a file or the network, it
//! only asks (`get`) and draws what is ready.
//!
//! A game's cover comes from the Collection's chains, which the Collection
//! hands over each frame ([`sync_library`]): the pointer check makes that free
//! when nothing changed.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt;
use gpui_kit::*;
use heronite_data::{AppPaths, Library};
use heronite_images::{ImageRef, Variant};

use super::image::{self, HuiImageSource};
use crate::images::ImageStore;

/// Cover of a `GameGrid` card, logical px.
pub const GAME_COVER_W: f32 = 36.;
pub const GAME_COVER_H: f32 = 48.;

/// See the module.
pub struct HuiPictures {
    store: ImageStore,
    scale: f32,
    chains: Rc<HashMap<SharedString, Vec<ImageRef>>>,
    lib: Option<Arc<Library>>,
    /// `ext_id|src` resolved once (resolving an asset looks at the disk).
    resolved: HashMap<String, HuiImageSource>,
}

struct PicturesGlobal(Entity<HuiPictures>);
impl Global for PicturesGlobal {}

/// The shared store, started on first use (`None` while extensions are not
/// started: there is nothing to draw then).
pub fn pictures(cx: &mut App) -> Option<Entity<HuiPictures>> {
    if let Some(g) = cx.try_global::<PicturesGlobal>() {
        return Some(g.0.clone());
    }
    let service = crate::services::extensions::extensions_started(cx)?;
    let data_paths = service.read(cx).data_paths().clone();
    let app = AppPaths::for_data(&data_paths);
    let entity = cx.new(|cx| HuiPictures::new(&data_paths, &app, cx));
    cx.set_global(PicturesGlobal(entity.clone()));
    Some(entity)
}

/// The Collection hands over its library and cover chains (cheap: nothing
/// is copied when they are the ones it handed last).
pub fn sync_library(lib: Option<&Arc<Library>>, chains: &Rc<HashMap<SharedString, Vec<ImageRef>>>, cx: &mut App) {
    let Some(p) = pictures(cx) else { return };
    let same = {
        let read = p.read(cx);
        Rc::ptr_eq(&read.chains, chains)
            && match (&read.lib, lib) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    };
    if !same {
        p.update(cx, |p, _| {
            p.chains = chains.clone();
            p.lib = lib.cloned();
        });
    }
}

impl HuiPictures {
    fn new(data_paths: &heronite_data::DataPaths, app: &AppPaths, cx: &mut Context<Self>) -> Self {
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
        Self { store, scale: 1., chains: Rc::default(), lib: None, resolved: HashMap::new() }
    }

    /// Call from a view's `render` (needs the window for the scale and for
    /// freeing the textures that left).
    pub fn frame(&mut self, window: &mut Window) {
        self.scale = window.scale_factor();
        self.store.drop_evicted(window);
    }

    /// The title of the game `key`, when the library has it.
    pub fn game_title(&self, key: &str) -> Option<String> {
        self.lib.as_ref().and_then(|l| l.get(key)).map(|g| g.title.clone())
    }

    /// The texture of `source` fitted to `w`x`h` logical px: `None` while it
    /// loads, when it failed, or when there is nothing to draw.
    pub fn get(&mut self, source: &HuiImageSource, w: f32, h: f32) -> Option<ImageSource> {
        let (pw, ph) = ((w * self.scale).round().max(1.) as u32, (h * self.scale).round().max(1.) as u32);
        let (id, chain): (String, Box<dyn FnOnce() -> Vec<ImageRef>>) = match source {
            HuiImageSource::File(path) => (
                format!("hf:{}", path.display()),
                Box::new({
                    let path = path.clone();
                    move || vec![ImageRef::File(path)]
                }),
            ),
            HuiImageSource::Url(url) => (
                format!("hu:{url}"),
                Box::new({
                    let url = url.clone();
                    move || vec![ImageRef::Url(url)]
                }),
            ),
            HuiImageSource::GameArt(key) => {
                let chain = self.chains.get(key.as_str()).cloned().unwrap_or_default();
                (format!("hg:{key}"), Box::new(move || chain))
            }
            HuiImageSource::None => return None,
        };
        let id: SharedString = format!("{id}:{pw}x{ph}").into();
        self.store.get_or_request(&id, chain, pw, ph, Variant::Cover, 100).map(ImageSource::Render)
    }
}

/// What a frame's pictures resolved to, keyed by [`key`]: built by the view
/// before it draws, read by the (context free) node renderers.
#[derive(Default)]
pub struct FramePictures {
    ready: HashMap<String, ImageSource>,
    titles: HashMap<String, String>,
}

impl FramePictures {
    pub fn picture(&self, src: &str, w: f32, h: f32) -> Option<ImageSource> {
        self.ready.get(&key(src, w, h)).cloned()
    }

    /// A game's title by key, when the library has it.
    pub fn title(&self, game_key: &str) -> Option<&str> {
        self.titles.get(game_key).map(String::as_str)
    }
}

/// The map key of a picture `src` drawn `w`x`h`.
pub fn key(src: &str, w: f32, h: f32) -> String {
    format!("{src}@{}x{}", w.round() as i32, h.round() as i32)
}

/// Asks for every picture the frame `nodes` draw and returns what is ready.
pub fn collect(
    ext_id: &str,
    walk: impl FnOnce(&mut dyn FnMut(&heronite_ext::hui::HuiNode)),
    window: &mut Window,
    cx: &mut App,
) -> FramePictures {
    use heronite_ext::hui::HuiNode;
    let mut wanted: Vec<(String, f32, f32)> = Vec::new();
    let mut games: Vec<String> = Vec::new();
    walk(&mut |node| match node {
        HuiNode::Image { src, size, .. } => {
            let h = super::render::size_image_px(*size);
            wanted.push((src.clone(), h * 1.4, h));
        }
        HuiNode::ExternalGrid { items, .. } => {
            for it in items {
                if let Some(src) = &it.image {
                    wanted.push((src.clone(), EXTERNAL_COVER_W, EXTERNAL_COVER_H));
                }
            }
        }
        HuiNode::GameGrid { game_keys, .. } => {
            for k in game_keys {
                wanted.push((format!("game-art:{k}"), GAME_COVER_W, GAME_COVER_H));
                games.push(k.clone());
            }
        }
        _ => {}
    });
    let mut out = FramePictures::default();
    if wanted.is_empty() {
        return out;
    }
    let Some(p) = pictures(cx) else { return out };
    let mut resolved: Vec<(String, f32, f32, HuiImageSource)> = Vec::with_capacity(wanted.len());
    for (src, w, h) in wanted {
        let cache_key = format!("{ext_id}|{src}");
        let known = p.read(cx).resolved.get(&cache_key).cloned();
        let source = match known {
            Some(s) => s,
            None => {
                let r = image::resolve(ext_id, &src, cx);
                p.update(cx, |p, _| {
                    if p.resolved.len() > 2048 {
                        p.resolved.clear();
                    }
                    p.resolved.insert(cache_key, r.clone());
                });
                r
            }
        };
        resolved.push((src, w, h, source));
    }
    p.update(cx, |p, _| {
        p.frame(window);
        for (src, w, h, source) in resolved {
            if let Some(tex) = p.get(&source, w, h) {
                out.ready.insert(key(&src, w, h), tex);
            }
        }
        for k in games {
            if let Some(t) = p.game_title(&k) {
                out.titles.insert(k, t);
            }
        }
    });
    out
}

/// `ExternalGrid` item picture, logical px.
pub const EXTERNAL_COVER_W: f32 = 170.;
pub const EXTERNAL_COVER_H: f32 = 100.;
