//! A theme's package: its folder, or a zip of it (`.heronite-theme`, or
//! `.zip`; the files at the top or in one folder at the top). Only the files
//! a theme may have are read, each within its size:
//!
//! ```text
//! theme.toml            the manifest (required)
//! README.md, LICENSE    text (LICENSE.md, LICENSE.txt too)
//! preview.webp          the gallery's picture, and preview-light.webp
//! layouts/<target>.xml  shell, focus, card, drawer
//! icons/<name>.svg      icons the manifest names
//! images/<name>.<ext>   pictures (webp, png, jpg, jpeg)
//! fonts/<name>.<ext>    fonts (ttf, otf), at most four
//! ```
//!
//! Everything is checked when it is read ([`crate::validate`], the layout
//! parser): a package that reads is one the app can draw.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use heronite_data::appearance::{hex, Palette};
use heronite_package::archive::{self, ZipLimits};
use heronite_package::id::{check_text, content_digest, is_windows_reserved, sha256_hex, valid_id};

use crate::layout::{parse_layout, LayoutTarget, LayoutTree};
use crate::manifest::{asset_path, ThemeManifest, IMAGE_EXTENSIONS, MAX_AUTHOR, MAX_FONT_FILES, MAX_NAME};
use crate::validate::{self, MAX_FONT_BYTES, MAX_IMAGE_BYTES, MAX_PREVIEW_BYTES, MAX_SVG_BYTES};
use crate::ThemeError;

pub const MANIFEST: &str = "theme.toml";
pub const README: &str = "README.md";
pub const LICENSES: [&str; 3] = ["LICENSE", "LICENSE.md", "LICENSE.txt"];
pub const PREVIEW: &str = "preview.webp";
pub const PREVIEW_LIGHT: &str = "preview-light.webp";
/// What the app keeps beside an installed theme's files.
pub const RECORD: &str = "install.json";
/// The extension of a theme's package.
pub const SUFFIX: &str = ".heronite-theme";

/// The largest text file (manifest, readme, licence).
pub const MAX_TEXT: u64 = 64 * 1024;
/// The largest package zip.
pub const MAX_ARCHIVE: u64 = 16 * 1024 * 1024;
/// The most a package's files may be together.
pub const MAX_TOTAL: u64 = 24 * 1024 * 1024;
/// The most files a package may have.
pub const MAX_FILES: usize = 128;

const ZIP_LIMITS: ZipLimits =
    ZipLimits { max_archive_bytes: MAX_ARCHIVE, max_uncompressed_bytes: MAX_TOTAL, max_entries: MAX_FILES, max_compression_ratio: 200 };

/// The largest a file at `rel` may be; `None` for a file a theme may not
/// have.
pub fn cap(rel: &str) -> Option<u64> {
    Some(match rel {
        MANIFEST | README => MAX_TEXT,
        n if LICENSES.contains(&n) => MAX_TEXT,
        PREVIEW | PREVIEW_LIGHT => MAX_PREVIEW_BYTES,
        n if LayoutTarget::of_path(n).is_some() => crate::layout::MAX_LAYOUT_BYTES as u64,
        n if asset_path(n, "icons/", &["svg"]) => MAX_SVG_BYTES,
        n if asset_path(n, "images/", IMAGE_EXTENSIONS) => MAX_IMAGE_BYTES,
        n if asset_path(n, "fonts/", &["ttf", "otf"]) => MAX_FONT_BYTES,
        _ => return None,
    })
}

/// A theme's package, read and checked.
#[derive(Clone, Debug)]
pub struct ThemePackage {
    pub manifest: ThemeManifest,
    /// `theme.toml` as written.
    pub manifest_text: String,
    /// Every file (`/`-separated paths), by path.
    pub files: Vec<(String, Vec<u8>)>,
    pub layouts: BTreeMap<LayoutTarget, LayoutTree>,
    /// Icon name → its SVG.
    pub icons: BTreeMap<String, Vec<u8>>,
    /// Font file (`fonts/...`) → its bytes.
    pub fonts: BTreeMap<String, Vec<u8>>,
    pub preview: Option<Vec<u8>>,
    pub preview_light: Option<Vec<u8>>,
    /// The SHA-256 (hex) of the zip as given, or for a folder of its files
    /// ([`heronite_package::id::content_digest`]).
    pub sha256: String,
    /// What was left out or is worth the author's attention (unknown keys
    /// and attributes, low contrast, files nothing uses).
    pub warnings: Vec<String>,
}

