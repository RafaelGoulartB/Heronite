//! The active desktop theme (Settings → Appearance → Themes): a theme
//! package resolved for its variant and options ([`ResolvedTheme`]). While
//! one is active, the tokens of [`super::color`] and [`super::glass`] read
//! its scheme instead of the app's own colours, its fonts and radii replace
//! the app's, and the icons it brings replace the app's.
//!
//! The theme is one process-wide value, swapped whole by [`set_active`].
//! Each swap bumps [`epoch`]; every thread keeps its own copy of the theme
//! and refreshes it only when the epoch moved, so a token read while a
//! window draws takes no lock.
//!
//! A window that stays dark ([`super::set_dark_only`]: console mode, the
//! overlay, Statistics) draws in the app's own look whatever theme is
//! active, unless [`super::drawn_as_theme`] forces one (a preview).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use gpui_kit::{Hsla, Rgba, SharedString};
use heronite_themes::layout::ColorVars;
use heronite_themes::{BaseScheme, ResolvedScheme, ResolvedTheme, Rgba8, TokenId};

use super::scheme::{has_forced, is_dark_only, scheme, with_drawn_theme, Scheme};
use crate::icons::Icon;

static ACTIVE: RwLock<Option<Arc<ResolvedTheme>>> = RwLock::new(None);
/// Bumped by each [`set_active`]; starts at 1 so a thread's empty copy
/// (epoch 0) is read once.
static EPOCH: AtomicU64 = AtomicU64::new(1);

struct CachedPack {
    epoch: u64,
    theme: Option<Arc<ResolvedTheme>>,
    /// Lazily populated per-icon asset path for `theme` (zero allocations
    /// and zero locks after an icon is seen once).
    icons: HashMap<Icon, SharedString>,
    font_ui: Option<SharedString>,
    font_display: Option<SharedString>,
    font_mono: Option<SharedString>,
}

impl CachedPack {
    fn empty() -> Self {
        Self { epoch: 0, theme: None, icons: HashMap::new(), font_ui: None, font_display: None, font_mono: None }
    }

    fn sync(&mut self) {
        let now = EPOCH.load(Ordering::Acquire);
        if self.epoch == now {
            return;
        }
        let theme = ACTIVE.read().unwrap_or_else(|e| e.into_inner()).clone();
        self.icons.clear();
        self.font_ui = theme.as_ref().and_then(|t| t.fonts.ui.as_ref()).map(|f| SharedString::from(f.family.clone()));
        self.font_display = theme.as_ref().and_then(|t| t.fonts.display.as_ref()).map(|f| SharedString::from(f.family.clone()));
        self.font_mono = theme.as_ref().and_then(|t| t.fonts.mono.as_ref()).map(|f| SharedString::from(f.family.clone()));
        self.theme = theme;
        self.epoch = now;
    }
}

thread_local! {
    /// This thread's copy of [`ACTIVE`] and the epoch it was read at.
    static CACHE: RefCell<CachedPack> = RefCell::new(CachedPack::empty());
}

/// Runs `f` with a reference to the active theme (zero `Arc` clones).
pub(super) fn with_active<R>(f: impl FnOnce(Option<&ResolvedTheme>) -> R) -> R {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        c.sync();
        f(c.theme.as_deref())
    })
}

/// The theme in use, `None`: the app's own look. A window that stays dark
/// ignores it (see [`active_scheme`]).
pub fn active() -> Option<Arc<ResolvedTheme>> {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        c.sync();
        c.theme.clone()
    })
}

/// Whether a theme is in use ([`active`] without taking it).
pub fn has_active() -> bool {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        c.sync();
        c.theme.is_some()
    })
}

/// Changes with every [`set_active`]: part of a cache id of anything drawn
/// from the theme.
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn epoch() -> u64 {
    EPOCH.load(Ordering::Acquire)
}

/// Makes `theme` the theme in use (`None`: the app's own look) and makes
/// its icons loadable. Redraw the windows after (`cx.refresh_windows()`).
pub fn set_active(theme: Option<Arc<ResolvedTheme>>) {
    if let Some(t) = &theme {
        crate::assets::set_theme_icons(&t.sha256, &t.icons);
    }
    *ACTIVE.write().unwrap_or_else(|e| e.into_inner()) = theme;
    EPOCH.fetch_add(1, Ordering::AcqRel);
}

/// The theme's scheme for `scheme`: Light → its light one, Dark → its dark
/// one, Custom → the one on the custom palette's side; its base scheme when
/// it lacks that one.
pub fn scheme_for(theme: &ResolvedTheme, scheme: Scheme) -> &ResolvedScheme {
    let wanted = match scheme {
        Scheme::Light => BaseScheme::Light,
        Scheme::Dark => BaseScheme::Dark,
        Scheme::Custom if super::appearance().custom.light => BaseScheme::Light,
        Scheme::Custom => BaseScheme::Dark,
    };
    theme.scheme_or_base(wanted)
}

