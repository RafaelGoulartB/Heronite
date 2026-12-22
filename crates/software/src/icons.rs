//! The icons of programs, kept as PNG files in the app's cache
//! (`software-icons/<id>.png`), and the covers made from them for the tools
//! listed in the Collection.

use std::path::{Path, PathBuf};

use heronite_data::software::Launch;
use heronite_data::AppPaths;
use image::{Rgba, RgbaImage};

/// Pixels a side: sharp as a cover's picture, and small on disk.
const SIZE: u32 = 256;
const COVER: (u32, u32) = (600, 800);
const COVER_ICON: u32 = 288;

pub fn dir(app: &AppPaths) -> PathBuf {
    app.cache.join("software-icons")
}

/// The icon of the program `id`, made when it is missing. `named`: the icon
/// its menu entry names (Linux), when known. `None` when it has none.
/// Blocking.
pub fn ensure(dir: &Path, id: &str, launch: &Launch, named: Option<&str>) -> Option<PathBuf> {
    let file = dir.join(format!("{id}.png"));
    if file.is_file() {
        return Some(file);
    }
    let icon = source::draw(launch, named)?;
    save(&file, &icon).then_some(file)
}

/// A cover with the icon of the program `id` in the middle, made when it is
/// missing and the icon is there.
pub fn ensure_cover(dir: &Path, id: &str) -> Option<PathBuf> {
    let file = dir.join(format!("{id}-cover.png"));
    if file.is_file() {
        return Some(file);
    }
    let icon = image::open(dir.join(format!("{id}.png"))).ok()?.into_rgba8();
    save(&file, &cover(&icon)).then_some(file)
}