impl ThemePackage {
    /// The bytes of the file at `rel`.
    pub fn file(&self, rel: &str) -> Option<&[u8]> {
        self.files.iter().find(|(n, _)| n == rel).map(|(_, b)| b.as_slice())
    }

    pub fn readme(&self) -> Option<&str> {
        self.file(README).and_then(|b| std::str::from_utf8(b).ok())
    }

    pub fn license_text(&self) -> Option<&str> {
        LICENSES.iter().find_map(|n| self.file(n)).and_then(|b| std::str::from_utf8(b).ok())
    }

    pub fn id(&self) -> &str {
        &self.manifest.id
    }
}

/// Reads the package at `path`: a folder, or a zip (`.heronite-theme`,
/// `.zip`).
pub fn read(path: &Path) -> Result<ThemePackage, ThemeError> {
    let meta = std::fs::metadata(path).map_err(|e| ThemeError::NotAPackage(format!("{}: {e}", path.display())))?;
    if meta.is_dir() {
        let files = read_folder(path, &[])?;
        let digest = content_digest(&files);
        return assemble(files, digest);
    }
    if meta.len() > MAX_ARCHIVE {
        return Err(ThemeError::TooLarge(format!("the package is larger than {MAX_ARCHIVE} bytes")));
    }
    let bytes = std::fs::read(path).map_err(|e| ThemeError::NotAPackage(format!("{}: {e}", path.display())))?;
    read_zip(&bytes)
}

/// Reads an installed theme's folder (its files, [`RECORD`] left out).
pub fn read_installed(dir: &Path) -> Result<ThemePackage, ThemeError> {
    let files = read_folder(dir, &[RECORD])?;
    let digest = content_digest(&files);
    assemble(files, digest)
}

/// Reads a package from the bytes of its zip.
pub fn read_zip(bytes: &[u8]) -> Result<ThemePackage, ThemeError> {
    if bytes.len() as u64 > MAX_ARCHIVE {
        return Err(ThemeError::TooLarge(format!("the package is larger than {MAX_ARCHIVE} bytes")));
    }
    let digest = sha256_hex(bytes);
    let files = archive::read_zip_entries(bytes, ZIP_LIMITS, cap)?;
    assemble(files, digest)
}

/// The folders a package may have.
const FOLDERS: [&str; 4] = ["layouts", "icons", "images", "fonts"];

/// The files of a theme's folder: hidden files (version control, editors)
/// and `skip` (at the top) left out, no links, nothing a theme may not have.
fn read_folder(dir: &Path, skip: &[&str]) -> Result<Vec<(String, Vec<u8>)>, ThemeError> {
    read_folder_as(dir, skip, &FOLDERS, &cap)
}

/// [`read_folder`] for a package of another kind: the folders it may have
/// and the largest each file may be (`None`: a file it may not have).
pub(crate) fn read_folder_as(
    dir: &Path,
    skip: &[&str],
    folders: &[&str],
    cap: &dyn Fn(&str) -> Option<u64>,
) -> Result<Vec<(String, Vec<u8>)>, ThemeError> {
    let mut files = Vec::new();
    let mut total = 0u64;
    walk(dir, "", skip, folders, cap, &mut files, &mut total)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

fn walk(
    dir: &Path,
    prefix: &str,
    skip: &[&str],
    folders: &[&str],
    cap: &dyn Fn(&str) -> Option<u64>,
    files: &mut Vec<(String, Vec<u8>)>,
    total: &mut u64,
) -> Result<(), ThemeError> {
    let not_package = |e: std::io::Error| ThemeError::NotAPackage(format!("{}: {e}", dir.display()));
    for entry in std::fs::read_dir(dir).map_err(not_package)? {
        let entry = entry.map_err(not_package)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || (prefix.is_empty() && skip.contains(&name.as_str())) {
            continue;
        }
        let rel = format!("{prefix}{name}");
        if is_windows_reserved(&name) {
            return Err(ThemeError::UnsafePath(format!("{rel} (a name Windows cannot hold)")));
        }
        let kind = entry.file_type().map_err(not_package)?;
        if kind.is_symlink() {
            return Err(ThemeError::UnexpectedFile(format!("{rel} (a link)")));
        }
        if kind.is_dir() {
            if !prefix.is_empty() || !folders.contains(&name.as_str()) {
                return Err(ThemeError::UnexpectedFile(format!("{rel}/ (a theme's folders are {})", folders.join(", "))));
            }
            walk(&entry.path(), &format!("{rel}/"), skip, folders, cap, files, total)?;
            continue;
        }
        if !kind.is_file() {
            return Err(ThemeError::UnexpectedFile(rel));
        }
        let max = cap(&rel).ok_or_else(|| ThemeError::UnexpectedFile(rel.clone()))?;
        if files.len() >= MAX_FILES {
            return Err(ThemeError::UnexpectedFile(format!("more than {MAX_FILES} files")));
        }
        let file = std::fs::File::open(entry.path()).map_err(|e| ThemeError::NotAPackage(format!("{rel}: {e}")))?;
        let bytes = archive::read_capped(file, max, &rel)?;
        *total += bytes.len() as u64;
        if *total > MAX_TOTAL {
            return Err(ThemeError::TooLarge(format!("the theme's files are more than {MAX_TOTAL} bytes")));
        }
        files.push((rel, bytes));
    }
    Ok(())
}

fn utf8(name: &str, bytes: &[u8]) -> Result<String, ThemeError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| ThemeError::NotAPackage(format!("{name} is not UTF-8 text")))
}

