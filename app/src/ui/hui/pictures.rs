use std::collections::HashMap;
use std::sync::Arc;

use futures::StreamExt;
use gpui_kit::*;
use heronite_data::{AppPaths, Library};
use heronite_images::{ImageRef, Variant};

use super::image::{self, HuiImageSource};
use crate::images::{ArtChains, ImageStore};

/// Cover of a `GameGrid` card, logical px.
pub const GAME_COVER_W: f32 = 36.;
pub const GAME_COVER_H: f32 = 48.;

/// Maximum texture edges in physical pixels. Resizing within a step keeps the same texture.
const MAX_BACKGROUND_EDGE: u32 = 1280;
const BACKGROUND_EDGES: [u32; 5] = [256, 512, 768, 1024, MAX_BACKGROUND_EDGE];

pub struct HuiPictures {
    store: ImageStore,
    art: ArtChains,
    lib: Option<Arc<Library>>,
    /// `ext_id|src` resolved once (resolving an asset looks at the disk).
    resolved: HashMap<String, Option<Arc<Picture>>>,
}

struct Picture {
    id: String,
    source: HuiImageSource,
}

impl Picture {
    fn new(source: HuiImageSource) -> Option<Self> {
        let id = match &source {
            // Match the thumbnail cache's path, length and mtime. Recheck only on resolution,
            // so refreshing an unrelated extension doesn't discard a visible texture.
            HuiImageSource::File(path) => {
                let identity = heronite_images::thumbs::source_identity(&ImageRef::File(path.clone()))?;
                format!("hf:{identity}")
            }
            HuiImageSource::Url(url) => format!("hu:{url}"),
            HuiImageSource::GameArt(key) => format!("hg:{key}"),
            HuiImageSource::GameHero(key) => format!("hh:{key}"),
            HuiImageSource::None => return None,
        };
        Some(Self { id, source })
    }
}

struct PicturesGlobal(Entity<HuiPictures>);
impl Global for PicturesGlobal {}

/// A package update or --ext-dev reload can replace a file in place or supply a previously missing asset.
pub fn reload_assets(cx: &mut App) {
    let Some(pictures) = cx.try_global::<PicturesGlobal>().map(|g| g.0.clone()) else { return };
    pictures.update(cx, |p, cx| {
        p.invalidate_assets();
        cx.notify();
    });
}

/// The shared store, started on first use (`None` while extensions are not started: there is nothing to draw then).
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