/// `f` with the theme being drawn and its scheme; `None` while the app's own
/// look is drawn. Zero `Arc` clones on the hot render path.
pub(crate) fn with_scheme<R>(f: impl FnOnce(&ResolvedTheme, &ResolvedScheme) -> R) -> Option<R> {
    with_drawn_theme(|theme| {
        let theme = theme?;
        let s = scheme_for(theme, scheme());
        Some(f(theme, s))
    })
}

/// The colours and tokens being drawn: the active theme's scheme for the
/// current [`Scheme`] (`None` with no theme, and in a window that stays
/// dark unless [`super::drawn_as_theme`] forces one).
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn active_scheme() -> Option<ResolvedScheme> {
    with_scheme(|_, s| s.clone())
}

/// The active theme, its layout [`ColorVars`] and its [`BaseScheme`], without
/// cloning the full [`ResolvedScheme`].
pub fn active_vars() -> Option<(Arc<ResolvedTheme>, ColorVars, BaseScheme)> {
    let theme = active()?;
    let (vars, base) = with_scheme(|_, s| (s.vars(), s.scheme))?;
    Some((theme, vars, base))
}

/// Cached UI / display / mono font family of the theme being drawn.
pub(super) fn font_ui() -> Option<SharedString> {
    if !has_forced() {
        if is_dark_only() {
            return None;
        }
        return CACHE.with(|c| {
            let mut c = c.borrow_mut();
            c.sync();
            c.font_ui.clone()
        });
    }
    with_scheme(|t, _| t.fonts.ui.as_ref().map(|f| SharedString::from(f.family.clone()))).flatten()
}

pub(super) fn font_display() -> Option<SharedString> {
    if !has_forced() {
        if is_dark_only() {
            return None;
        }
        return CACHE.with(|c| {
            let mut c = c.borrow_mut();
            c.sync();
            c.font_display.clone()
        });
    }
    with_scheme(|t, _| t.fonts.display.as_ref().map(|f| SharedString::from(f.family.clone()))).flatten()
}

pub(super) fn font_mono() -> Option<SharedString> {
    if !has_forced() {
        if is_dark_only() {
            return None;
        }
        return CACHE.with(|c| {
            let mut c = c.borrow_mut();
            c.sync();
            c.font_mono.clone()
        });
    }
    with_scheme(|t, _| t.fonts.mono.as_ref().map(|f| SharedString::from(f.family.clone()))).flatten()
}

/// Whether the theme being drawn is light (`None` while the app's own look
/// is drawn): what [`super::is_light`] says then.
pub fn active_theme_is_light() -> Option<bool> {
    with_scheme(|_, s| s.is_light())
}

/// The token `id` of the theme being drawn.
pub fn token(id: TokenId) -> Option<Hsla> {
    with_scheme(|_, s| rgba8_to_hsla(s.token(id)))
}

/// [`token`] as `Rgba`.
pub fn token_rgba(id: TokenId) -> Option<Rgba> {
    with_scheme(|_, s| rgba8_to_rgba(s.token(id)))
}

/// What the theme being drawn scales the radii by (1 without one).
pub fn radius_scale() -> f32 {
    with_scheme(|t, _| t.radius_scale).unwrap_or(1.)
}

/// The asset path of `icon`: the theme's own drawing when the theme being
/// drawn brings one (`theme/<sha>/icons/<name>.svg`), else the app's.
pub fn icon_path(icon: Icon) -> SharedString {
    if !has_forced() {
        if is_dark_only() {
            return SharedString::new_static(icon.path());
        }
        return CACHE.with(|c| {
            let mut c = c.borrow_mut();
            c.sync();
            let Some(theme) = &c.theme else {
                return SharedString::new_static(icon.path());
            };
            if theme.icons.is_empty() {
                return SharedString::new_static(icon.path());
            }
            if let Some(cached) = c.icons.get(&icon) {
                return cached.clone();
            }
            let key = icon.theme_key();
            let resolved = match theme.icons.get(&key) {
                Some(_) => SharedString::from(format!("theme/{}/icons/{key}.svg", theme.sha256)),
                None => SharedString::new_static(icon.path()),
            };
            c.icons.insert(icon, resolved.clone());
            resolved
        });
    }
    let path = with_scheme(|t, _| {
        if t.icons.is_empty() {
            return None;
        }
        let key = icon.theme_key();
        let bytes = t.icons.get(&key)?;
        let path = format!("theme/{}/icons/{key}.svg", t.sha256);
        // A theme only previewed was never made active: its icons load too.
        crate::assets::ensure_theme_icon(&path, bytes);
        Some(path)
    })
    .flatten();
    match path {
        Some(p) => p.into(),
        None => SharedString::new_static(icon.path()),
    }
}

