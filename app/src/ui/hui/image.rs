use std::path::PathBuf;

use gpui_kit::App;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HuiImageSource {
    /// A file of the extension's own package (`ext-asset:<name>`, under its `assets/`), checked to be there.
    File(PathBuf),
    /// A public picture (`https://...`): loaded through the app's image pipeline, never fetched by the render path itself.
    Url(String),
    /// A game's cover (`game-art:<game key>`).
    GameArt(String),
    /// A game's panoramic artwork (`game-hero:<game key>`).
    GameHero(String),
    /// Nothing that can be shown (an unknown extension, a missing asset).
    None,
}

/// Resolves `src` of extension `ext_id`'s frame.
pub fn resolve(ext_id: &str, src: &str, cx: &App) -> HuiImageSource {
    let src = src.trim();
    if src.starts_with("ext-asset:") {
        let Some(service) = crate::services::extensions::extensions_started(cx) else { return HuiImageSource::None };
        let Some(manager) = service.read(cx).manager().cloned() else { return HuiImageSource::None };
        // The active package may be a --ext-dev folder shadowing an installed copy.
        return manager.media_path(ext_id, src).map_or(HuiImageSource::None, HuiImageSource::File);
    }
    if let Some(key) = src.strip_prefix("game-art:") {
        let key = key.trim();
        return if key.is_empty() { HuiImageSource::None } else { HuiImageSource::GameArt(key.to_owned()) };
    }
    if let Some(key) = src.strip_prefix("game-hero:") {
        let key = key.trim();
        return if key.is_empty() { HuiImageSource::None } else { HuiImageSource::GameHero(key.to_owned()) };
    }
    if heronite_package::id::https_url(src) {
        return HuiImageSource::Url(heronite_images::public::marked(src));
    }
    HuiImageSource::None
}
