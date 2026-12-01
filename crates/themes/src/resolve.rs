//! A theme as the app draws it, for the variant and options the user
//! picked: every colour of each scheme, every token, the glass, fonts,
//! layouts, background and icons, with nothing left to look up.
//!
//! Each scheme is built in layers, each over the one before:
//!
//! 1. **Base**: what a palette leaves out, derived from what it names (the
//!    colour on the accent, borders, status colours...);
//! 2. **Palette**: the theme's `[palette.<scheme>]`;
//! 3. **Variant**: the variant picked, its colours then its tokens;
//! 4. **Options**: each option's patch for its value, in the manifest's
//!    order;
//! 5. **Tokens**: every token derived from the colours, then the theme's,
//!    the variant's and the options' tokens over them;
//! 6. **Contrast**: text, muted and accent moved until they read on page
//!    and panel, and the text on a solid fill (accent, play, pills,
//!    segments) turned black or white when it does not read on it
//!    ([`ResolvedScheme::contrast_adjusted`]).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use heronite_data::appearance::{mix, readable_on, ThemeOptionsState};
use serde_json::Value as Json;

use crate::layout::{ColorVars, EvalCtx, LayoutTarget, LayoutTree, RadiusExpr};
use crate::manifest::{BaseScheme, LookPreset, PartialThemePalette, StartView, ThemeExtensionsConfig, ThemeGridConfig, ThemePalette};
use crate::package::ThemePackage;
use crate::tokens::{Rgba8, TokenId};
use crate::validate::{contrast_of, MIN_CONTRAST};

/// One scheme's colours and tokens, resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedScheme {
    pub scheme: BaseScheme,
    pub page: Rgba8,
    pub panel: Rgba8,
    pub lift: Rgba8,
    pub text: Rgba8,
    pub muted: Rgba8,
    pub accent: Rgba8,
    pub on_accent: Rgba8,
    pub play: Rgba8,
    pub play_text: Rgba8,
    pub border: Rgba8,
    pub selection_ring: Rgba8,
    pub success: Rgba8,
    pub warning: Rgba8,
    pub danger: Rgba8,
    /// What lines and faint fills are drawn in (the text colour).
    pub ink: Rgba8,
    /// The brightest text: white on dark, black on light.
    pub bright: Rgba8,
    /// Every token, by [`TokenId::index`].
    pub tokens: [Rgba8; TokenId::COUNT],
    /// Whether the theme set the token (itself, its variant or an option),
    /// by [`TokenId::index`]; the others are derived.
    pub explicit: [bool; TokenId::COUNT],
    /// A colour was moved for contrast (step 6).
    pub contrast_adjusted: bool,
}

impl ResolvedScheme {
    pub fn token(&self, id: TokenId) -> Rgba8 {
        self.tokens[id.index()]
    }

    /// The token as the theme set it; `None` when it is derived.
    pub fn explicit_token(&self, id: TokenId) -> Option<Rgba8> {
        self.explicit[id.index()].then(|| self.tokens[id.index()])
    }

    pub fn is_light(&self) -> bool {
        self.scheme.is_light()
    }

    /// The colours a layout's `$...` names.
    pub fn vars(&self) -> ColorVars {
        ColorVars {
            page: self.page,
            panel: self.panel,
            lift: self.lift,
            text: self.text,
            muted: self.muted,
            bright: self.bright,
            accent: self.accent,
            ink: self.ink,
            border: self.border,
            play: self.play,
        }
    }
}

/// `[glass]` with its defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedGlass {
    pub tint_dark: Rgba8,
    pub tint_light: Rgba8,
    pub border_alpha: f32,
    pub highlight_alpha: f32,
    pub shadow_alpha: f32,
    pub art_dim_bias: f32,
}

impl ResolvedGlass {
    pub fn tint(&self, scheme: BaseScheme) -> Rgba8 {
        match scheme {
            BaseScheme::Dark => self.tint_dark,
            BaseScheme::Light => self.tint_light,
        }
    }
}

/// One font family with its files' bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedFontData {
    pub family: String,
    /// `(fonts/..., bytes)`.
    pub files: Vec<(String, Arc<[u8]>)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ResolvedFonts {
    pub ui: Option<ResolvedFontData>,
    pub display: Option<ResolvedFontData>,
    pub mono: Option<ResolvedFontData>,
}