/// The Collection hands over its library and cover chains (cheap: nothing is copied when they are the ones it handed last).
pub fn sync_library(lib: Option<&Arc<Library>>, art: &ArtChains, cx: &mut App) {
    let Some(p) = pictures(cx) else { return };
    let same = {
        let read = p.read(cx);
        read.art.same_as(art)
            && match (&read.lib, lib) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    };
    if !same {
        p.update(cx, |p, cx| {
            p.store.recheck_sources();
            p.art = art.clone();
            p.lib = lib.cloned();
            cx.notify();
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
        Self { store, art: ArtChains::default(), lib: None, resolved: HashMap::new() }
    }

    /// The title of the game `key`, when the library has it.
    pub fn game_title(&self, key: &str) -> Option<String> {
        self.lib.as_ref().and_then(|l| l.get(key)).map(|g| g.title.clone())
    }

    fn invalidate_assets(&mut self) {
        self.resolved.retain(|_, entry| entry.as_ref().is_some_and(|p| !matches!(p.source, HuiImageSource::File(_))));
    }

    fn resolve(&mut self, ext_id: &str, src: &str, cx: &App) -> Option<Arc<Picture>> {
        let cache_key = format!("{ext_id}|{src}");
        if let Some(source) = self.resolved.get(&cache_key) {
            return source.clone();
        }
        let source = Picture::new(image::resolve(ext_id, src, cx)).map(Arc::new);
        if self.resolved.len() >= 2048 {
            self.resolved.clear();
        }
        self.resolved.insert(cache_key, source.clone());
        source
    }

    /// Backgrounds keep the whole source so the final crop can follow the container as it resizes.
    fn texture(&mut self, picture: &Picture, w: u32, h: u32, variant: Variant) -> Option<Arc<RenderImage>> {
        let Picture { id, source } = picture;
        let art = &self.art;
        let chain = || match source {
            HuiImageSource::File(path) => vec![ImageRef::File(path.clone())],
            HuiImageSource::Url(url) => vec![ImageRef::Url(url.clone())],
            HuiImageSource::GameArt(key) => art.cover(key),
            HuiImageSource::GameHero(key) => {
                let mut chain = art.stage(key);
                for cover in art.cover(key) {
                    if !chain.contains(&cover) {
                        chain.push(cover);
                    }
                }
                chain
            }
            HuiImageSource::None => Vec::new(),
        };
        let kind = if variant == Variant::Cover { "cover" } else { "fit" };
        let key = |w, h| SharedString::from(format!("{id}:{kind}:{w}x{h}"));
        let target = key(w, h);
        let ready = self.store.get_or_request(&target, chain, w, h, variant, 100);
        if ready.is_some() || variant == Variant::Cover || self.store.is_failed(&target) {
            return ready;
        }
        // Keep the art visible across a resize, but never reuse an old cover after a library change.
        let source = self.store.source(&target)?;
        BACKGROUND_EDGES.into_iter().rev().filter(|&edge| edge != w).find_map(|edge| {
            let other = key(edge, edge);
            if self.store.source(&other) == Some(source) {
                self.store.loaded(&other)
            } else {
                None
            }
        })
    }
}

/// What a frame's pictures resolved to, keyed by [`key`]: built by the view before it draws, read by the (context free) node renderers.
#[derive(Default)]
pub struct FramePictures {
    ready: HashMap<String, ImageSource>,
    titles: HashMap<String, String>,
    backgrounds: Option<(Entity<HuiPictures>, SharedString)>,
}

impl FramePictures {
    pub fn picture(&self, src: &str, w: f32, h: f32) -> Option<ImageSource> {
        self.ready.get(&key(src, w, h)).cloned()
    }

    /// Defer the large texture to prepaint, when its size and visibility are known.
    pub(super) fn background(
        &self,
        src: &str,
    ) -> Option<impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> Option<Arc<RenderImage>> + use<>> {
        let (pictures, ext_id) = self.backgrounds.clone()?;
        let src = src.to_owned();
        Some(move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            if bounds.is_empty() || !window.content_mask().bounds.intersects(&bounds) {
                return None;
            }
            let edge = background_edge(bounds.size, window.scale_factor());
            pictures.update(cx, |p, cx| {
                let source = p.resolve(&ext_id, &src, cx)?;
                p.texture(&source, edge, edge, Variant::Fit { ink: None })
            })
        })
    }

    /// A game's title by key, when the library has it.
    pub fn title(&self, game_key: &str) -> Option<&str> {
        self.titles.get(game_key).map(String::as_str)
    }
}

/// Bound the texture and reuse it over a range of panel widths, including on HiDPI screens.
fn background_edge(size: Size<Pixels>, scale: f32) -> u32 {
    let longest = f32::from(size.width.max(size.height)) * scale;
    BACKGROUND_EDGES.into_iter().find(|&edge| edge as f32 >= longest).unwrap_or(MAX_BACKGROUND_EDGE)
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
    let mut has_background = false;
    walk(&mut |node| match node {
        HuiNode::Card { background_image: Some(image), .. } | HuiNode::Layout { background_image: Some(image), .. } => {
            has_background |= image.opacity > 0.;
        }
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
    let has_background = has_background && !crate::theme::high_contrast() && !crate::console::active();
    if wanted.is_empty() && !has_background {
        return out;
    }
    let Some(p) = pictures(cx) else { return out };
    if has_background {
        out.backgrounds = Some((p.clone(), ext_id.to_owned().into()));
    }
    let scale = window.scale_factor();
    let pixels = |v: f32| (v * scale).round().max(1.) as u32;
    p.update(cx, |p, cx| {
        p.store.drop_evicted(window);
        for (src, w, h) in wanted {
            let Some(source) = p.resolve(ext_id, &src, cx) else { continue };
            if let Some(tex) = p.texture(&source, pixels(w), pixels(h), Variant::Cover) {
                out.ready.insert(key(&src, w, h), ImageSource::Render(tex));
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use futures::{executor::block_on, StreamExt};
    use gpui_kit::{px, size};
    use heronite_data::{AppPaths, DataPaths};
    use heronite_images::Variant;

    use super::{background_edge, HuiImageSource, HuiPictures, ImageStore, Picture};

    #[test]
    fn resizing_reuses_art_and_only_changed_files_need_a_new_texture_after_reload() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let (store, mut rx) = ImageStore::new(paths.images_cache_dir(), &AppPaths::for_data(&paths));
        let mut pictures = HuiPictures { store, art: Default::default(), lib: None, resolved: Default::default() };
        let path = dir.path().join("sky.png");
        image::RgbaImage::new(80, 40).save(&path).unwrap();
        let resolve = || Picture::new(HuiImageSource::File(path.clone())).map(Arc::new);
        let src = resolve().unwrap();
        let fit = Variant::Fit { ink: None };
        let small = background_edge(size(px(200.), px(60.)), 1.);
        let large = background_edge(size(px(200.), px(60.)), 2.);
        assert_ne!(small, large);
        assert!(pictures.texture(&src, small, small, fit).is_none());
        pictures.store.on_loaded(block_on(rx.next()).unwrap());
        let first = pictures.texture(&src, small, small, fit).unwrap();
        assert!(Arc::ptr_eq(&first, &pictures.texture(&src, large, large, fit).unwrap()));
        pictures.store.on_loaded(block_on(rx.next()).unwrap());
        let second = pictures.texture(&src, large, large, fit).unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        pictures.resolved.insert("demo|ext-asset:sky.png".into(), Some(src));
        pictures.resolved.insert("demo|ext-asset:missing.png".into(), None);
        pictures.invalidate_assets();
        assert!(pictures.resolved.is_empty());
        assert!(Arc::ptr_eq(&second, &pictures.texture(&resolve().unwrap(), large, large, fit).unwrap()));
        image::RgbaImage::new(240, 60).save(&path).unwrap();
        let src = resolve().unwrap();
        assert!(pictures.texture(&src, large, large, fit).is_none());
        pictures.store.on_loaded(block_on(rx.next()).unwrap());
        assert!(!Arc::ptr_eq(&second, &pictures.texture(&src, large, large, fit).unwrap()));
        std::fs::remove_file(&path).unwrap();
        assert!(resolve().is_none());
    }
}