/// Reads and checks a package's files.
pub fn assemble(mut files: Vec<(String, Vec<u8>)>, sha256: String) -> Result<ThemePackage, ThemeError> {
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let get = |rel: &str| files.iter().find(|(n, _)| n == rel).map(|(_, b)| b.as_slice());
    let manifest_text = utf8(MANIFEST, get(MANIFEST).ok_or_else(|| ThemeError::MissingFile(MANIFEST.into()))?)?;
    let (manifest, mut warnings) = ThemeManifest::parse_with_warnings(&manifest_text)?;
    for name in std::iter::once(README).chain(LICENSES) {
        if let Some(b) = get(name) {
            utf8(name, b)?;
        }
    }

    let option_ids: Vec<&str> = manifest.options.iter().map(|o| o.id()).collect();
    let mut layouts = BTreeMap::new();
    for (rel, bytes) in files.iter().filter(|(n, _)| n.starts_with("layouts/")) {
        let target = LayoutTarget::of_path(rel).ok_or_else(|| ThemeError::UnexpectedFile(rel.clone()))?;
        let text = utf8(rel, bytes)?;
        let (tree, layout_warnings) = parse_layout(target, &text, &option_ids).map_err(|e| ThemeError::Layout(format!("{rel}: {e}")))?;
        warnings.extend(layout_warnings.into_iter().map(|w| format!("{rel}: {w}")));
        for image in tree.theme_images() {
            if get(image).is_none() {
                return Err(ThemeError::MissingFile(format!("{image}, which {rel} shows")));
            }
        }
        layouts.insert(target, tree);
    }

    for (rel, bytes) in files.iter().filter(|(n, _)| n.starts_with("icons/")) {
        validate::validate_svg(bytes, rel)?;
    }
    let mut icons = BTreeMap::new();
    for (name, rel) in &manifest.icons {
        let bytes = get(rel).ok_or_else(|| ThemeError::MissingFile(format!("{rel}, the icon {name}")))?;
        icons.insert(name.clone(), bytes.to_vec());
    }
    for (rel, bytes) in files.iter().filter(|(n, _)| n.starts_with("images/")) {
        validate::validate_image(bytes, rel)?;
    }
    for (key, rel) in [("image", &manifest.background.image), ("home", &manifest.background.home)] {
        if let Some(rel) = rel {
            if get(rel).is_none() {
                return Err(ThemeError::MissingFile(format!("{rel}, background.{key}")));
            }
        }
    }

    let font_files: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).filter(|n| n.starts_with("fonts/")).collect();
    if font_files.len() > MAX_FONT_FILES {
        return Err(ThemeError::UnexpectedFile(format!("{} font files; a theme may have {MAX_FONT_FILES}", font_files.len())));
    }
    let mut fonts = BTreeMap::new();
    for (_, spec) in manifest.fonts.specs() {
        for rel in &spec.files {
            let bytes = get(rel).ok_or_else(|| ThemeError::MissingFile(format!("{rel}, a font of {}", spec.family)))?;
            validate::validate_font(bytes, &spec.family, rel)?;
            fonts.insert(rel.clone(), bytes.to_vec());
        }
    }
    for rel in font_files.iter().filter(|f| !fonts.contains_key(**f)) {
        warnings.push(format!("{rel} is not one of [fonts] and is not used"));
    }
    let referenced_images: Vec<&str> = layouts
        .values()
        .flat_map(|t| t.theme_images())
        .chain(manifest.background.image.as_deref())
        .chain(manifest.background.home.as_deref())
        .collect();
    for (rel, _) in files.iter().filter(|(n, _)| n.starts_with("images/")) {
        if !referenced_images.contains(&rel.as_str()) {
            warnings.push(format!("{rel} is not used by the background or a layout"));
        }
    }

    let preview = get(PREVIEW).map(|b| validate::validate_preview(b, PREVIEW).map(|_| b.to_vec())).transpose()?;
    let preview_light = get(PREVIEW_LIGHT).map(|b| validate::validate_preview(b, PREVIEW_LIGHT).map(|_| b.to_vec())).transpose()?;
    if preview.is_none() {
        warnings.push(format!("{PREVIEW} is missing: a list shows none"));
    }
    if preview_light.is_some() && !manifest.has_scheme(crate::manifest::BaseScheme::Light) {
        warnings.push(format!("{PREVIEW_LIGHT} for a theme without a light scheme"));
    }
    warnings.extend(validate::check_manifest_contrast(&manifest).iter().map(ToString::to_string));

    Ok(ThemePackage { manifest, manifest_text, files, layouts, icons, fonts, preview, preview_light, sha256, warnings })
}