/// The layouts a theme replaces; the app's own for the others.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ResolvedLayouts {
    pub shell: Option<Arc<LayoutTree>>,
    pub focus: Option<Arc<LayoutTree>>,
    pub card: Option<Arc<LayoutTree>>,
    pub drawer: Option<Arc<LayoutTree>>,
}

impl ResolvedLayouts {
    pub fn get(&self, target: LayoutTarget) -> Option<&Arc<LayoutTree>> {
        match target {
            LayoutTarget::Shell => self.shell.as_ref(),
            LayoutTarget::Focus => self.focus.as_ref(),
            LayoutTarget::Card => self.card.as_ref(),
            LayoutTarget::Drawer => self.drawer.as_ref(),
        }
    }

    fn slot(&mut self, target: LayoutTarget) -> &mut Option<Arc<LayoutTree>> {
        match target {
            LayoutTarget::Shell => &mut self.shell,
            LayoutTarget::Focus => &mut self.focus,
            LayoutTarget::Card => &mut self.card,
            LayoutTarget::Drawer => &mut self.drawer,
        }
    }
}

/// `[background]` with its defaults, and where its pictures are.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedBackground {
    /// `images/...` in the package.
    pub image: Option<String>,
    pub home: Option<String>,
    /// The files on disk, for an installed theme (`root_dir`).
    pub image_path: Option<PathBuf>,
    pub home_path: Option<PathBuf>,
    pub vignette: f32,
    pub gradient_angle: f32,
    /// Empty: the page colour.
    pub gradient_stops: Vec<Rgba8>,
}

/// The radii `$card`, `$item`, `$tile` and `$drawer` before
/// `radius_scale`, px.
pub const BASE_RADII: [(RadiusExpr, f32); 4] =
    [(RadiusExpr::Card, 14.), (RadiusExpr::Item, 10.), (RadiusExpr::Tile, 8.), (RadiusExpr::Drawer, 16.)];

/// A theme ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedTheme {
    pub id: String,
    pub name: String,
    pub version: String,
    pub sha256: String,
    pub base: BaseScheme,
    pub schemes: Vec<BaseScheme>,
    /// The variant in effect (`None`: the theme's own colours).
    pub variant: Option<String>,
    /// Every option's value in effect, by id.
    pub options: BTreeMap<String, Json>,
    pub dark: Option<ResolvedScheme>,
    pub light: Option<ResolvedScheme>,
    pub glass: ResolvedGlass,
    /// 0..=1.5.
    pub radius_scale: f32,
    pub fonts: ResolvedFonts,
    pub layouts: ResolvedLayouts,
    pub background: ResolvedBackground,
    pub look: LookPreset,
    /// The view to open in when the theme is turned on.
    pub start: StartView,
    /// Optional grid policy defaults from `[grid]`.
    pub grid: ThemeGridConfig,
    /// Extension compatibility and auto-placement settings from `[extensions]`.
    pub extensions: ThemeExtensionsConfig,
    /// Icon name → its SVG.
    pub icons: BTreeMap<String, Arc<[u8]>>,
    /// The installed theme's folder.
    pub root_dir: Option<PathBuf>,
    /// A colour of some scheme was moved for contrast.
    pub contrast_adjusted: bool,
    /// What the user's choices had that the theme does not (a variant gone
    /// since, an option of the wrong type).
    pub warnings: Vec<String>,
}

impl ResolvedTheme {
    pub fn scheme(&self, scheme: BaseScheme) -> Option<&ResolvedScheme> {
        match scheme {
            BaseScheme::Dark => self.dark.as_ref(),
            BaseScheme::Light => self.light.as_ref(),
        }
    }

    /// `wanted` when the theme has it, else its base scheme.
    pub fn scheme_or_base(&self, wanted: BaseScheme) -> &ResolvedScheme {
        self.scheme(wanted).or_else(|| self.scheme(self.base)).or(self.dark.as_ref()).or(self.light.as_ref()).expect("a theme has a scheme")
    }

