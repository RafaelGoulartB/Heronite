//! Fonts and icons embedded in the binary, and the icons and fonts of the
//! desktop themes (`theme/<sha>/icons/<name>.svg`, served from memory).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};

use anyhow::Result;
use gpui_kit::{App, AssetSource, SharedString};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "assets"]
#[include = "icons/*.svg"]
#[include = "fonts/*.ttf"]
pub struct Assets;

/// The prefix of a desktop theme's icons among the assets.
const THEME_PREFIX: &str = "theme/";

/// The icons of the desktop themes drawn so far, by asset path
/// (`theme/<sha>/icons/<name>.svg`). A package's SHA-256 is in the path, so
/// an entry never changes; a theme edited (a new SHA) gets new ones.
static THEME_ICONS: RwLock<Option<HashMap<String, Arc<[u8]>>>> = RwLock::new(None);

fn theme_icon_path(sha: &str, name: &str) -> String {
    format!("{THEME_PREFIX}{sha}/icons/{name}.svg")
}

/// Makes the icons of the theme whose package is `sha` loadable (name →
/// SVG, as [`heronite_themes::ResolvedTheme::icons`] has them).
pub fn set_theme_icons(sha: &str, icons: &BTreeMap<String, Arc<[u8]>>) {
    if icons.is_empty() {
        return;
    }
    let mut map = THEME_ICONS.write().unwrap_or_else(|e| e.into_inner());
    let map = map.get_or_insert_with(HashMap::new);
    for (name, bytes) in icons {
        map.insert(theme_icon_path(sha, name), bytes.clone());
    }
}

/// Makes the icon at `path` (`theme/<sha>/icons/<name>.svg`) loadable,
/// unless it is already.
pub fn ensure_theme_icon(path: &str, bytes: &Arc<[u8]>) {
    let known = THEME_ICONS.read().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|m| m.contains_key(path));
    if !known {
        THEME_ICONS.write().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_owned(), bytes.clone());
    }
}

/// Forgets every theme's icons.
#[allow(dead_code, reason = "for the themes dialog")]
pub fn clear_theme_icons() {
    *THEME_ICONS.write().unwrap_or_else(|e| e.into_inner()) = None;
}

fn theme_icon(path: &str) -> Option<Arc<[u8]>> {
    THEME_ICONS.read().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(path).cloned()
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.starts_with(THEME_PREFIX) {
            if let Some(bytes) = theme_icon(path) {
                return Ok(Some(Cow::Owned(bytes.to_vec())));
            }
        }
        Ok(Self::get(path).map(|f| f.data))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Self::iter().filter(|p| p.starts_with(path)).map(|p| SharedString::from(p.into_owned())).collect())
    }
}

pub fn load_fonts(cx: &mut App) {
    let fonts: Vec<Cow<'static, [u8]>> =
        Assets::iter().filter(|p| p.starts_with("fonts/")).filter_map(|p| Assets::get(&p).map(|f| f.data)).collect();
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        log::error!("loading fonts: {err:#}");
    }
}

/// The SHA-256 of every font file given to GPUI: its text system only
/// adds, so the same file is never given twice.
static REGISTERED_FONTS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Gives GPUI the font files of a desktop theme not given yet, so its
/// families draw from the next frame.
pub fn register_theme_fonts(fonts: &heronite_themes::resolve::ResolvedFonts, cx: &mut App) {
    let new: Vec<Cow<'static, [u8]>> = {
        let mut seen = REGISTERED_FONTS.lock().unwrap_or_else(|e| e.into_inner());
        let seen = seen.get_or_insert_with(HashSet::new);
        [&fonts.ui, &fonts.display, &fonts.mono]
            .into_iter()
            .flatten()
            .flat_map(|f| f.files.iter())
            .filter(|(_, bytes)| seen.insert(heronite_package::id::sha256_hex(bytes)))
            .map(|(_, bytes)| Cow::Owned(bytes.to_vec()))
            .collect()
    };
    if new.is_empty() {
        return;
    }
    if let Err(err) = cx.text_system().add_fonts(new) {
        log::error!("loading a theme's fonts: {err:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_icon_loads_before_the_embedded_ones() {
        let svg: Arc<[u8]> = Arc::from(&b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"[..]);
        let mut icons = BTreeMap::new();
        icons.insert("play_arrow".to_owned(), svg.clone());
        set_theme_icons("abc123assetstest", &icons);
        let got = Assets.load("theme/abc123assetstest/icons/play_arrow.svg").unwrap().unwrap();
        assert_eq!(&*got, &*svg);
        assert!(Assets.load("theme/abc123assetstest/icons/star.svg").unwrap().is_none());
        assert!(Assets.load("icons/add.svg").unwrap().is_some(), "the app's own");
        ensure_theme_icon("theme/def456assetstest/icons/star.svg", &svg);
        assert!(Assets.load("theme/def456assetstest/icons/star.svg").unwrap().is_some());
    }
}