fn stored(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    [".webp", ".png", ".jpg", ".jpeg"].iter().any(|e| lower.ends_with(e))
}

/// `files` as a zip that is byte for byte the same every time: sorted paths,
/// a fixed date (1980-01-01) and mode (0644), pictures stored (they are
/// compressed already) and the rest deflated.
pub fn deterministic_zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, ThemeError> {
    let mut sorted: Vec<&(String, Vec<u8>)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let io = |e: zip::result::ZipError| ThemeError::Io(e.to_string());
    for (name, bytes) in sorted {
        let (method, level) =
            if stored(name) { (zip::CompressionMethod::Stored, None) } else { (zip::CompressionMethod::Deflated, Some(9)) };
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(method)
            .compression_level(level)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644);
        w.start_file(name.as_str(), options).map_err(io)?;
        w.write_all(bytes)?;
    }
    Ok(w.finish().map_err(io)?.into_inner())
}

/// Checks the theme in `dir` (as [`read`] does) and writes it as a package
/// to `out_zip` (see [`deterministic_zip`]). Returns the package's SHA-256.
pub fn pack_folder(dir: &Path, out_zip: &Path) -> Result<String, ThemeError> {
    if !dir.is_dir() {
        return Err(ThemeError::NotAPackage(format!("{} is not a folder", dir.display())));
    }
    let pkg = read(dir)?;
    let bytes = deterministic_zip(&pkg.files)?;
    // What was written reads back: the zip is checked as any package is.
    read_zip(&bytes)?;
    if let Some(parent) = out_zip.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    heronite_data::temps::write_atomic(out_zip, &bytes, None)?;
    Ok(sha256_hex(&bytes))
}

/// A starter card layout: the cover, its badges, title and caption.
const STARTER_CARD: &str = r#"<!-- A cover card. Move, restyle or remove what you like: see the widgets
     a card may place (card.*) in the theme documentation. -->
<col bg="$lift" border="1" border-color="$ink/10" radius="$tile" clip="true" shadow="sm" gap="0">
  <stack clip="true">
    <widget id="card.cover" />
    <row top="6" left="6" gap="4">
      <widget id="card.store_badges" />
    </row>
    <row top="6" right="6" gap="6" align="center">
      <widget id="card.copies_badge" />
      <widget id="card.favourite_star" />
    </row>
    <col left="0" right="0" bottom="0">
      <widget id="card.play_overlay" />
    </col>
    <col left="0" right="0" bottom="0">
      <widget id="card.install_progress" />
    </col>
  </stack>
  <col px="8" py="6" gap="2">
    <widget id="card.title" />
    <widget id="card.caption" />
  </col>
</col>
"#;

fn palette_toml(scheme: &str, p: &Palette) -> String {
    format!(
        "[palette.{scheme}]\npage = \"{}\"\npanel = \"{}\"\nlift = \"{}\"\ntext = \"{}\"\nmuted = \"{}\"\naccent = \"{}\"\n",
        hex(p.page),
        hex(p.panel),
        hex(p.lift),
        hex(p.text),
        hex(p.muted),
        hex(p.accent)
    )
}