    /// The radius `r` stands for, px (`$full`: `f32::MAX`).
    pub fn radius_px(&self, r: RadiusExpr) -> f32 {
        match r {
            RadiusExpr::Px(px) => px,
            RadiusExpr::Full => f32::MAX,
            named => BASE_RADII.iter().find(|(n, _)| *n == named).map_or(0., |(_, px)| px * self.radius_scale),
        }
    }

    /// What a `<when>` reads, for `scheme`, with the game and window
    /// unknown (set them on the result).
    pub fn eval_ctx(&self, scheme: BaseScheme) -> EvalCtx<'_> {
        let mut ctx = EvalCtx::new(&self.options);
        ctx.scheme = scheme;
        ctx.variant = self.variant.as_deref();
        ctx
    }
}

const DARK_STATUS: [Rgba8; 3] = [Rgba8::rgb(0x8f, 0xd1, 0x9e), Rgba8::rgb(0xf0, 0xc6, 0x74), Rgba8::rgb(0xf2, 0x8b, 0x82)];
const LIGHT_STATUS: [Rgba8; 3] = [Rgba8::rgb(0x1e, 0x7a, 0x4c), Rgba8::rgb(0x9a, 0x5b, 0x00), Rgba8::rgb(0xb3, 0x26, 0x1e)];

/// Black or white, whichever reads better on `bg`.
fn on(bg: Rgba8) -> Rgba8 {
    if contrast_of(Rgba8::BLACK, bg) >= contrast_of(Rgba8::WHITE, bg) {
        Rgba8::BLACK
    } else {
        Rgba8::WHITE
    }
}

fn mixed(a: Rgba8, b: Rgba8, t: f32) -> Rgba8 {
    Rgba8::from_rgb(mix(a.to_rgb(), b.to_rgb(), t))
}

/// The colours of one scheme once layers 1 to 4 are laid.
fn colours(scheme: BaseScheme, p: &ThemePalette) -> ResolvedScheme {
    let light = scheme.is_light();
    let status = if light { LIGHT_STATUS } else { DARK_STATUS };
    let on_accent = p.on_accent.unwrap_or_else(|| on(p.accent));
    let play = p.play.unwrap_or(p.accent);
    let play_text = p.play_text.unwrap_or_else(|| if play == p.accent { on_accent } else { on(play) });
    ResolvedScheme {
        scheme,
        page: p.page,
        panel: p.panel,
        lift: p.lift,
        text: p.text,
        muted: p.muted,
        accent: p.accent,
        on_accent,
        play,
        play_text,
        border: p.border.unwrap_or_else(|| mixed(p.panel, p.text, 0.14)),
        selection_ring: p.selection_ring.unwrap_or(p.accent),
        success: p.success.unwrap_or(status[0]),
        warning: p.warning.unwrap_or(status[1]),
        danger: p.danger.unwrap_or(status[2]),
        ink: p.text,
        bright: if light { Rgba8::BLACK } else { Rgba8::WHITE },
        tokens: [Rgba8::TRANSPARENT; TokenId::COUNT],
        explicit: [false; TokenId::COUNT],
        contrast_adjusted: false,
    }
}