/// A theme's colour as GPUI's.
pub fn rgba8_to_rgba(c: Rgba8) -> Rgba {
    Rgba { r: c.r as f32 / 255., g: c.g as f32 / 255., b: c.b as f32 / 255., a: c.a as f32 / 255. }
}

/// [`rgba8_to_rgba`] as `Hsla`.
pub fn rgba8_to_hsla(c: Rgba8) -> Hsla {
    rgba8_to_rgba(c).into()
}

/// `c`'s colour at alpha `a`.
pub(super) fn rgba8_at(c: Rgba8, a: f32) -> Hsla {
    Rgba { a, ..rgba8_to_rgba(c) }.into()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::{rgb, Hsla, Rgba};
    use heronite_data::appearance::{Appearance, Theme, ThemeOptionsState};
    use heronite_themes::package::{assemble, MANIFEST};
    use heronite_themes::{BaseScheme, ResolvedTheme, TokenId};

    use super::{active, active_scheme, epoch, rgba8_at, rgba8_to_hsla, rgba8_to_rgba, set_active};
    use crate::icons::Icon;
    use crate::theme::{self, drawn_as, drawn_as_theme, Scheme};

    const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M8 5v14l11-7z"/></svg>"#;

    const THEME: &str = r##"
id = "golden"
name = "Golden"
version = "1.0.0"
api = 1
kind = "desktop"
author = "Me"
description = "For the tests."
base = "dark"
schemes = ["dark", "light"]

[palette.dark]
page = "#101010"
panel = "#202020"
lift = "#303030"
text = "#f0e0d0"
muted = "#b0a090"
accent = "#f2c464"

[palette.light]
page = "#f4f1ea"
panel = "#fbf9f4"
lift = "#ebe5d8"
text = "#1d1912"
muted = "#5e5648"
accent = "#8a5a00"

[glass]
tint_dark = "#0d0f16"
border_alpha = 0.2
highlight_alpha = 0.1
shadow_alpha = 0.75
art_dim_bias = 0.3

[geometry]
radius_scale = 0.5

[tokens]
"card.border" = "#ff000080"

[icons]
play_arrow = "icons/play_arrow.svg"
"##;

    fn golden() -> Arc<ResolvedTheme> {
        let files = vec![(MANIFEST.to_owned(), THEME.as_bytes().to_vec()), ("icons/play_arrow.svg".to_owned(), SVG.as_bytes().to_vec())];
        let pkg = assemble(files, "goldensha".into()).expect("the test theme reads");
        Arc::new(heronite_themes::resolve(&pkg, &ThemeOptionsState::default(), None))
    }

    fn h(c: Rgba) -> Hsla {
        c.into()
    }

    /// What a theme draws, checked through a preview (this thread only).
    #[test]
    fn a_theme_draws_over_the_tokens() {
        let _lock = theme::test_lock();
        theme::set_appearance(Appearance::default());
        theme::set_dark_only(false);
        let t = golden();
        let dark = t.scheme(BaseScheme::Dark).unwrap().clone();
        let light = t.scheme(BaseScheme::Light).unwrap().clone();
        drawn_as_theme(Some(t.clone()), Scheme::Dark, || {
            assert_eq!(active_scheme().as_ref(), Some(&dark));
            assert!(!theme::is_light());
            assert!(theme::custom_palette().is_none());
            assert_eq!(theme::page_bg(), rgba8_to_rgba(dark.page));
            assert_eq!(theme::background(), rgba8_to_rgba(dark.panel));
            assert_eq!(theme::navbar_background(), rgba8_to_rgba(dark.lift));
            assert_eq!(theme::accent_rgb(), dark.accent.to_rgb());
            assert_eq!(theme::panel_rgb(), dark.panel.to_rgb());
            assert_eq!(theme::text_primary(), rgba8_to_rgba(dark.text));
            assert_eq!(theme::text_muted(), rgba8_to_rgba(dark.muted));
            assert_eq!(theme::text_bright(), rgba8_to_hsla(dark.bright));
            assert_eq!(theme::on_accent(), rgba8_to_rgba(dark.on_accent));
            assert_eq!(theme::ink_a(0.3), rgba8_at(dark.ink, 0.3));
            assert_eq!(theme::card_border(), rgba8_to_hsla(dark.token(TokenId::CardBorder)));
            assert_eq!(theme::card_border(), h(Rgba { r: 1., g: 0., b: 0., a: 128. / 255. }), "the theme's own token");
            assert_eq!(theme::play_fill(), rgba8_to_rgba(dark.token(TokenId::PlayFill)));
            assert_eq!(theme::toggle_off(), rgba8_to_hsla(dark.token(TokenId::ToggleOff)));
            assert_eq!(theme::glass_fill(), rgba8_at(t.glass.tint_dark, 0.95));
            assert_eq!(theme::glass_border(), rgba8_at(dark.ink, 0.2));
            assert_eq!(theme::glass_highlight(), theme::white_a(0.1));
            assert!((theme::glass_shadow()[0].color.a - 0.45 * 1.5).abs() < 1e-6, "shadow_alpha 0.75: half as deep again");
            assert_eq!(theme::glass_art_dim().a, 1., "the bias, clamped");
            assert_eq!(theme::stage_ink_a(0.4), rgba8_at(dark.page, 0.4));
            assert_eq!(theme::radius_scale(), 0.5);
            assert_eq!(theme::r_card(), theme::R_CARD * 0.5);
            assert_eq!(theme::icon_path(Icon::PlayArrow), "theme/goldensha/icons/play_arrow.svg");
            assert_eq!(theme::icon_path(Icon::Star), Icon::Star.path(), "an icon it does not bring");
            assert_eq!(theme::font_body(), "Cabin", "no fonts of its own");
            // A picture inside the preview in another scheme keeps the theme.
            drawn_as(Scheme::Light, || assert_eq!(theme::page_bg(), rgba8_to_rgba(light.page)));
            // And one in the app's own look drops it.
            drawn_as_theme(None, Scheme::Dark, || assert_eq!(theme::page_bg(), rgb(0x07090c)));
        });
        drawn_as_theme(Some(t.clone()), Scheme::Light, || {
            assert!(theme::is_light());
            assert_eq!(theme::page_bg(), rgba8_to_rgba(light.page));
            assert_eq!(theme::text_primary(), rgba8_to_rgba(light.text));
        });
        // High contrast moves the muted text towards the text.
        theme::set_appearance(Appearance { high_contrast: true, ..Appearance::default() });
        drawn_as_theme(Some(t.clone()), Scheme::Dark, || assert_ne!(theme::text_muted(), rgba8_to_rgba(dark.muted)));
        // The custom scheme picks the side of the custom palette.
        theme::set_appearance(Appearance {
            theme: Theme::Custom,
            custom: heronite_data::appearance::Palette::LIGHT,
            ..Appearance::default()
        });
        drawn_as_theme(Some(t.clone()), Scheme::Custom, || {
            assert!(theme::is_light());
            assert!(theme::custom_palette().is_none(), "the theme replaces the custom colours");
        });
        theme::set_appearance(Appearance::default());
        // Nothing stays forced.
        assert_eq!(theme::page_bg(), rgb(0x07090c));
    }

    /// The theme in use, and the windows that stay dark. Kept short: the
    /// theme in use is process-wide.
    #[test]
    fn the_active_theme_and_dark_only_windows() {
        let _lock = theme::test_lock();
        theme::set_appearance(Appearance::default());
        theme::set_dark_only(false);
        let t = golden();
        let dark = t.scheme(BaseScheme::Dark).unwrap().clone();
        let before = epoch();
        set_active(Some(t.clone()));
        let page = theme::page_bg();
        let dark_only_page = {
            theme::set_dark_only(true);
            let p = theme::page_bg();
            let scheme = active_scheme();
            let forced = drawn_as_theme(Some(t.clone()), Scheme::Dark, theme::page_bg);
            let plain_forced = drawn_as(Scheme::Dark, theme::page_bg);
            theme::set_dark_only(false);
            (p, scheme, forced, plain_forced)
        };
        let ignored = drawn_as_theme(None, Scheme::Dark, theme::page_bg);
        let icons = crate::assets::Assets;
        let icon = gpui_kit::AssetSource::load(&icons, "theme/goldensha/icons/play_arrow.svg").ok().flatten().map(|b| b.to_vec());
        let still = active().map(|a| a.id.clone());
        set_active(None);
        let after = theme::page_bg();

        assert!(epoch() > before);
        assert_eq!(still.as_deref(), Some("golden"));
        assert_eq!(page, rgba8_to_rgba(dark.page), "the theme in use draws");
        assert_eq!(dark_only_page.0, rgb(0x07090c), "a window that stays dark keeps the app's own look");
        assert_eq!(dark_only_page.1, None);
        assert_eq!(dark_only_page.2, rgba8_to_rgba(dark.page), "unless a preview forces the theme");
        assert_eq!(dark_only_page.3, rgb(0x07090c));
        assert_eq!(ignored, rgb(0x07090c));
        assert_eq!(icon.as_deref(), Some(SVG.as_bytes()), "its icons load");
        assert_eq!(after, rgb(0x07090c));
        assert!(active().is_none());
    }
}