fn toml_string(s: &str) -> String {
    toml::Value::String(s.to_owned()).to_string()
}

/// A 960x600 preview in `p`'s colours: the page, a header, a panel and
/// cards with an accent bar.
fn starter_preview(p: &Palette) -> Result<Vec<u8>, ThemeError> {
    let (w, h) = (960u32, 600u32);
    let px = |(r, g, b): (u8, u8, u8)| image::Rgb([r, g, b]);
    let mut img = image::RgbImage::from_pixel(w, h, px(p.page));
    let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, c| {
        for y in y0..y1.min(h) {
            for x in x0..x1.min(w) {
                img.put_pixel(x, y, c);
            }
        }
    };
    fill(0, 0, w, 56, px(p.panel));
    fill(24, 18, 180, 38, px(p.text));
    fill(0, 56, 300, h, px(p.panel));
    for i in 0..5 {
        fill(24, 88 + i * 56, 276, 128 + i * 56, px(p.lift));
    }
    for i in 0..4 {
        let x = 328 + i * 154;
        fill(x, 88, x + 134, 288, px(p.lift));
        fill(x, 268, x + 134, 288, px(p.accent));
        fill(x + 10, 300, x + 110, 312, px(p.muted));
    }
    fill(328, 360, 520, 400, px(p.accent));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::WebP)
        .map_err(|e| ThemeError::Io(format!("the preview: {e}")))?;
    Ok(out)
}