/// What a token is when the theme does not set it, from the scheme's
/// colours.
pub fn derived_token(id: TokenId, s: &ResolvedScheme) -> Rgba8 {
    let ink = |a: f32| s.ink.with_alpha(a);
    let toward = if s.is_light() { Rgba8::BLACK } else { Rgba8::WHITE };
    use TokenId as T;
    match id {
        T::PlayFill => s.play,
        T::PlayFillHover => mixed(s.play, toward, 0.14),
        T::PlayText => s.play_text,
        T::PlayNote => s.muted,
        T::FocusCard => s.panel.with_alpha(0.8),
        T::FocusCardDense => s.panel.with_alpha(0.92),
        T::FocusChip => ink(0.08),
        T::CardFill => s.panel,
        T::CardBorder => ink(0.1),
        T::RowSeparator => ink(0.08),
        T::ButtonFill => ink(0.08),
        T::ButtonFillHover => ink(0.14),
        T::ButtonBorder => ink(0.12),
        T::ButtonText => s.text,
        T::SegTrack => ink(0.06),
        T::SegActive => s.lift,
        T::SegText => s.text,
        T::InputFill => s.lift,
        T::InputBorder => ink(0.14),
        T::InputBorderFocus => s.accent,
        T::NavText => s.text,
        T::AccentTint => s.accent.with_alpha(0.12),
        T::AccentTintBorder => s.accent.with_alpha(0.4),
        T::AccentWash => s.accent.with_alpha(0.08),
        T::AccentWashBorder => s.accent.with_alpha(0.25),
        T::MenuItemHover => ink(0.08),
        T::HeaderToolIcon => s.text,
        T::HeaderSearchFill => ink(0.06),
        T::HeaderSearchFillHover => ink(0.1),
        T::ChipFill => ink(0.08),
        T::SolidPill => s.accent,
        T::OnSolidPill => s.on_accent,
        T::ToastFill => s.lift,
        T::PageTitle => s.text,
        T::DrawerFade => s.page.with_alpha(0.94),
        T::ArtButtonFill => Rgba8::BLACK.with_alpha(0.45),
        // Round buttons and the status pill: dark glass by night; by day a
        // faint wash of the scheme's ink, which shows on the page and on a
        // `$lift` tile alike, with the scheme's text on it.
        T::RoundFill if s.is_light() => ink(0.08),
        T::RoundFill => Rgba8::BLACK.with_alpha(0.4),
        T::RoundFillHover if s.is_light() => ink(0.14),
        T::RoundFillHover => Rgba8::BLACK.with_alpha(0.6),
        T::RoundIcon if s.is_light() => s.text,
        T::RoundIcon => Rgba8::WHITE,
        T::OpaqueCard => s.panel,
        T::ToggleOff => ink(0.2),
    }
}

/// Text on a solid fill that must read on it: (text, fill).
const SOLID_PAIRS: [(TokenId, TokenId); 4] = [
    (TokenId::PlayText, TokenId::PlayFill),
    (TokenId::OnSolidPill, TokenId::SolidPill),
    (TokenId::SegText, TokenId::SegActive),
    (TokenId::ButtonText, TokenId::ButtonFill),
];

/// Step 6 on `s`: whether anything moved.
fn adjust_contrast(s: &mut ResolvedScheme) -> bool {
    let mut moved = false;
    let bgs = [s.page.to_rgb(), s.panel.to_rgb()];
    for c in [&mut s.text, &mut s.muted, &mut s.accent] {
        if bgs.iter().any(|bg| contrast_of(*c, Rgba8::from_rgb(*bg)) < MIN_CONTRAST) {
            let fixed = Rgba8 { a: c.a, ..Rgba8::from_rgb(readable_on(c.to_rgb(), &bgs, s.scheme.is_light())) };
            moved |= fixed != *c;
            *c = fixed;
        }
    }
    for (fg, bg) in [(&mut s.on_accent, s.accent), (&mut s.play_text, s.play)] {
        if contrast_of(*fg, bg) < MIN_CONTRAST && on(bg) != *fg {
            *fg = on(bg);
            moved = true;
        }
    }
    moved
}

fn adjust_tokens(s: &mut ResolvedScheme) -> bool {
    let mut moved = false;
    for (fg, bg) in SOLID_PAIRS {
        let fill = s.token(bg);
        let text = s.token(fg);
        if fill.is_opaque() && contrast_of(text, fill) < MIN_CONTRAST && on(fill) != text {
            s.tokens[fg.index()] = on(fill);
            moved = true;
        }
    }
    moved
}

/// The values in effect of `pkg`'s options for what the user saved, and
/// what of it was set aside.
fn option_values(pkg: &ThemePackage, choices: &ThemeOptionsState, warnings: &mut Vec<String>) -> BTreeMap<String, Json> {
    let mut out = BTreeMap::new();
    for o in &pkg.manifest.options {
        let saved = choices.options.get(o.id());
        let value = o.value_of(saved);
        if saved.is_some_and(|s| *s != value) {
            warnings.push(format!(
                "option {}: {} is not a value it takes; {value} used",
                o.id(),
                saved.map(Json::to_string).unwrap_or_default()
            ));
        }
        out.insert(o.id().to_owned(), value);
    }
    out
}

