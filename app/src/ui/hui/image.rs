//! Where a HUI `Image` (and an `ExternalGrid` item's picture) comes from,
//! shared by the desktop and console renderers. The sources a frame may name
//! are checked by `heronite_ext::hui` (`https://`, `game-art:`,
//! `ext-asset:`); this only resolves them, never reads a file or the network.

use std::path::PathBuf;

use gpui_kit::App;

/// A HUI picture's source, resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HuiImageSource {
    /// A file of the extension's own package (`ext-asset:<name>`, under its
    /// `assets/`), checked to be there.
    File(PathBuf),
    /// A public picture (`https://...`): loaded through the app's image
    /// pipeline, never fetched by the render path itself.
    Url(String),
    /// A game's cover (`game-art:<game key>`).
    GameArt(String),
    /// Nothing that can be shown (an unknown extension, a missing asset).
    None,
}

/// Resolves `src` of extension `ext_id`'s frame.
pub fn resolve(ext_id: &str, src: &str, cx: &App) -> HuiImageSource {
    let src = src.trim();
    if let Some(name) = src.strip_prefix("ext-asset:") {
        let Some(service) = crate::services::extensions::extensions_started(cx) else { return HuiImageSource::None };
        let Some(manager) = service.read(cx).manager().cloned() else { return HuiImageSource::None };
        if !heronite_package::id::valid_id(ext_id) {
            return HuiImageSource::None;
        }
        let dir = manager.store().packages_dir().join(ext_id);
        return heronite_ext::asset_path(&dir, name).map_or(HuiImageSource::None, HuiImageSource::File);
    }
    if let Some(key) = src.strip_prefix("game-art:") {
        let key = key.trim();
        return if key.is_empty() { HuiImageSource::None } else { HuiImageSource::GameArt(key.to_owned()) };
    }
    if heronite_package::id::https_url(src) {
        return HuiImageSource::Url(src.to_owned());
    }
    HuiImageSource::None
}