/// Writes a starter theme into `dir` (which must be missing or empty): a
/// `theme.toml` with a dark and a light palette (`palette`'s on its side,
/// the app's own on the other), a card layout, a preview, a README and an
/// MIT licence, ready to edit, then to [`pack_folder`]. The theme is read
/// back as [`read`] reads it.
pub fn scaffold_new(dir: &Path, id: &str, name: &str, author: &str, palette: Option<Palette>) -> Result<(), ThemeError> {
    if !valid_id(id) {
        return Err(ThemeError::Manifest(format!(
            "id \"{id}\" is not valid (2 to 40 lowercase letters and digits, single dashes between)"
        )));
    }
    let name = name.trim();
    let author = author.trim();
    check_text("name", name, MAX_NAME, false).map_err(ThemeError::Manifest)?;
    check_text("author", author, MAX_AUTHOR, false).map_err(ThemeError::Manifest)?;
    if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
        return Err(ThemeError::Io(format!("{} is not empty", dir.display())));
    }
    let (base, dark, light) = match palette {
        Some(p) if p.light => ("light", Palette::DARK, Palette { light: true, ..p }),
        Some(p) => ("dark", Palette { light: false, ..p }, Palette::LIGHT),
        None => ("dark", Palette::DARK, Palette::LIGHT),
    };
    let other = if base == "dark" { "light" } else { "dark" };
    let manifest = format!(
        "# {name}: a Heronite desktop theme. Every key is described in the theme\n\
         # documentation; colours are #rrggbb (tokens may add alpha: #rrggbbaa).\n\
         id = {id}\nname = {name_q}\nversion = \"0.1.0\"\napi = {api}\nkind = \"desktop\"\nauthor = {author_q}\nlicense = \"MIT\"\n\
         description = {desc}\ntags = []\nbase = \"{base}\"\nschemes = [\"{base}\", \"{other}\"]\n\n{dark}\n{light}\n\
         [glass]\nborder_alpha = 0.12\nhighlight_alpha = 0.08\nshadow_alpha = 0.5\n\n[geometry]\nradius_scale = 1.0\n\n\
         [look]\ncover_corners = \"soft\"\ndensity = \"comfortable\"\ncover_hover = \"lift\"\ncover_label = \"auto\"\n\n\
         # [tokens]\n# \"play.fill\" = \"#ff2e97\"\n\n\
         # [[variants]]\n# id = \"alt\"\n# name = \"Alternative\"\n# [variants.palette.dark]\n# accent = \"#88c0d0\"\n\n\
         # [[options]]\n# id = \"compact\"\n# label = \"Compact cards\"\n# type = \"switch\"\n# default = false\n",
        id = toml_string(id),
        name_q = toml_string(name),
        api = crate::manifest::API_VERSION,
        author_q = toml_string(author),
        desc = toml_string(&format!("{name}, a desktop theme for Heronite.")),
        dark = palette_toml("dark", &dark),
        light = palette_toml("light", &light),
    );
    let year = chrono::Utc::now().format("%Y");
    let license = format!(
        "MIT License\n\nCopyright (c) {year} {author}\n\n\
         Permission is hereby granted, free of charge, to any person obtaining a copy\n\
         of this software and associated documentation files (the \"Software\"), to deal\n\
         in the Software without restriction, including without limitation the rights\n\
         to use, copy, modify, merge, publish, distribute, sublicense, and/or sell\n\
         copies of the Software, and to permit persons to whom the Software is\n\
         furnished to do so, subject to the following conditions:\n\n\
         The above copyright notice and this permission notice shall be included in all\n\
         copies or substantial portions of the Software.\n\n\
         THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR\n\
         IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,\n\
         FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE\n\
         AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER\n\
         LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,\n\
         OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE\n\
         SOFTWARE.\n"
    );
    let readme = format!(
        "# {name}\n\nA desktop theme for Heronite by {author}.\n\n\
         Edit `theme.toml` and `layouts/card.xml`, then install the folder from\n\
         the menu (\u{2630}) → Themes, or pack it into a `.heronite-theme`.\n"
    );
    let preview = starter_preview(if base == "light" { &light } else { &dark })?;
    let files: Vec<(&str, Vec<u8>)> = vec![
        (MANIFEST, manifest.into_bytes()),
        (README, readme.into_bytes()),
        ("LICENSE", license.into_bytes()),
        ("layouts/card.xml", STARTER_CARD.as_bytes().to_vec()),
        (PREVIEW, preview),
    ];
    let created = !dir.exists();
    let written = (|| -> Result<(), ThemeError> {
        std::fs::create_dir_all(dir.join("layouts"))?;
        for (rel, bytes) in &files {
            std::fs::write(dir.join(rel), bytes)?;
        }
        read(dir).map(|_| ())
    })();
    if written.is_err() {
        if created {
            let _ = std::fs::remove_dir_all(dir);
        } else {
            for (rel, _) in &files {
                let _ = std::fs::remove_file(dir.join(rel));
            }
            let _ = std::fs::remove_dir(dir.join("layouts"));
        }
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::tests::{png, tiny_font, webp};

    fn minimal() -> Vec<(String, Vec<u8>)> {
        vec![(MANIFEST.to_owned(), crate::manifest::tests::MINIMAL.as_bytes().to_vec())]
    }

    fn with(mut files: Vec<(String, Vec<u8>)>, rel: &str, bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        files.retain(|(n, _)| n != rel);
        files.push((rel.to_owned(), bytes.to_vec()));
        files
    }

    fn manifest_plus(extra: &str) -> Vec<u8> {
        format!("{}\n{extra}", crate::manifest::tests::MINIMAL).into_bytes()
    }

    #[test]
    fn a_folder_and_its_zip_read_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let theme = dir.path().join("nord");
        std::fs::create_dir_all(theme.join("layouts")).unwrap();
        std::fs::create_dir_all(theme.join(".git")).unwrap();
        std::fs::write(theme.join(MANIFEST), crate::manifest::tests::MINIMAL).unwrap();
        std::fs::write(theme.join("layouts/card.xml"), STARTER_CARD).unwrap();
        std::fs::write(theme.join(".git/HEAD"), "x").unwrap();
        std::fs::write(theme.join(PREVIEW), webp(96, 60)).unwrap();
        let folder = read(&theme).unwrap();
        assert_eq!(folder.files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["layouts/card.xml", PREVIEW, MANIFEST]);
        assert!(folder.layouts.contains_key(&LayoutTarget::Card));
        let out = dir.path().join("out/nord.heronite-theme");
        let sha = pack_folder(&theme, &out).unwrap();
        let zipped = read(&out).unwrap();
        assert_eq!(zipped.sha256, sha);
        assert_eq!(zipped.files, folder.files);
        assert_eq!(zipped.manifest, folder.manifest);
        // The same folder packs to the same bytes.
        let again = dir.path().join("again.zip");
        assert_eq!(pack_folder(&theme, &again).unwrap(), sha);
        assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&again).unwrap());
        // A link, another folder or another file refuses the folder.
        std::fs::write(theme.join("evil.so"), "x").unwrap();
        assert!(matches!(read(&theme), Err(ThemeError::UnexpectedFile(m)) if m == "evil.so"));
        std::fs::remove_file(theme.join("evil.so")).unwrap();
        std::fs::create_dir_all(theme.join("scripts")).unwrap();
        assert!(matches!(read(&theme), Err(ThemeError::UnexpectedFile(_))));
        std::fs::remove_dir(theme.join("scripts")).unwrap();
        std::fs::create_dir_all(theme.join("icons/deeper")).unwrap();
        assert!(matches!(read(&theme), Err(ThemeError::UnexpectedFile(_))));
        std::fs::remove_dir_all(theme.join("icons")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/passwd", theme.join("README.md")).unwrap();
            assert!(matches!(read(&theme), Err(ThemeError::UnexpectedFile(m)) if m.contains("link")));
        }
    }

    #[test]
    fn zip_safety() {
        let zip_of = |entries: &[(&str, &[u8])]| {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (name, bytes) in entries {
                w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                w.write_all(bytes).unwrap();
            }
            w.finish().unwrap().into_inner()
        };
        let toml = crate::manifest::tests::MINIMAL.as_bytes();
        assert!(
            read_zip(&zip_of(&[("nord/theme.toml", toml), ("nord/layouts/card.xml", STARTER_CARD.as_bytes())])).is_ok(),
            "one folder at the top"
        );
        for evil in ["../theme.toml", "/etc/x", "layouts/../../x.xml", "C:/x"] {
            assert!(matches!(read_zip(&zip_of(&[("theme.toml", toml), (evil, b"x")])), Err(ThemeError::UnsafePath(_))), "{evil}");
        }
        assert!(matches!(read_zip(&zip_of(&[("theme.toml", toml), ("lib.so", b"x")])), Err(ThemeError::UnexpectedFile(_))));
        assert!(matches!(read_zip(&zip_of(&[("theme.toml", toml), ("layouts/other.xml", b"<col/>")])), Err(ThemeError::UnexpectedFile(_))));
        assert!(matches!(read_zip(&zip_of(&[("theme.toml", toml), ("THEME.TOML", toml)])), Err(ThemeError::UnexpectedFile(_))));
        // A bomb: a layout that unpacks far past its cap.
        let bomb = vec![b' '; 8 * 1024 * 1024];
        assert!(matches!(read_zip(&zip_of(&[("theme.toml", toml), ("layouts/card.xml", &bomb)])), Err(ThemeError::TooLarge(_))));
        assert!(matches!(read_zip(&zip_of(&[("README.md", b"x")])), Err(ThemeError::MissingFile(_))));
        assert!(matches!(read_zip(b"not a zip"), Err(ThemeError::NotAPackage(_))));
    }

    #[test]
    fn what_a_theme_names_must_be_there_and_valid() {
        let icons = manifest_plus("[icons]\nplay_arrow = \"icons/play.svg\"\n");
        assert!(
            matches!(assemble(with(minimal(), MANIFEST, &icons), "x".into()), Err(ThemeError::MissingFile(m)) if m.contains("icons/play.svg"))
        );
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M7 4L20 12L7 20Z"/></svg>"#;
        let pkg = assemble(with(with(minimal(), MANIFEST, &icons), "icons/play.svg", svg), "x".into()).unwrap();
        assert_eq!(pkg.icons["play_arrow"], svg);
        let bad_svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><text>x</text></svg>"#;
        assert!(
            matches!(assemble(with(minimal(), "icons/other.svg", bad_svg), "x".into()), Err(ThemeError::Asset(_))),
            "every icon is checked"
        );

        let bg = manifest_plus("[background]\nimage = \"images/bg.png\"\n");
        assert!(matches!(assemble(with(minimal(), MANIFEST, &bg), "x".into()), Err(ThemeError::MissingFile(_))));
        let pkg = assemble(with(with(minimal(), MANIFEST, &bg), "images/bg.png", &png(32, 16)), "x".into()).unwrap();
        assert!(pkg.warnings.iter().all(|w| !w.contains("images/bg.png")), "{:?}", pkg.warnings);
        let unused = assemble(with(minimal(), "images/x.png", &png(8, 8)), "x".into()).unwrap();
        assert!(unused.warnings.iter().any(|w| w.contains("images/x.png is not used")));
        assert!(matches!(assemble(with(minimal(), "images/x.png", b"GIF89a"), "x".into()), Err(ThemeError::Asset(_))));

        let layout = br#"<col><image source="theme:images/missing.webp"/></col>"#;
        assert!(matches!(assemble(with(minimal(), "layouts/card.xml", layout), "x".into()), Err(ThemeError::MissingFile(_))));
        let bad_layout = br#"<col><widget id="game.play_button"/></col>"#;
        let e = assemble(with(minimal(), "layouts/card.xml", bad_layout), "x".into()).unwrap_err();
        assert!(matches!(&e, ThemeError::Layout(m) if m.starts_with("layouts/card.xml: <widget> at line 1")), "{e}");

        let fonts = manifest_plus("[fonts.ui]\nfamily = \"Atkinson\"\nfile = \"fonts/a.ttf\"\n");
        assert!(matches!(assemble(with(minimal(), MANIFEST, &fonts), "x".into()), Err(ThemeError::MissingFile(_))));
        let font = tiny_font(&[(1, "Atkinson")], false);
        let pkg = assemble(with(with(minimal(), MANIFEST, &fonts), "fonts/a.ttf", &font), "x".into()).unwrap();
        assert_eq!(pkg.fonts["fonts/a.ttf"], font);
        let wrong = tiny_font(&[(1, "Other")], false);
        assert!(matches!(assemble(with(with(minimal(), MANIFEST, &fonts), "fonts/a.ttf", &wrong), "x".into()), Err(ThemeError::Asset(_))));
        let mut five = with(minimal(), MANIFEST, &fonts);
        for i in 0..5 {
            five = with(five, &format!("fonts/{i}.ttf"), &font);
        }
        assert!(matches!(assemble(five, "x".into()), Err(ThemeError::UnexpectedFile(_))));

        let previews = assemble(with(with(minimal(), PREVIEW, &webp(96, 60)), PREVIEW_LIGHT, &webp(96, 60)), "x".into()).unwrap();
        assert!(previews.warnings.iter().any(|w| w.contains("without a light scheme")));
        assert!(matches!(assemble(with(minimal(), PREVIEW, &png(96, 60)), "x".into()), Err(ThemeError::Asset(_))));
        let low = crate::manifest::tests::MINIMAL.replace("muted = \"#9aa6b6\"", "muted = \"#20242c\"");
        let pkg = assemble(with(minimal(), MANIFEST, low.as_bytes()), "x".into()).unwrap();
        assert!(pkg.warnings.iter().any(|w| w.contains("muted on page")), "{:?}", pkg.warnings);
    }

    #[test]
    fn a_starter_theme_reads_and_packs() {
        let dir = tempfile::tempdir().unwrap();
        let theme = dir.path().join("my-theme");
        scaffold_new(&theme, "my-theme", "My \"Theme\"", "Me", None).unwrap();
        let pkg = read(&theme).unwrap();
        assert_eq!(pkg.manifest.id, "my-theme");
        assert_eq!(pkg.manifest.name, "My \"Theme\"");
        assert_eq!(pkg.manifest.schemes.len(), 2);
        assert!(pkg.preview.is_some() && pkg.license_text().unwrap().contains("Me"));
        assert!(pkg.warnings.is_empty(), "{:?}", pkg.warnings);
        assert!(pkg_sha_is_hex(&pack_folder(&theme, &dir.path().join("my-theme.heronite-theme")).unwrap()));
        // The user's own palette on its side.
        let mut mine = Palette::LIGHT;
        mine.accent = (0x1f, 0x4f, 0xd1);
        let light = dir.path().join("light");
        scaffold_new(&light, "light-one", "Light", "Me", Some(mine)).unwrap();
        let pkg = read(&light).unwrap();
        assert_eq!(pkg.manifest.base, crate::manifest::BaseScheme::Light);
        assert_eq!(pkg.manifest.palette.light.unwrap().accent, crate::tokens::Rgba8::rgb(0x1f, 0x4f, 0xd1));
        assert!(scaffold_new(&light, "light-one", "Light", "Me", None).is_err(), "not empty");
        assert!(scaffold_new(&dir.path().join("x"), "Bad Id", "X", "Me", None).is_err());
        assert!(scaffold_new(&dir.path().join("y"), "yy", "", "Me", None).is_err());
        assert!(!dir.path().join("y").exists());
    }

    fn pkg_sha_is_hex(s: &str) -> bool {
        heronite_package::id::is_sha256(s)
    }
}