/// Resolves `pkg` for the variant and options in `choices` (see the
/// module). `root_dir`: the installed theme's folder, where its
/// background pictures are.
pub fn resolve(pkg: &ThemePackage, choices: &ThemeOptionsState, root_dir: Option<PathBuf>) -> ResolvedTheme {
    let m = &pkg.manifest;
    let mut warnings = Vec::new();
    let variant = match choices.variant.as_deref() {
        Some(id) if m.variant(id).is_some() => Some(id.to_owned()),
        Some(id) => {
            warnings.push(format!("the variant \"{id}\" is not one of the theme's; its own colours are used"));
            None
        }
        None => None,
    };
    let variant_spec = variant.as_deref().and_then(|id| m.variant(id));
    let options = option_values(pkg, choices, &mut warnings);
    let patches: Vec<&crate::manifest::ThemePatch> = m.options.iter().filter_map(|o| o.patch_for(&options[o.id()])).collect();

    let build = |scheme: BaseScheme| -> Option<ResolvedScheme> {
        let mut palette = *m.palette.get(scheme)?;
        let layers: Vec<&PartialThemePalette> =
            variant_spec.iter().map(|v| &v.patch).chain(patches.iter().copied()).filter_map(|p| p.palette.get(scheme)).collect();
        for layer in layers {
            palette = palette.patched(layer);
        }
        let mut s = colours(scheme, &palette);
        let adjusted = adjust_contrast(&mut s);
        for id in TokenId::ALL {
            s.tokens[id.index()] = derived_token(*id, &s);
        }
        let token_layers = std::iter::once(&m.tokens).chain(variant_spec.map(|v| &v.patch.tokens)).chain(patches.iter().map(|p| &p.tokens));
        for layer in token_layers {
            for (id, c) in layer {
                s.tokens[id.index()] = *c;
                s.explicit[id.index()] = true;
            }
        }
        s.contrast_adjusted = adjust_tokens(&mut s) | adjusted;
        Some(s)
    };
    let dark = m.has_scheme(BaseScheme::Dark).then(|| build(BaseScheme::Dark)).flatten();
    let light = m.has_scheme(BaseScheme::Light).then(|| build(BaseScheme::Light)).flatten();
    let contrast_adjusted = dark.iter().chain(light.iter()).any(|s| s.contrast_adjusted);

    let panel_of = |s: &Option<ResolvedScheme>, fallback: Rgba8| s.as_ref().map_or(fallback, |s| s.panel);
    let g = &m.glass;
    let glass = ResolvedGlass {
        tint_dark: g.tint_dark.unwrap_or_else(|| panel_of(&dark, Rgba8::rgb(22, 27, 36))),
        tint_light: g.tint_light.unwrap_or_else(|| panel_of(&light, Rgba8::rgb(232, 234, 238))),
        border_alpha: g.border_alpha.unwrap_or(0.12),
        highlight_alpha: g.highlight_alpha.unwrap_or(0.08),
        shadow_alpha: g.shadow_alpha.unwrap_or(0.5),
        art_dim_bias: g.art_dim_bias.unwrap_or(0.),
    };

    let font = |spec: &Option<crate::manifest::FontSpec>| {
        spec.as_ref().map(|spec| ResolvedFontData {
            family: spec.family.clone(),
            files: spec.files.iter().filter_map(|f| Some((f.clone(), Arc::<[u8]>::from(pkg.fonts.get(f)?.as_slice())))).collect(),
        })
    };
    let fonts = ResolvedFonts { ui: font(&m.fonts.ui), display: font(&m.fonts.display), mono: font(&m.fonts.mono) };

    let mut layouts = ResolvedLayouts::default();
    for (target, tree) in &pkg.layouts {
        *layouts.slot(*target) = Some(Arc::new(tree.clone()));
    }

    let on_disk = |rel: &Option<String>| -> Option<PathBuf> {
        let root = root_dir.as_ref()?;
        Some(rel.as_ref()?.split('/').fold(root.clone(), |p, part| p.join(part)))
    };
    let b = &m.background;
    let background = ResolvedBackground {
        image: b.image.clone(),
        home: b.home.clone(),
        image_path: on_disk(&b.image),
        home_path: on_disk(&b.home),
        vignette: b.vignette.unwrap_or(0.),
        gradient_angle: b.gradient_angle.unwrap_or(180.),
        gradient_stops: b.gradient_stops.clone(),
    };

    ResolvedTheme {
        id: m.id.clone(),
        name: m.name.clone(),
        version: m.version.to_string(),
        sha256: pkg.sha256.clone(),
        base: m.base,
        schemes: m.schemes.clone(),
        variant,
        options,
        dark,
        light,
        glass,
        radius_scale: m.geometry.radius_scale.unwrap_or(1.),
        fonts,
        layouts,
        background,
        look: m.look,
        start: m.start,
        grid: m.grid.clone(),
        extensions: m.extensions.clone(),
        icons: pkg.icons.iter().map(|(k, v)| (k.clone(), Arc::<[u8]>::from(v.as_slice()))).collect(),
        root_dir,
        contrast_adjusted,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{assemble, MANIFEST};

    fn pkg(toml: &str) -> ThemePackage {
        assemble(vec![(MANIFEST.to_owned(), toml.as_bytes().to_vec())], "sha".into()).unwrap()
    }

    const THEME: &str = r##"
id = "nord"
name = "Nord"
version = "1.2.0"
api = 1
kind = "desktop"
author = "Me"
description = "Cold."
base = "dark"
schemes = ["dark", "light"]

[palette.dark]
page = "#07090c"
panel = "#161b24"
lift = "#2c3340"
text = "#e8edf4"
muted = "#9aa6b6"
accent = "#a5dceb"

[palette.light]
page = "#dfe3e8"
panel = "#e8eaee"
lift = "#f1f3f6"
text = "#20262f"
muted = "#475262"
accent = "#196479"
play = "#1c1917"

[geometry]
radius_scale = 0.5

[tokens]
"card.border" = "#ffffff14"

[[variants]]
id = "frost"
name = "Frost"
[variants.palette.dark]
accent = "#88c0d0"
[variants.tokens]
"card.border" = "#88c0d040"

[[options]]
id = "loud"
label = "Loud"
type = "switch"
default = false
[options.on.palette.dark]
accent = "#ff2e97"
[options.on.tokens]
"card.border" = "#ff2e97ff"
"##;

    #[test]
    fn layers_in_order() {
        let p = pkg(THEME);
        let plain = resolve(&p, &ThemeOptionsState::default(), None);
        let dark = plain.dark.as_ref().unwrap();
        assert_eq!(dark.accent, Rgba8::rgb(0xa5, 0xdc, 0xeb), "the palette");
        assert_eq!(dark.play, dark.accent, "base: play is the accent");
        assert_eq!(dark.on_accent, Rgba8::BLACK, "base: what reads on the accent");
        assert_eq!(dark.token(TokenId::CardBorder), Rgba8 { r: 255, g: 255, b: 255, a: 0x14 }, "the theme's token");
        assert_eq!(dark.explicit_token(TokenId::PlayFill), None);
        assert_eq!(dark.token(TokenId::PlayFill), dark.play, "derived");
        assert_eq!(plain.options["loud"], Json::Bool(false));
        assert_eq!(plain.radius_px(RadiusExpr::Card), 7.);
        assert!(!plain.contrast_adjusted, "{plain:?}");
        let light = plain.light.as_ref().unwrap();
        assert_eq!(light.play_text, Rgba8::WHITE, "base: what reads on play");
        assert_eq!(light.bright, Rgba8::BLACK);

        let frost = ThemeOptionsState { variant: Some("frost".into()), options: BTreeMap::new() };
        let v = resolve(&p, &frost, None);
        let dark = v.dark.as_ref().unwrap();
        assert_eq!(dark.accent, Rgba8::rgb(0x88, 0xc0, 0xd0), "the variant");
        assert_eq!(dark.token(TokenId::CardBorder), Rgba8 { r: 0x88, g: 0xc0, b: 0xd0, a: 0x40 });
        assert_eq!(v.light.as_ref().unwrap().accent, Rgba8::rgb(0x19, 0x64, 0x79), "the light scheme untouched");

        let mut options = BTreeMap::new();
        options.insert("loud".to_owned(), Json::Bool(true));
        let loud = resolve(&p, &ThemeOptionsState { variant: Some("frost".into()), options }, None);
        let dark = loud.dark.as_ref().unwrap();
        assert_eq!(dark.accent, Rgba8::rgb(0xff, 0x2e, 0x97), "the option over the variant");
        assert_eq!(dark.token(TokenId::CardBorder), Rgba8::rgb(0xff, 0x2e, 0x97));
        assert!(dark.explicit[TokenId::CardBorder.index()]);
        let ctx = loud.eval_ctx(BaseScheme::Dark);
        assert_eq!(ctx.variant, Some("frost"));
    }

    #[test]
    fn choices_the_theme_does_not_have_are_set_aside() {
        let p = pkg(THEME);
        let mut options = BTreeMap::new();
        options.insert("loud".to_owned(), Json::String("yes".into()));
        options.insert("gone".to_owned(), Json::Bool(true));
        let r = resolve(&p, &ThemeOptionsState { variant: Some("missing".into()), options }, None);
        assert_eq!(r.variant, None);
        assert_eq!(r.options.len(), 1);
        assert_eq!(r.options["loud"], Json::Bool(false));
        assert_eq!(r.warnings.len(), 2, "{:?}", r.warnings);
    }

    #[test]
    fn contrast_is_made_readable() {
        let low = THEME
            .replace("muted = \"#9aa6b6\"", "muted = \"#30343c\"")
            .replace("\"card.border\" = \"#ffffff14\"", "\"play.text\" = \"#a5dcea\"");
        let r = resolve(&pkg(&low), &ThemeOptionsState::default(), None);
        let dark = r.dark.as_ref().unwrap();
        assert!(r.contrast_adjusted && dark.contrast_adjusted);
        assert!(contrast_of(dark.muted, dark.page) >= MIN_CONTRAST && contrast_of(dark.muted, dark.panel) >= MIN_CONTRAST);
        assert_eq!(dark.token(TokenId::PlayText), Rgba8::BLACK, "text on the play fill");
        assert!(!r.light.as_ref().unwrap().contrast_adjusted);
    }

    #[test]
    fn background_and_defaults() {
        let with_bg = THEME.replace("[geometry]", "[background]\nvignette = 0.4\nimage = \"images/bg.png\"\n\n[geometry]");
        let mut files = vec![(MANIFEST.to_owned(), with_bg.into_bytes())];
        files.push(("images/bg.png".to_owned(), crate::validate::tests::png(8, 8)));
        let p = assemble(files, "sha".into()).unwrap();
        let root = PathBuf::from("/data/extensions/themes/nord");
        let r = resolve(&p, &ThemeOptionsState::default(), Some(root.clone()));
        assert_eq!(r.background.image_path, Some(root.join("images").join("bg.png")));
        assert_eq!(r.background.vignette, 0.4);
        assert_eq!(r.glass.tint_dark, r.dark.as_ref().unwrap().panel);
        assert_eq!(r.glass.border_alpha, 0.12);
        assert!(r.layouts.get(LayoutTarget::Card).is_none());
        assert_eq!(r.scheme_or_base(BaseScheme::Light).scheme, BaseScheme::Light);
    }

    #[test]
    fn round_buttons_follow_the_scheme() {
        let pkg =
            crate::package::read(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/showcase/bento-grid"))).unwrap();
        let r = resolve(&pkg, &heronite_data::appearance::ThemeOptionsState::default(), None);
        let (dark, light) = (r.dark.as_ref().unwrap(), r.light.as_ref().unwrap());
        assert_eq!(dark.token(TokenId::RoundIcon), Rgba8::WHITE);
        assert_eq!(dark.token(TokenId::RoundFill), Rgba8::BLACK.with_alpha(0.4));
        // By day: the scheme's text on a faint wash of its ink, which shows
        // on a `$lift` tile too (not the tile's own colour).
        assert_eq!(light.token(TokenId::RoundIcon), light.text);
        assert_eq!(light.token(TokenId::RoundFill), light.ink.with_alpha(0.08));
        assert_ne!(light.token(TokenId::RoundFill).with_alpha(1.0), light.lift);
    }
}
