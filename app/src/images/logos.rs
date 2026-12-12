//! Foreground logo identities shared by the desktop and console renderers.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use gpui_kit::SharedString;
use heronite_data::console_art::LogoSource;
use heronite_images::ImageRef;

/// File Steam keeps a game's logo in, inside its library cache folder.
const STEAM_LOGO_FILE: &str = "logo.png";

/// The loader's chain of a game's logo sources. Steam's cache folders are
/// searched by the loader's worker (its folders are hashed), never here.
pub(crate) fn logo_chain(sources: &[LogoSource]) -> Vec<ImageRef> {
    sources
        .iter()
        .map(|s| match s {
            LogoSource::Url(u) => heronite_images::ImageRef::Url(u.clone()),
            LogoSource::File(p) => heronite_images::ImageRef::File(p.clone()),
            LogoSource::SteamCache(dir) => heronite_images::ImageRef::Find { dir: dir.clone(), name: STEAM_LOGO_FILE.into() },
        })
        .collect()
}

/// Identifies a resolved source chain even after its per-game cache entry is evicted.
/// Fingerprint once when registering a chain. No files are opened here.
#[derive(Clone)]
pub(crate) struct LogoSources {
    pub(crate) chain: Arc<[ImageRef]>,
    fingerprint: u64,
}

impl LogoSources {
    pub(crate) fn new(sources: &[LogoSource]) -> Self {
        let chain: Arc<[ImageRef]> = logo_chain(sources).into();
        let mut hasher = DefaultHasher::new();
        chain.hash(&mut hasher);
        Self { chain, fingerprint: hasher.finish() }
    }

    pub(crate) fn texture_id(&self, key: &SharedString, pw: u32, ph: u32, ink: Option<[u8; 3]>) -> SharedString {
        let f = self.fingerprint;
        match ink {
            Some([r, g, b]) => format!("l:{key}:{f:016x}:{pw}x{ph}:ink{r:02x}{g:02x}{b:02x}").into(),
            None => format!("l:{key}:{f:016x}:{pw}x{ph}").into(),
        }
    }
}
