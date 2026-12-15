use std::sync::Arc;

use image::RgbaImage;

/// The icon, 256 px.
pub(crate) const PNG: &[u8] = include_bytes!("../../assets/app-icon/graphite.png");

fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    image::load_from_memory(bytes).ok().map(|img| img.to_rgba8())
}

/// The window's icon on X11.
pub fn x11_window_icon() -> Option<Arc<RgbaImage>> {
    decode(PNG).map(Arc::new)
}