/// Drops what was made for `id`: its program changed, or it is gone.
pub fn forget(dir: &Path, id: &str) {
    for name in [format!("{id}.png"), format!("{id}-cover.png")] {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

fn save(file: &Path, picture: &RgbaImage) -> bool {
    let write = || -> anyhow::Result<()> {
        let mut png = Vec::new();
        picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
        std::fs::create_dir_all(file.parent().unwrap_or(file))?;
        heronite_data::temps::write_atomic(file, &png, None)?;
        Ok(())
    };
    let written = write();
    if let Err(e) = &written {
        log::warn!("software icons: {}: {e:#}", file.display());
    }
    written.is_ok()
}

/// The colour the icon is mostly made of: its strong colours count more than
/// its greys, and what is nearly black or white does not count.
fn main_colour(icon: &RgbaImage) -> [f32; 3] {
    let (mut sum, mut total) = ([0f32; 3], 0f32);
    for p in icon.pixels().filter(|p| p[3] > 128) {
        let (max, min) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
        let weight = f32::from(max - min) + if (24..=232).contains(&max) { 4. } else { 0. };
        for (s, c) in sum.iter_mut().zip(p.0) {
            *s += f32::from(c) * weight;
        }
        total += weight;
    }
    if total < 1. {
        return [70., 78., 96.];
    }
    sum.map(|s| s / total)
}

fn cover(icon: &RgbaImage) -> RgbaImage {
    let colour = main_colour(icon);
    // Dark enough for a light icon and for text over the art, whatever the colour.
    let light = colour.iter().fold(1f32, |a, b| a.max(*b));
    let tone = |level: f32| colour.map(|c| c / light * level);
    let (top, bottom) = (tone(104.), tone(34.));
    let (w, h) = COVER;
    let mut out = RgbaImage::from_fn(w, h, |_, y| {
        let t = y as f32 / h as f32;
        let mix = |i: usize| (top[i] + (bottom[i] - top[i]) * t).round() as u8;
        Rgba([mix(0), mix(1), mix(2), 255])
    });
    let icon = fit(icon, COVER_ICON);
    let (x, y) = ((w - icon.width()) / 2, (h - icon.height()) / 2);
    image::imageops::overlay(&mut out, &icon, i64::from(x), i64::from(y));
    out
}

/// `icon` in a square of `side`, enlarged at most to 3 times its size.
fn fit(icon: &RgbaImage, side: u32) -> RgbaImage {
    let large = icon.width().max(icon.height()).max(1);
    let scale = (side as f32 / large as f32).min(3.);
    let size = |v: u32| ((v as f32 * scale).round() as u32).max(1);
    image::imageops::resize(icon, size(icon.width()), size(icon.height()), image::imageops::FilterType::Lanczos3)
}

#[cfg(windows)]
mod source {
    use super::*;
    use heronite_platform::apps_folder;

    pub(super) fn draw(launch: &Launch, _named: Option<&str>) -> Option<RgbaImage> {
        let app = launch.app_id.as_ref().map(|id| format!("{}\\{id}", apps_folder::FOLDER));
        let file = |f: &str| Some(f.trim().to_string()).filter(|f| Path::new(f).is_file());
        // The shortcut first: it may name an icon of its own.
        [app, launch.entry.as_deref().and_then(file), file(&launch.target)].into_iter().flatten().find_map(|item| {
            let picture = apps_folder::picture(&item, SIZE as i32)?;
            RgbaImage::from_raw(picture.width, picture.height, picture.rgba)
        })
    }
}

#[cfg(not(windows))]
mod source {
    use super::*;
    use heronite_platform::desktop_entry;

    pub(super) fn draw(launch: &Launch, named: Option<&str>) -> Option<RgbaImage> {
        let entry = || {
            let target = launch.target.as_str();
            let file = launch.entry.as_deref().or_else(|| target.ends_with(".desktop").then_some(target))?;
            desktop_entry::read(Path::new(file)).map(|e| e.icon)
        };
        let icon = named.map(str::to_owned).or_else(entry).filter(|i| !i.is_empty())?;
        let (_, bytes) = desktop_entry::read_first(&icon_files(&icon, &desktop_entry::share_dirs()))?;
        decode(&bytes)
    }
}

/// Where the icon a menu entry names can be, best first: its own path, or a
/// name in the `hicolor` theme every program installs to.
#[cfg_attr(windows, allow(dead_code, reason = "Linux's; tested everywhere"))]
fn icon_files(icon: &str, shares: &[PathBuf]) -> Vec<PathBuf> {
    if icon.starts_with('/') {
        return vec![PathBuf::from(icon)];
    }
    let name = icon.strip_suffix(".png").or_else(|| icon.strip_suffix(".svg")).unwrap_or(icon);
    let mut out = Vec::new();
    for size in ["scalable", "256x256", "512x512", "192x192", "128x128", "96x96", "64x64", "48x48", "32x32"] {
        let ext = if size == "scalable" { "svg" } else { "png" };
        out.extend(shares.iter().map(|s| s.join(format!("icons/hicolor/{size}/apps/{name}.{ext}"))));
    }
    out.extend(shares.iter().flat_map(|s| ["png", "svg"].map(|e| s.join(format!("pixmaps/{name}.{e}")))));
    // The desktops' own programs, in the desktops' own themes.
    for theme in ["breeze/apps/64", "breeze/apps/48", "Papirus/64x64/apps", "Adwaita/scalable/apps"] {
        out.extend(shares.iter().map(|s| s.join(format!("icons/{theme}/{name}.svg"))));
    }
    out
}

/// The picture in `bytes`: PNG, JPEG or SVG.
#[cfg_attr(windows, allow(dead_code, reason = "Linux's; tested everywhere"))]
fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    if let Ok(picture) = image::load_from_memory(bytes) {
        let picture = picture.into_rgba8();
        return Some(if picture.width().max(picture.height()) > SIZE { fit(&picture, SIZE) } else { picture });
    }
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?;
    let mut map = tiny_skia::Pixmap::new(SIZE, SIZE)?;
    let side = SIZE as f32;
    let (w, h) = (tree.size().width(), tree.size().height());
    let scale = side / w.max(h);
    let place = tiny_skia::Transform::from_scale(scale, scale).post_translate((side - w * scale) / 2., (side - h * scale) / 2.);
    resvg::render(&tree, place, &mut map.as_mut());
    let straight = map.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    RgbaImage::from_raw(SIZE, SIZE, straight.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_svg_and_a_png_become_pixels_and_other_files_do_not() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="5"><rect width="10" height="5" fill="#ff0000"/></svg>"##;
        let icon = decode(svg).unwrap();
        assert_eq!((icon.width(), icon.height()), (SIZE, SIZE));
        assert_eq!(icon.get_pixel(128, 128), &Rgba([255, 0, 0, 255]));
        assert_eq!(icon.get_pixel(128, 4)[3], 0, "above the picture");
        let mut png = Vec::new();
        let large = RgbaImage::from_pixel(700, 700, Rgba([1, 2, 3, 255]));
        large.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert_eq!(decode(&png).unwrap().width(), SIZE);
        assert!(decode(b"/* XPM */").is_none());
    }

    #[test]
    fn a_cover_holds_the_icon_over_a_dark_shade_of_its_colour() {
        let icon = RgbaImage::from_pixel(256, 256, Rgba([240, 240, 60, 255]));
        let made = cover(&icon);
        assert_eq!(made.dimensions(), COVER);
        assert_eq!(made.get_pixel(300, 400), &Rgba([240, 240, 60, 255]));
        let corner = made.get_pixel(0, 0);
        assert!(corner[0] <= 104 && corner[0] > corner[2], "{corner:?}");
        let white = cover(&RgbaImage::from_pixel(8, 8, Rgba([255; 4])));
        assert!(white.get_pixel(0, 0)[0] <= 104, "a white icon is not on white");
    }

    #[test]
    fn a_named_icon_is_looked_for_in_every_share_large_ones_first() {
        let files = icon_files("obs.png", &[PathBuf::from("/a"), PathBuf::from("/b")]);
        let text: Vec<String> = files.iter().map(|f| f.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(text[0], "/a/icons/hicolor/scalable/apps/obs.svg");
        assert_eq!(text[3], "/b/icons/hicolor/256x256/apps/obs.png");
        assert!(text.contains(&"/b/pixmaps/obs.png".to_string()));
        assert_eq!(icon_files("/snap/x/meta/gui/icon.png", &[PathBuf::from("/a")]), [PathBuf::from("/snap/x/meta/gui/icon.png")]);
    }

    #[test]
    fn a_made_icon_is_used_again_until_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("software_1.png");
        assert!(ensure(dir.path(), "software_1", &Launch::default(), None).is_none());
        assert!(ensure_cover(dir.path(), "software_1").is_none());
        assert!(save(&file, &RgbaImage::from_pixel(4, 4, Rgba([9, 9, 200, 255]))));
        assert_eq!(ensure(dir.path(), "software_1", &Launch::default(), None), Some(file.clone()));
        let cover = ensure_cover(dir.path(), "software_1").unwrap();
        forget(dir.path(), "software_1");
        assert!(!file.exists() && !cover.exists());
    }
}
