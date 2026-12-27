use std::collections::BTreeMap;

use heronite_data::appearance::{Corners, CoverHover, CoverLabel, Density};
use heronite_data::ui_state::{CollectionMode, DrawerMode, GridGap, GRID_COLUMNS};
use heronite_package::id::{check_text, https_url, valid_id};
use heronite_package::ui_parts::{self, Route, UiPart};
use serde_json::Value as Json;
use toml::{Table, Value};

use crate::layout::is_valid_ext_ident;
use crate::tokens::{parse_hex_rgba, Rgba8, TokenId};
use crate::translations::ThemeTranslations;
use crate::ThemeError;

/// The theme contract this build speaks.
pub const API_VERSION: u32 = 2;
/// The only kind of theme there is.
pub const KIND: &str = "desktop";

pub const MAX_NAME: usize = 40;
pub const MAX_AUTHOR: usize = 80;
pub const MAX_DESCRIPTION: usize = 300;
pub const MAX_LICENSE: usize = 64;
pub const MAX_TAGS: usize = 6;
pub const MAX_TAG: usize = 24;
pub const MAX_VARIANTS: usize = 16;
pub const MAX_OPTIONS: usize = 16;
pub const MAX_CHOICES: usize = 12;
pub const MAX_OPTION_LABEL: usize = 60;
pub const MAX_ICONS: usize = 64;
/// The most font files a theme may bring, all its fonts together.
pub const MAX_FONT_FILES: usize = 4;

/// The light or the dark side of a theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum BaseScheme {
    #[default]
    Dark,
    Light,
}

impl BaseScheme {
    pub const ALL: [BaseScheme; 2] = [BaseScheme::Dark, BaseScheme::Light];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }

    pub fn is_light(self) -> bool {
        self == Self::Light
    }
}

/// The colours of one scheme: six required, the rest derived when left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub page: Rgba8,
    pub panel: Rgba8,
    pub lift: Rgba8,
    pub text: Rgba8,
    pub muted: Rgba8,
    pub accent: Rgba8,
    pub on_accent: Option<Rgba8>,
    pub play: Option<Rgba8>,
    pub play_text: Option<Rgba8>,
    pub border: Option<Rgba8>,
    pub selection_ring: Option<Rgba8>,
    pub success: Option<Rgba8>,
    pub warning: Option<Rgba8>,
    pub danger: Option<Rgba8>,
}

/// Some colours of a scheme, laid over a [`ThemePalette`] (a variant's, an
/// option's).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PartialThemePalette {
    pub page: Option<Rgba8>,
    pub panel: Option<Rgba8>,
    pub lift: Option<Rgba8>,
    pub text: Option<Rgba8>,
    pub muted: Option<Rgba8>,
    pub accent: Option<Rgba8>,
    pub on_accent: Option<Rgba8>,
    pub play: Option<Rgba8>,
    pub play_text: Option<Rgba8>,
    pub border: Option<Rgba8>,
    pub selection_ring: Option<Rgba8>,
    pub success: Option<Rgba8>,
    pub warning: Option<Rgba8>,
    pub danger: Option<Rgba8>,
}

/// The colours a palette must name.
pub const PALETTE_REQUIRED: [&str; 6] = ["page", "panel", "lift", "text", "muted", "accent"];

impl PartialThemePalette {
    fn slot(&mut self, key: &str) -> Option<&mut Option<Rgba8>> {
        Some(match key {
            "page" => &mut self.page,
            "panel" => &mut self.panel,
            "lift" => &mut self.lift,
            "text" => &mut self.text,
            "muted" => &mut self.muted,
            "accent" => &mut self.accent,
            "on_accent" => &mut self.on_accent,
            "play" => &mut self.play,
            "play_text" => &mut self.play_text,
            "border" => &mut self.border,
            "selection_ring" => &mut self.selection_ring,
            "success" => &mut self.success,
            "warning" => &mut self.warning,
            "danger" => &mut self.danger,
            _ => return None,
        })
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// As a full palette, when it names the six required colours.
    pub fn complete(&self) -> Option<ThemePalette> {
        Some(ThemePalette {
            page: self.page?,
            panel: self.panel?,
            lift: self.lift?,
            text: self.text?,
            muted: self.muted?,
            accent: self.accent?,
            on_accent: self.on_accent,
            play: self.play,
            play_text: self.play_text,
            border: self.border,
            selection_ring: self.selection_ring,
            success: self.success,
            warning: self.warning,
            danger: self.danger,
        })
    }
}

impl ThemePalette {
    /// This palette with what `patch` names laid over it.
    pub fn patched(&self, patch: &PartialThemePalette) -> ThemePalette {
        let or = |p: Option<Rgba8>, c: Option<Rgba8>| p.or(c);
        ThemePalette {
            page: patch.page.unwrap_or(self.page),
            panel: patch.panel.unwrap_or(self.panel),
            lift: patch.lift.unwrap_or(self.lift),
            text: patch.text.unwrap_or(self.text),
            muted: patch.muted.unwrap_or(self.muted),
            accent: patch.accent.unwrap_or(self.accent),
            on_accent: or(patch.on_accent, self.on_accent),
            play: or(patch.play, self.play),
            play_text: or(patch.play_text, self.play_text),
            border: or(patch.border, self.border),
            selection_ring: or(patch.selection_ring, self.selection_ring),
            success: or(patch.success, self.success),
            warning: or(patch.warning, self.warning),
            danger: or(patch.danger, self.danger),
        }
    }

    /// The colour named `key` (`page`, `on_accent`...), when it is set.
    pub fn get(&self, key: &str) -> Option<Rgba8> {
        Some(match key {
            "page" => self.page,
            "panel" => self.panel,
            "lift" => self.lift,
            "text" => self.text,
            "muted" => self.muted,
            "accent" => self.accent,
            "on_accent" => return self.on_accent,
            "play" => return self.play,
            "play_text" => return self.play_text,
            "border" => return self.border,
            "selection_ring" => return self.selection_ring,
            "success" => return self.success,
            "warning" => return self.warning,
            "danger" => return self.danger,
            _ => return None,
        })
    }
}

/// One value per scheme (a palette, a variant's or an option's colours).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemeMap<T> {
    pub dark: Option<T>,
    pub light: Option<T>,
}

impl<T> Default for SchemeMap<T> {
    fn default() -> Self {
        Self { dark: None, light: None }
    }
}

impl<T> SchemeMap<T> {
    pub fn get(&self, scheme: BaseScheme) -> Option<&T> {
        match scheme {
            BaseScheme::Dark => self.dark.as_ref(),
            BaseScheme::Light => self.light.as_ref(),
        }
    }

    fn slot(&mut self, scheme: BaseScheme) -> &mut Option<T> {
        match scheme {
            BaseScheme::Dark => &mut self.dark,
            BaseScheme::Light => &mut self.light,
        }
    }

    pub fn schemes(&self) -> Vec<BaseScheme> {
        BaseScheme::ALL.into_iter().filter(|s| self.get(*s).is_some()).collect()
    }
}

/// `[glass]`: the frosted panels.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct GlassConfig {
    pub tint_dark: Option<Rgba8>,
    pub tint_light: Option<Rgba8>,
    /// 0..=0.5.
    pub border_alpha: Option<f32>,
    /// 0..=0.5.
    pub highlight_alpha: Option<f32>,
    /// 0..=0.9.
    pub shadow_alpha: Option<f32>,
    /// How much darker (positive) or lighter the art behind the glass is,
    /// -0.2..=0.3.
    pub art_dim_bias: Option<f32>,
    /// Tint opacity for layout glass at the default interface opacity.
    pub layout_opacity: Option<f32>,
}

/// `[geometry]`.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct GeometryConfig {
    /// Every radius of the interface times this, 0..=1.5 (0: square).
    pub radius_scale: Option<f32>,
    /// Corner radius of buttons, search and segmented controls, in logical px.
    pub control_radius: Option<f32>,
}

/// One font family a theme brings: its name (as the font files' own name
/// table says it) and its files (`fonts/...ttf` or `.otf`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontSpec {
    pub family: String,
    pub files: Vec<String>,
}

/// `[fonts]`: the interface's text (`ui`), titles (`display`) and figures
/// (`mono`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct FontsConfig {
    pub ui: Option<FontSpec>,
    pub display: Option<FontSpec>,
    pub mono: Option<FontSpec>,
}

impl FontsConfig {
    /// `(role, spec)` of each font set.
    pub fn specs(&self) -> Vec<(&'static str, &FontSpec)> {
        [("ui", &self.ui), ("display", &self.display), ("mono", &self.mono)]
            .into_iter()
            .filter_map(|(r, s)| Some((r, s.as_ref()?)))
            .collect()
    }

    /// Every font file named, each once.
    pub fn files(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for (_, spec) in self.specs() {
            for f in &spec.files {
                if !out.contains(&f.as_str()) {
                    out.push(f);
                }
            }
        }
        out
    }
}

/// `[background]`: the window's picture (`image`), the home page's
/// (`home`), the vignette over them and the gradient drawn without one.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct BackgroundConfig {
    /// `images/...`.
    pub image: Option<String>,
    /// `images/...`.
    pub home: Option<String>,
    /// 0..=1.
    pub vignette: Option<f32>,
    /// Degrees, 0..=360.
    pub gradient_angle: Option<f32>,
    /// 2 to 4 colours, or none.
    pub gradient_stops: Vec<Rgba8>,
}

/// `[look]`: how covers look, as Settings → Appearance would set it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LookPreset {
    pub cover_corners: Option<Corners>,
    pub density: Option<Density>,
    pub cover_hover: Option<CoverHover>,
    pub cover_label: Option<CoverLabel>,
    pub cover_stores: Option<bool>,
    pub cover_badges: Option<bool>,
}

/// `[start]`: the view a theme opens in when it is turned on. It is set
/// once, then the user's own choices stay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct StartView {
    /// The Collection mode, independent of the layout inside Focus.
    pub mode: Option<CollectionMode>,
    /// `list`: the Focus list as `"rows"` (`true`) or `"covers"` (`false`).
    pub rows: Option<bool>,
}

/// `[grid]`: optional grid column, gap and drawer policy suggested by a theme.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ThemeGridConfig {
    /// Fixed column count, `2..=16`, when set.
    pub columns: Option<u8>,
    /// `"tight"`, `"normal"`, or `"loose"`.
    pub gap: Option<String>,
    /// `"reflow"`, `"overlay"` or `"bar"`.
    pub drawer: Option<String>,
    /// Maximum width in logical pixels for the expanded bottom bar.
    pub expanded_width: Option<u16>,
}

/// `[extensions]`: extension compatibility and widget auto-placement settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeExtensionsConfig {
    pub supports: Vec<String>,
    pub auto_place: bool,
}

impl Default for ThemeExtensionsConfig {
    fn default() -> Self {
        Self { supports: Vec::new(), auto_place: true }
    }
}

/// `[interface]`: how the theme changes Heronite's own interface, beyond
/// its looks. Applies while the theme is active, whatever its variant and
/// options, and whether or not it has `layouts/`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeInterface {
    /// `hide`: the parts it hides, each once, in the manifest's order.
    pub hide: Vec<UiPart>,
    /// `tabs`: the pages of Heronite it puts in the header as tabs, each
    /// once, in the manifest's order (after the Collection's, which the app
    /// adds).
    pub tabs: Vec<Route>,
}

/// What a variant or an option's state changes: colours of a scheme and
/// tokens.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ThemePatch {
    pub palette: SchemeMap<PartialThemePalette>,
    pub tokens: BTreeMap<TokenId, Rgba8>,
}

impl ThemePatch {
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty() && self.palette.dark.is_none_or(|p| p.is_empty()) && self.palette.light.is_none_or(|p| p.is_empty())
    }
}

/// `[[variants]]`: another set of colours of the same theme.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantSpec {
    pub id: String,
    pub name: String,
    pub patch: ThemePatch,
}

/// One choice of a [`OptionSpec::Select`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectChoice {
    pub id: String,
    pub label: String,
    pub patch: Option<ThemePatch>,
}

/// `[[options]]`: a switch or a choice the user sets; its value is seen by
/// the layouts (`option.<id>`) and may change colours and tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionSpec {
    Switch { id: String, label: String, default: bool, on: Option<Box<ThemePatch>>, off: Option<Box<ThemePatch>> },
    Select { id: String, label: String, default: String, choices: Vec<SelectChoice> },
}

impl OptionSpec {
    pub fn id(&self) -> &str {
        match self {
            Self::Switch { id, .. } | Self::Select { id, .. } => id,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Switch { label, .. } | Self::Select { label, .. } => label,
        }
    }

    /// `"switch"` or `"select"`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Switch { .. } => "switch",
            Self::Select { .. } => "select",
        }
    }

    pub fn default_value(&self) -> Json {
        match self {
            Self::Switch { default, .. } => Json::Bool(*default),
            Self::Select { default, .. } => Json::String(default.clone()),
        }
    }

    /// The value in effect when the user saved `saved`: it when it is one
    /// this option takes (a boolean for a switch, a choice's id), else the
    /// default.
    pub fn value_of(&self, saved: Option<&Json>) -> Json {
        match (self, saved) {
            (Self::Switch { .. }, Some(Json::Bool(b))) => Json::Bool(*b),
            (Self::Select { choices, .. }, Some(Json::String(s))) if choices.iter().any(|c| c.id == *s) => Json::String(s.clone()),
            _ => self.default_value(),
        }
    }

    /// What `value` (see [`Self::value_of`]) changes.
    pub fn patch_for(&self, value: &Json) -> Option<&ThemePatch> {
        match self {
            Self::Switch { on, off, .. } => {
                if value.as_bool().unwrap_or(false) {
                    on.as_deref()
                } else {
                    off.as_deref()
                }
            }
            Self::Select { choices, .. } => choices.iter().find(|c| Some(c.id.as_str()) == value.as_str())?.patch.as_ref(),
        }
    }
}

/// `theme.toml`, read and checked.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeManifest {
    pub id: String,
    pub name: String,
    pub version: semver::Version,
    pub api: u32,
    pub kind: String,
    pub author: String,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub description: String,
    pub tags: Vec<String>,
    /// The scheme shown first.
    pub base: BaseScheme,
    /// The schemes it has a palette for (`base` among them).
    pub schemes: Vec<BaseScheme>,
    pub palette: SchemeMap<ThemePalette>,
    pub glass: GlassConfig,
    pub geometry: GeometryConfig,
    pub fonts: FontsConfig,
    pub tokens: BTreeMap<TokenId, Rgba8>,
    pub background: BackgroundConfig,
    /// Icon name (snake_case) → `icons/<file>.svg`.
    pub icons: BTreeMap<String, String>,
    pub look: LookPreset,
    pub start: StartView,
    pub grid: ThemeGridConfig,
    pub extensions: ThemeExtensionsConfig,
    pub interface: ThemeInterface,
    pub translations: ThemeTranslations,
    pub variants: Vec<VariantSpec>,
    pub options: Vec<OptionSpec>,
}

impl ThemeManifest {
    /// Reads `theme.toml`; the keys left out are logged.
    pub fn parse(text: &str) -> Result<Self, ThemeError> {
        let (manifest, warnings) = Self::parse_with_warnings(text)?;
        for w in &warnings {
            log::warn!("theme.toml of {}: {}", manifest.id, heronite_package::id::one_line(w));
        }
        Ok(manifest)
    }

    /// Reads `theme.toml`, and says what was left out (unknown keys).
    pub fn parse_with_warnings(text: &str) -> Result<(Self, Vec<String>), ThemeError> {
        let table: Table = text.parse().map_err(|e: toml::de::Error| bad(e.message().to_owned()))?;
        let mut r = Reader { warnings: Vec::new() };
        let m = r.manifest(&table)?;
        Ok((m, r.warnings))
    }

    pub fn has_scheme(&self, scheme: BaseScheme) -> bool {
        self.schemes.contains(&scheme)
    }

    pub fn variant(&self, id: &str) -> Option<&VariantSpec> {
        self.variants.iter().find(|v| v.id == id)
    }

    pub fn option(&self, id: &str) -> Option<&OptionSpec> {
        self.options.iter().find(|o| o.id() == id)
    }

    /// Whether this build can use it.
    pub fn supported(&self) -> bool {
        self.api <= API_VERSION && self.kind == KIND
    }
}

/// Whether `id` names an option: snake_case, a letter first, 1 to 40
/// characters.
pub fn valid_option_id(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && id.as_bytes()[0].is_ascii_lowercase()
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Whether `name` is an icon's name: snake_case, a letter first.
pub fn valid_icon_name(name: &str) -> bool {
    valid_option_id(name)
}

/// Whether `tag` is a short lowercase word (`[a-z0-9-]`, dashes between).
pub fn valid_tag(tag: &str) -> bool {
    (1..=MAX_TAG).contains(&tag.len())
        && tag.split('-').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

fn bad(msg: impl Into<String>) -> ThemeError {
    ThemeError::Manifest(msg.into())
}

const TOP_KEYS: &[&str] = &[
    "id",
    "name",
    "version",
    "api",
    "kind",
    "author",
    "license",
    "homepage",
    "description",
    "tags",
    "base",
    "schemes",
    "palette",
    "glass",
    "geometry",
    "fonts",
    "tokens",
    "background",
    "icons",
    "look",
    "start",
    "grid",
    "extensions",
    "interface",
    "translations",
    "variants",
    "options",
];

struct Reader {
    warnings: Vec<String>,
}

fn type_name(v: &Value) -> &'static str {
    v.type_str()
}

fn as_str<'v>(v: &'v Value, at: &str) -> Result<&'v str, ThemeError> {
    v.as_str().ok_or_else(|| bad(format!("{at} must be text, not {}", type_name(v))))
}

fn as_table<'v>(v: &'v Value, at: &str) -> Result<&'v Table, ThemeError> {
    v.as_table().ok_or_else(|| bad(format!("{at} must be a table, not {}", type_name(v))))
}

fn as_number(v: &Value, at: &str) -> Result<f64, ThemeError> {
    match v {
        Value::Integer(i) => Ok(*i as f64),
        Value::Float(f) if f.is_finite() => Ok(*f),
        _ => Err(bad(format!("{at} must be a number"))),
    }
}

fn in_range(v: &Value, at: &str, low: f32, high: f32) -> Result<f32, ThemeError> {
    let n = as_number(v, at)?;
    if !(low as f64..=high as f64).contains(&n) {
        return Err(bad(format!("{at} is {n}; it must be from {low} to {high}")));
    }
    Ok(n as f32)
}

fn as_bool(v: &Value, at: &str) -> Result<bool, ThemeError> {
    v.as_bool().ok_or_else(|| bad(format!("{at} must be true or false")))
}

fn color(v: &Value, at: &str, alpha: bool) -> Result<Rgba8, ThemeError> {
    let s = as_str(v, at)?;
    let what = if alpha { "#rrggbb or #rrggbbaa" } else { "#rrggbb" };
    let c = parse_hex_rgba(s).ok_or_else(|| bad(format!("{at}: \"{s}\" is not a {what} colour")))?;
    if !alpha && s.len() == 9 {
        return Err(bad(format!("{at}: \"{s}\" must be opaque (#rrggbb)")));
    }
    Ok(c)
}

fn text(v: &Value, at: &str, max: usize, newlines: bool) -> Result<String, ThemeError> {
    let s = as_str(v, at)?.trim().to_owned();
    check_text(at, &s, max, newlines).map_err(bad)?;
    Ok(s)
}

impl Reader {
    fn unknown(&mut self, t: &Table, at: &str, known: &[&str]) {
        for key in t.keys().filter(|k| !known.contains(&k.as_str())) {
            let place = if at.is_empty() { key.clone() } else { format!("{at}.{key}") };
            self.warnings.push(format!("unknown key {place} left out"));
        }
    }

    fn manifest(&mut self, t: &Table) -> Result<ThemeManifest, ThemeError> {
        self.unknown(t, "", TOP_KEYS);
        let req = |key: &str| t.get(key).ok_or_else(|| bad(format!("{key} is missing")));
        let id = as_str(req("id")?, "id")?.to_owned();
        if !valid_id(&id) {
            return Err(bad(format!("id \"{id}\" is not valid (2 to 40 lowercase letters and digits, single dashes between)")));
        }
        let api = match req("api")? {
            Value::Integer(n) if *n >= 1 && *n <= u32::MAX as i64 => *n as u32,
            _ => return Err(bad("api must be a whole number from 1")),
        };
        if api > API_VERSION {
            return Err(ThemeError::NewerApi(api));
        }
        let kind = as_str(req("kind")?, "kind")?.to_owned();
        if kind != KIND {
            return Err(bad(format!("kind must be \"{KIND}\", not \"{kind}\"")));
        }
        let name = text(req("name")?, "name", MAX_NAME, false)?;
        let author = text(req("author")?, "author", MAX_AUTHOR, false)?;
        let description = text(req("description")?, "description", MAX_DESCRIPTION, true)?;
        let version_text = as_str(req("version")?, "version")?;
        let version = semver::Version::parse(version_text).map_err(|e| bad(format!("version \"{version_text}\" is not semver: {e}")))?;
        let license = t.get("license").map(|v| text(v, "license", MAX_LICENSE, false)).transpose()?;
        let homepage = match t.get("homepage") {
            None => None,
            Some(v) => {
                let s = as_str(v, "homepage")?.trim().to_owned();
                if !https_url(&s) {
                    return Err(bad(format!("homepage \"{s}\" is not an https address")));
                }
                Some(s)
            }
        };
        let tags = match t.get("tags") {
            None => Vec::new(),
            Some(Value::Array(items)) => {
                if items.len() > MAX_TAGS {
                    return Err(bad(format!("tags: at most {MAX_TAGS}")));
                }
                let mut tags: Vec<String> = Vec::new();
                for v in items {
                    let tag = as_str(v, "tags")?;
                    if !valid_tag(tag) {
                        return Err(bad(format!("tag \"{tag}\" must be a short [a-z0-9-] word")));
                    }
                    if !tags.iter().any(|t| t == tag) {
                        tags.push(tag.to_owned());
                    }
                }
                tags
            }
            Some(_) => return Err(bad("tags must be a list of words")),
        };
        let base = match t.get("base") {
            None => BaseScheme::Dark,
            Some(v) => {
                let s = as_str(v, "base")?;
                BaseScheme::parse(s).ok_or_else(|| bad(format!("base must be \"dark\" or \"light\", not \"{s}\"")))?
            }
        };
        let schemes = match t.get("schemes") {
            None => vec![base],
            Some(Value::Array(items)) if !items.is_empty() => {
                let mut out = Vec::new();
                for v in items {
                    let s = as_str(v, "schemes")?;
                    let scheme = BaseScheme::parse(s).ok_or_else(|| bad(format!("schemes: \"{s}\" is not dark or light")))?;
                    if out.contains(&scheme) {
                        return Err(bad(format!("schemes names {s} twice")));
                    }
                    out.push(scheme);
                }
                out
            }
            Some(_) => return Err(bad("schemes must list \"dark\" and/or \"light\"")),
        };
        if !schemes.contains(&base) {
            return Err(bad(format!("base \"{}\" must be one of its schemes", base.as_str())));
        }

        let mut palette = SchemeMap::default();
        let palettes = match t.get("palette") {
            Some(v) => as_table(v, "palette")?.clone(),
            None => Table::new(),
        };
        for (key, v) in &palettes {
            let scheme = BaseScheme::parse(key).ok_or_else(|| bad(format!("palette.{key} is not a scheme")))?;
            if !schemes.contains(&scheme) {
                return Err(bad(format!("palette.{key}: the theme does not list the {key} scheme")));
            }
            let at = format!("palette.{key}");
            let table = as_table(v, &at)?;
            let partial = self.partial_palette(table, &at)?;
            let full = partial.complete().ok_or_else(|| {
                let missing: Vec<&str> = PALETTE_REQUIRED.iter().copied().filter(|k| !table.contains_key(*k)).collect();
                bad(format!("{at}: missing {}", missing.join(", ")))
            })?;
            *palette.slot(scheme) = Some(full);
        }
        for s in &schemes {
            if palette.get(*s).is_none() {
                return Err(bad(format!("[palette.{}] is missing", s.as_str())));
            }
        }

        let glass = match t.get("glass") {
            Some(v) => {
                let g = as_table(v, "glass")?;
                if api < 2 && g.contains_key("layout_opacity") {
                    return Err(bad("glass.layout_opacity needs api = 2"));
                }
                self.glass(g)?
            }
            None => GlassConfig::default(),
        };
        let geometry = match t.get("geometry") {
            Some(v) => {
                let g = as_table(v, "geometry")?;
                self.unknown(g, "geometry", &["radius_scale", "control_radius"]);
                if api < 2 && g.contains_key("control_radius") {
                    return Err(bad("geometry.control_radius needs api = 2"));
                }
                GeometryConfig {
                    radius_scale: g.get("radius_scale").map(|v| in_range(v, "geometry.radius_scale", 0., 1.5)).transpose()?,
                    control_radius: g.get("control_radius").map(|v| in_range(v, "geometry.control_radius", 0., 24.)).transpose()?,
                }
            }
            None => GeometryConfig::default(),
        };
        let fonts = match t.get("fonts") {
            Some(v) => self.fonts(as_table(v, "fonts")?)?,
            None => FontsConfig::default(),
        };
        let tokens = match t.get("tokens") {
            Some(v) => self.tokens(as_table(v, "tokens")?, "tokens")?,
            None => BTreeMap::new(),
        };
        let background = match t.get("background") {
            Some(v) => self.background(as_table(v, "background")?)?,
            None => BackgroundConfig::default(),
        };
        let icons = match t.get("icons") {
            Some(v) => {
                let table = as_table(v, "icons")?;
                if table.len() > MAX_ICONS {
                    return Err(bad(format!("icons: at most {MAX_ICONS}")));
                }
                let mut icons = BTreeMap::new();
                for (name, v) in table {
                    if !valid_icon_name(name) {
                        return Err(bad(format!("icons: \"{name}\" must be a snake_case name")));
                    }
                    let at = format!("icons.{name}");
                    let rel = as_str(v, &at)?;
                    if !asset_path(rel, "icons/", &["svg"]) {
                        return Err(bad(format!("{at}: \"{rel}\" is not an .svg file under icons/")));
                    }
                    icons.insert(name.clone(), rel.to_owned());
                }
                icons
            }
            None => BTreeMap::new(),
        };
        let look = match t.get("look") {
            Some(v) => self.look(as_table(v, "look")?)?,
            None => LookPreset::default(),
        };
        let start = match t.get("start") {
            Some(v) => self.start(as_table(v, "start")?)?,
            None => StartView::default(),
        };
        let grid = match t.get("grid") {
            Some(v) => self.grid(as_table(v, "grid")?, api)?,
            None => ThemeGridConfig::default(),
        };
        let extensions = match t.get("extensions") {
            Some(v) => self.extensions(as_table(v, "extensions")?)?,
            None => ThemeExtensionsConfig::default(),
        };
        let interface = match t.get("interface") {
            Some(v) => self.interface(as_table(v, "interface")?)?,
            None => ThemeInterface::default(),
        };

        let translations = match t.get("translations") {
            Some(_) if api < 2 => return Err(bad("translations requires api = 2")),
            Some(v) => ThemeTranslations::parse(as_table(v, "translations")?)?,
            None => ThemeTranslations::default(),
        };

        let variants = match t.get("variants") {
            None => Vec::new(),
            Some(Value::Array(items)) => {
                if items.len() > MAX_VARIANTS {
                    return Err(bad(format!("variants: at most {MAX_VARIANTS}")));
                }
                let mut out: Vec<VariantSpec> = Vec::new();
                for (i, v) in items.iter().enumerate() {
                    let variant = self.variant(as_table(v, &format!("variants[{i}]"))?, i, &schemes)?;
                    if out.iter().any(|o| o.id == variant.id) {
                        return Err(bad(format!("variant \"{}\" is given twice", variant.id)));
                    }
                    out.push(variant);
                }
                out
            }
            Some(_) => return Err(bad("variants must be [[variants]] tables")),
        };
        let options = match t.get("options") {
            None => Vec::new(),
            Some(Value::Array(items)) => {
                if items.len() > MAX_OPTIONS {
                    return Err(bad(format!("options: at most {MAX_OPTIONS}")));
                }
                let mut out: Vec<OptionSpec> = Vec::new();
                for (i, v) in items.iter().enumerate() {
                    let option = self.option(as_table(v, &format!("options[{i}]"))?, i, &schemes)?;
                    if out.iter().any(|o| o.id() == option.id()) {
                        return Err(bad(format!("option \"{}\" is given twice", option.id())));
                    }
                    out.push(option);
                }
                out
            }
            Some(_) => return Err(bad("options must be [[options]] tables")),
        };

        Ok(ThemeManifest {
            id,
            name,
            version,
            api,
            kind,
            author,
            license,
            homepage,
            description,
            tags,
            base,
            schemes,
            palette,
            glass,
            geometry,
            fonts,
            tokens,
            background,
            icons,
            look,
            start,
            grid,
            extensions,
            interface,
            translations,
            variants,
            options,
        })
    }

    fn partial_palette(&mut self, t: &Table, at: &str) -> Result<PartialThemePalette, ThemeError> {
        let mut p = PartialThemePalette::default();
        for (key, v) in t {
            match p.slot(key) {
                Some(slot) => *slot = Some(color(v, &format!("{at}.{key}"), false)?),
                None => self.warnings.push(format!("unknown colour {at}.{key} left out")),
            }
        }
        Ok(p)
    }

    fn tokens(&mut self, t: &Table, at: &str) -> Result<BTreeMap<TokenId, Rgba8>, ThemeError> {
        let mut out = BTreeMap::new();
        for (key, v) in t {
            match TokenId::parse(key) {
                Some(token) => {
                    out.insert(token, color(v, &format!("{at}.\"{key}\""), true)?);
                }
                None => {
                    let hint = if v.is_table() { " (quote dotted names: \"play.fill\" = ...)" } else { "" };
                    self.warnings.push(format!("unknown token {at}.{key} left out{hint}"));
                }
            }
        }
        Ok(out)
    }

    fn patch(&mut self, t: &Table, at: &str, schemes: &[BaseScheme], extra_known: &[&str]) -> Result<ThemePatch, ThemeError> {
        let mut known = vec!["palette", "tokens"];
        known.extend_from_slice(extra_known);
        self.unknown(t, at, &known);
        let mut patch = ThemePatch::default();
        if let Some(v) = t.get("palette") {
            let at_p = format!("{at}.palette");
            for (key, v) in as_table(v, &at_p)? {
                let scheme = BaseScheme::parse(key).ok_or_else(|| bad(format!("{at_p}.{key} is not a scheme")))?;
                if !schemes.contains(&scheme) {
                    return Err(bad(format!("{at_p}.{key}: the theme has no {key} scheme")));
                }
                let here = format!("{at_p}.{key}");
                *patch.palette.slot(scheme) = Some(self.partial_palette(as_table(v, &here)?, &here)?);
            }
        }
        if let Some(v) = t.get("tokens") {
            let here = format!("{at}.tokens");
            patch.tokens = self.tokens(as_table(v, &here)?, &here)?;
        }
        Ok(patch)
    }

    fn variant(&mut self, t: &Table, i: usize, schemes: &[BaseScheme]) -> Result<VariantSpec, ThemeError> {
        let at = format!("variants[{i}]");
        let id = as_str(t.get("id").ok_or_else(|| bad(format!("{at}.id is missing")))?, &format!("{at}.id"))?.to_owned();
        if !valid_id(&id) {
            return Err(bad(format!("{at}: id \"{id}\" is not valid")));
        }
        let at = format!("variant {id}");
        let name = text(t.get("name").ok_or_else(|| bad(format!("{at}: name is missing")))?, &format!("{at}.name"), MAX_NAME, false)?;
        let patch = self.patch(t, &at, schemes, &["id", "name"])?;
        Ok(VariantSpec { id, name, patch })
    }

    fn option(&mut self, t: &Table, i: usize, schemes: &[BaseScheme]) -> Result<OptionSpec, ThemeError> {
        let at = format!("options[{i}]");
        let id = as_str(t.get("id").ok_or_else(|| bad(format!("{at}.id is missing")))?, &format!("{at}.id"))?.to_owned();
        if !valid_option_id(&id) {
            return Err(bad(format!("{at}: id \"{id}\" must be snake_case, a letter first, up to 40 characters")));
        }
        let at = format!("option {id}");
        let label =
            text(t.get("label").ok_or_else(|| bad(format!("{at}: label is missing")))?, &format!("{at}.label"), MAX_OPTION_LABEL, false)?;
        let kind = match t.get("type") {
            Some(v) => as_str(v, &format!("{at}.type"))?,
            None => return Err(bad(format!("{at}: type is missing (\"switch\" or \"select\")"))),
        };
        let default = t.get("default").ok_or_else(|| bad(format!("{at}: default is missing")))?;
        match kind {
            "switch" => {
                self.unknown(t, &at, &["id", "label", "type", "default", "on", "off"]);
                let default = as_bool(default, &format!("{at}.default"))?;
                let mut state = |key: &str| -> Result<Option<Box<ThemePatch>>, ThemeError> {
                    match t.get(key) {
                        None => Ok(None),
                        Some(v) => {
                            let here = format!("{at}.{key}");
                            Ok(Some(Box::new(self.patch(as_table(v, &here)?, &here, schemes, &[])?)))
                        }
                    }
                };
                let on = state("on")?;
                let off = state("off")?;
                Ok(OptionSpec::Switch { id, label, default, on, off })
            }
            "select" => {
                self.unknown(t, &at, &["id", "label", "type", "default", "choices"]);
                let default = as_str(default, &format!("{at}.default"))?.to_owned();
                let items = match t.get("choices") {
                    Some(Value::Array(items)) if (2..=MAX_CHOICES).contains(&items.len()) => items,
                    _ => return Err(bad(format!("{at}: choices must list 2 to {MAX_CHOICES} [[options.choices]]"))),
                };
                let mut choices: Vec<SelectChoice> = Vec::new();
                for (j, v) in items.iter().enumerate() {
                    let here = format!("{at}.choices[{j}]");
                    let c = as_table(v, &here)?;
                    let cid = as_str(c.get("id").ok_or_else(|| bad(format!("{here}.id is missing")))?, &here)?.to_owned();
                    if !valid_option_id(&cid) || choices.iter().any(|o| o.id == cid) {
                        return Err(bad(format!("{here}: id \"{cid}\" must be a unique snake_case name")));
                    }
                    let clabel = text(
                        c.get("label").ok_or_else(|| bad(format!("{here}.label is missing")))?,
                        &format!("{here}.label"),
                        MAX_OPTION_LABEL,
                        false,
                    )?;
                    let patch = self.patch(c, &here, schemes, &["id", "label"])?;
                    let patch = (!patch.is_empty()).then_some(patch);
                    choices.push(SelectChoice { id: cid, label: clabel, patch });
                }
                if !choices.iter().any(|c| c.id == default) {
                    return Err(bad(format!("{at}: default \"{default}\" is not one of its choices")));
                }
                Ok(OptionSpec::Select { id, label, default, choices })
            }
            other => Err(bad(format!("{at}: type \"{other}\" is not \"switch\" or \"select\""))),
        }
    }

    fn glass(&mut self, t: &Table) -> Result<GlassConfig, ThemeError> {
        self.unknown(
            t,
            "glass",
            &["tint_dark", "tint_light", "border_alpha", "highlight_alpha", "shadow_alpha", "art_dim_bias", "layout_opacity"],
        );
        let num = |key: &str, low: f32, high: f32| t.get(key).map(|v| in_range(v, &format!("glass.{key}"), low, high)).transpose();
        let tint = |key: &str| t.get(key).map(|v| color(v, &format!("glass.{key}"), false)).transpose();
        Ok(GlassConfig {
            tint_dark: tint("tint_dark")?,
            tint_light: tint("tint_light")?,
            border_alpha: num("border_alpha", 0., 0.5)?,
            highlight_alpha: num("highlight_alpha", 0., 0.5)?,
            shadow_alpha: num("shadow_alpha", 0., 0.9)?,
            art_dim_bias: num("art_dim_bias", -0.2, 0.3)?,
            layout_opacity: num("layout_opacity", 0.25, 1.)?,
        })
    }

    fn fonts(&mut self, t: &Table) -> Result<FontsConfig, ThemeError> {
        self.unknown(t, "fonts", &["ui", "display", "mono"]);
        let mut spec = |role: &str| -> Result<Option<FontSpec>, ThemeError> {
            let Some(v) = t.get(role) else { return Ok(None) };
            let at = format!("fonts.{role}");
            let f = as_table(v, &at)?;
            self.unknown(f, &at, &["family", "file", "files"]);
            let family = text(f.get("family").ok_or_else(|| bad(format!("{at}.family is missing")))?, &format!("{at}.family"), 64, false)?;
            let mut files: Vec<String> = Vec::new();
            if let Some(v) = f.get("file") {
                files.push(as_str(v, &format!("{at}.file"))?.to_owned());
            }
            match f.get("files") {
                None => {}
                Some(Value::Array(items)) => {
                    for v in items {
                        files.push(as_str(v, &format!("{at}.files"))?.to_owned());
                    }
                }
                Some(_) => return Err(bad(format!("{at}.files must be a list of paths"))),
            }
            if files.is_empty() {
                return Err(bad(format!("{at}: names no file (file = \"fonts/....ttf\")")));
            }
            for rel in &files {
                if !asset_path(rel, "fonts/", &["ttf", "otf"]) {
                    return Err(bad(format!("{at}: \"{rel}\" is not a .ttf or .otf file under fonts/")));
                }
            }
            files.dedup();
            Ok(Some(FontSpec { family, files }))
        };
        let fonts = FontsConfig { ui: spec("ui")?, display: spec("display")?, mono: spec("mono")? };
        if fonts.files().len() > MAX_FONT_FILES {
            return Err(bad(format!("fonts: at most {MAX_FONT_FILES} files")));
        }
        Ok(fonts)
    }

    fn background(&mut self, t: &Table) -> Result<BackgroundConfig, ThemeError> {
        self.unknown(t, "background", &["image", "home", "vignette", "gradient_angle", "gradient_stops"]);
        let image = |key: &str| -> Result<Option<String>, ThemeError> {
            let Some(v) = t.get(key) else { return Ok(None) };
            let rel = as_str(v, &format!("background.{key}"))?;
            if !asset_path(rel, "images/", IMAGE_EXTENSIONS) {
                return Err(bad(format!("background.{key}: \"{rel}\" is not a picture under images/")));
            }
            Ok(Some(rel.to_owned()))
        };
        let gradient_stops = match t.get("gradient_stops") {
            None => Vec::new(),
            Some(Value::Array(items)) if (2..=4).contains(&items.len()) => {
                items.iter().map(|v| color(v, "background.gradient_stops", true)).collect::<Result<_, _>>()?
            }
            Some(_) => return Err(bad("background.gradient_stops must list 2 to 4 colours")),
        };
        Ok(BackgroundConfig {
            image: image("image")?,
            home: image("home")?,
            vignette: t.get("vignette").map(|v| in_range(v, "background.vignette", 0., 1.)).transpose()?,
            gradient_angle: t.get("gradient_angle").map(|v| in_range(v, "background.gradient_angle", 0., 360.)).transpose()?,
            gradient_stops,
        })
    }

    fn start(&mut self, t: &Table) -> Result<StartView, ThemeError> {
        self.unknown(t, "start", &["view", "list"]);
        let mode = match t.get("view").map(|v| as_str(v, "start.view")).transpose()? {
            None => None,
            Some("focus") => Some(CollectionMode::Focus),
            Some("grid") => Some(CollectionMode::Grid),
            Some("list") => Some(CollectionMode::List),
            Some(s) => return Err(bad(format!("invalid start.view \"{s}\" (expected focus, grid or list)"))),
        };
        let rows = match t.get("list").map(|v| as_str(v, "start.list")).transpose()? {
            None => None,
            Some("covers") => Some(false),
            Some("rows") => Some(true),
            Some(s) => return Err(bad(format!("invalid start.list \"{s}\" (expected covers or rows)"))),
        };
        Ok(StartView { mode, rows })
    }

    fn grid(&mut self, t: &Table, api: u32) -> Result<ThemeGridConfig, ThemeError> {
        self.unknown(t, "grid", &["columns", "gap", "drawer", "expanded_width"]);
        let expanded_width = match t.get("expanded_width") {
            None => None,
            Some(_) if api < 2 => return Err(bad("grid.expanded_width needs api = 2")),
            Some(Value::Integer(n)) if (480..=1600).contains(n) => Some(*n as u16),
            Some(_) => return Err(bad("grid.expanded_width must be a whole number from 480 to 1600")),
        };
        let columns = match t.get("columns") {
            None => None,
            Some(Value::Integer(n)) if (i64::from(GRID_COLUMNS.0)..=i64::from(GRID_COLUMNS.1)).contains(n) => Some(*n as u8),
            Some(_) => return Err(bad(format!("grid.columns must be a whole number from {} to {}", GRID_COLUMNS.0, GRID_COLUMNS.1))),
        };
        let gap = match t.get("gap") {
            None => None,
            Some(v) => {
                let s = as_str(v, "grid.gap")?;
                if GridGap::parse(s).is_none() {
                    let names: Vec<&str> = GridGap::ALL.iter().map(|g| g.as_str()).collect();
                    return Err(bad(format!("grid.gap = \"{s}\"; one of {}", names.join(", "))));
                }
                Some(s.to_owned())
            }
        };
        let drawer = match t.get("drawer") {
            None => None,
            Some(v) => {
                let s = as_str(v, "grid.drawer")?;
                if DrawerMode::parse(s).is_none() {
                    let names: Vec<&str> = DrawerMode::ALL.iter().map(|m| m.as_str()).collect();
                    return Err(bad(format!("grid.drawer = \"{s}\"; one of {}", names.join(", "))));
                }
                Some(s.to_owned())
            }
        };
        Ok(ThemeGridConfig { columns, gap, drawer, expanded_width })
    }

    fn extensions(&mut self, t: &Table) -> Result<ThemeExtensionsConfig, ThemeError> {
        self.unknown(t, "extensions", &["supports", "auto_place"]);
        let supports = match t.get("supports") {
            None => Vec::new(),
            Some(Value::Array(items)) => {
                if items.len() > 64 {
                    return Err(bad("extensions.supports: at most 64 entries"));
                }
                let mut out: Vec<String> = Vec::new();
                for v in items {
                    let id = as_str(v, "extensions.supports")?;
                    if !is_valid_ext_ident(id) {
                        return Err(bad(format!("extensions.supports: \"{id}\" is not a valid extension id")));
                    }
                    if !out.iter().any(|existing| existing == id) {
                        out.push(id.to_owned());
                    }
                }
                out
            }
            Some(_) => return Err(bad("extensions.supports must be a list of extension ids")),
        };
        let auto_place = match t.get("auto_place") {
            None => true,
            Some(v) => as_bool(v, "extensions.auto_place")?,
        };
        Ok(ThemeExtensionsConfig { supports, auto_place })
    }

    fn interface(&mut self, t: &Table) -> Result<ThemeInterface, ThemeError> {
        self.unknown(t, "interface", &["hide", "tabs"]);
        let hide = match t.get("hide") {
            None => Vec::new(),
            Some(Value::Array(items)) => {
                let mut out: Vec<UiPart> = Vec::new();
                for v in items {
                    let id = as_str(v, "interface.hide")?;
                    let part = ui_parts::check(id).map_err(|e| bad(format!("interface.hide: {}", heronite_package::id::one_line(&e))))?;
                    if !out.contains(&part) {
                        out.push(part);
                    }
                }
                out
            }
            Some(_) => return Err(bad("interface.hide must be a list of parts (\"action.play\", \"game.overview\", ...)")),
        };
        let tabs = match t.get("tabs") {
            None => Vec::new(),
            Some(Value::Array(items)) => {
                let mut out: Vec<Route> = Vec::new();
                for v in items {
                    let id = as_str(v, "interface.tabs")?;
                    if id.starts_with(ui_parts::EXT_ROUTE_PREFIX) {
                        return Err(bad(format!(
                            "interface.tabs: \"{}\" is an extension's page; a theme names only pages of Heronite ({})",
                            heronite_package::id::one_line(id),
                            ui_parts::tab_routes()
                        )));
                    }
                    let route =
                        ui_parts::check_tab(id).map_err(|e| bad(format!("interface.tabs: {}", heronite_package::id::one_line(&e))))?;
                    if !out.contains(&route) {
                        out.push(route);
                    }
                }
                out
            }
            Some(_) => return Err(bad("interface.tabs must be a list of pages (\"downloads\", \"stats\", ...)")),
        };
        Ok(ThemeInterface { hide, tabs })
    }

    fn look(&mut self, t: &Table) -> Result<LookPreset, ThemeError> {
        self.unknown(t, "look", &["cover_corners", "density", "cover_hover", "cover_label", "cover_stores", "cover_badges"]);
        fn pick<T: Copy>(
            t: &Table,
            key: &str,
            parse: fn(&str) -> Option<T>,
            all: &[T],
            name: fn(T) -> &'static str,
        ) -> Result<Option<T>, ThemeError> {
            let Some(v) = t.get(key) else { return Ok(None) };
            let s = as_str(v, &format!("look.{key}"))?;
            match parse(s) {
                Some(x) => Ok(Some(x)),
                None => {
                    let names: Vec<&str> = all.iter().map(|x| name(*x)).collect();
                    Err(bad(format!("look.{key} = \"{s}\"; one of {}", names.join(", "))))
                }
            }
        }
        let flag = |key: &str| t.get(key).map(|v| as_bool(v, &format!("look.{key}"))).transpose();
        Ok(LookPreset {
            cover_corners: pick(t, "cover_corners", Corners::parse, Corners::ALL, Corners::as_str)?,
            density: pick(t, "density", Density::parse, Density::ALL, Density::as_str)?,
            cover_hover: pick(t, "cover_hover", CoverHover::parse, CoverHover::ALL, CoverHover::as_str)?,
            cover_label: pick(t, "cover_label", CoverLabel::parse, CoverLabel::ALL, CoverLabel::as_str)?,
            cover_stores: flag("cover_stores")?,
            cover_badges: flag("cover_badges")?,
        })
    }
}

/// The extensions of a picture a theme may bring.
pub const IMAGE_EXTENSIONS: &[&str] = &["webp", "png", "jpg", "jpeg"];

/// Whether `rel` is one plain file (`[A-Za-z0-9_.-]`, not hidden) right
/// under `dir` (`icons/`), with one of `extensions` (lowercase).
pub fn asset_path(rel: &str, dir: &str, extensions: &[&str]) -> bool {
    let Some(name) = rel.strip_prefix(dir) else { return false };
    let Some((stem, ext)) = name.rsplit_once('.') else { return false };
    !stem.is_empty()
        && name.len() <= 96
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        && extensions.contains(&ext.to_ascii_lowercase().as_str())
        && !heronite_package::id::is_windows_reserved(name)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const MINIMAL: &str = r##"
id = "nord"
name = "Nord"
version = "1.0.0"
api = 1
kind = "desktop"
author = "Me"
description = "Cold."

[palette.dark]
page = "#07090c"
panel = "#161b24"
lift = "#2c3340"
text = "#e8edf4"
muted = "#9aa6b6"
accent = "#a5dceb"
"##;

    fn parse(text: &str) -> Result<ThemeManifest, ThemeError> {
        ThemeManifest::parse(text)
    }

    fn with(extra: &str) -> String {
        format!("{MINIMAL}\n{extra}")
    }

    #[test]
    fn required_keys_and_values() {
        for key in ["id", "name", "version", "api", "kind", "author", "description"] {
            let text: String = MINIMAL.lines().filter(|l| !l.starts_with(&format!("{key} "))).collect::<Vec<_>>().join("\n");
            assert!(matches!(parse(&text), Err(ThemeError::Manifest(m)) if m.contains(key)), "{key}");
        }
        assert!(parse(&MINIMAL.replace("\"nord\"", "\"Nord\"")).is_err());
        assert!(parse(&MINIMAL.replace("\"1.0.0\"", "\"1.0\"")).is_err());
        assert!(parse(&MINIMAL.replace("\"desktop\"", "\"console\"")).is_err());
        assert!(parse(&MINIMAL.replace("name = \"Nord\"", "name = \"a\u{202e}b\"")).is_err());
        assert!(parse(&MINIMAL.replace("#a5dceb", "#a5dceb80")).is_err(), "palette colours are opaque");
        assert!(parse(&MINIMAL.replace("#a5dceb", "blue")).is_err());
        assert!(parse(&MINIMAL.replace("accent = \"#a5dceb\"", "")).unwrap_err().to_string().contains("accent"));
        assert!(parse("not toml = = =").is_err());
    }

    #[test]
    fn start_view_is_independent_of_the_focus_sidebar() {
        assert_eq!(parse(MINIMAL).unwrap().start, StartView::default());
        for (name, mode) in [("focus", CollectionMode::Focus), ("grid", CollectionMode::Grid), ("list", CollectionMode::List)] {
            let theme = with(&format!("[start]\nview = '{name}'\nlist = 'rows'"));
            assert_eq!(parse(&theme).unwrap().start, StartView { mode: Some(mode), rows: Some(true) });
        }
        assert!(parse(&with("[start]\nview = 'rows'")).is_err());
        assert!(parse(&with("[start]\nlist = 'list'")).is_err());
    }

    #[test]
    fn expanded_bar_width_is_bounded_and_requires_api_two() {
        assert_eq!(parse(MINIMAL).unwrap().grid.expanded_width, None);
        let theme = |value: &str| with(&format!("[grid]\nexpanded_width = {value}")).replace("api = 1", "api = 2");
        for v in ["480", "1200", "1600"] {
            assert_eq!(parse(&theme(v)).unwrap().grid.expanded_width, Some(v.parse::<u16>().unwrap()));
        }
        for v in ["479", "1601", "804.5", "true"] {
            assert!(parse(&theme(v)).is_err());
        }
        assert!(parse(&with("[grid]\nexpanded_width = 1200")).unwrap_err().to_string().contains("api = 2"));
    }

    #[test]
    fn layout_glass_opacity_is_optional_and_bounded() {
        assert_eq!(parse(MINIMAL).unwrap().glass.layout_opacity, None);
        let theme = |value: &str| with(&format!("[glass]\nlayout_opacity = {value}")).replace("api = 1", "api = 2");
        for v in ["0.25", "0.5", "1"] {
            assert_eq!(parse(&theme(v)).unwrap().glass.layout_opacity, Some(v.parse::<f32>().unwrap()));
        }
        for v in ["0.1", "1.01", "true", "nan"] {
            assert!(parse(&theme(v)).is_err());
        }
        assert!(parse(&with("[glass]\nlayout_opacity = 0.5")).unwrap_err().to_string().contains("api = 2"));
    }

    #[test]
    fn control_corners_are_optional_and_bounded() {
        assert_eq!(parse(MINIMAL).unwrap().geometry.control_radius, None);
        let theme = |value: &str| with(&format!("[geometry]\ncontrol_radius = {value}")).replace("api = 1", "api = 2");
        for v in ["0", "8.5", "24"] {
            assert_eq!(parse(&theme(v)).unwrap().geometry.control_radius, Some(v.parse::<f32>().unwrap()));
        }
        for v in ["-1", "24.01", "true", "nan"] {
            assert!(parse(&theme(v)).is_err());
        }
        assert!(parse(&with("[geometry]\ncontrol_radius = 4")).unwrap_err().to_string().contains("api = 2"));
    }

    #[test]
    fn variants_and_options() {
        let m = parse(&with(
            r##"
[[variants]]
id = "frost"
name = "Frost"
[variants.palette.dark]
accent = "#88c0d0"
[variants.tokens]
"accent.wash" = "#88c0d014"

[[options]]
id = "neon_borders"
label = "Neon"
type = "switch"
default = true
[options.on.tokens]
[options.off.tokens]
"card.border" = "#ffffff14"

[[options]]
id = "corner"
label = "Corners"
type = "select"
default = "soft"
[[options.choices]]
id = "soft"
label = "Soft"
[[options.choices]]
id = "sharp"
label = "Sharp"
[options.choices.tokens]
"card.border" = "#000000"
"##,
        ))
        .unwrap();
        let frost = m.variant("frost").unwrap();
        assert_eq!(frost.patch.palette.dark.unwrap().accent, Some(Rgba8::rgb(0x88, 0xc0, 0xd0)));
        let neon = m.option("neon_borders").unwrap();
        assert_eq!(neon.value_of(None), Json::Bool(true));
        assert_eq!(neon.value_of(Some(&Json::String("x".into()))), Json::Bool(true));
        assert!(neon.patch_for(&Json::Bool(true)).unwrap().is_empty());
        assert_eq!(neon.patch_for(&Json::Bool(false)).unwrap().tokens.len(), 1);
        let corner = m.option("corner").unwrap();
        assert_eq!(corner.type_name(), "select");
        assert_eq!(corner.value_of(Some(&Json::String("sharp".into()))), Json::String("sharp".into()));
        assert_eq!(corner.value_of(Some(&Json::String("round".into()))), Json::String("soft".into()));
        assert!(corner.patch_for(&Json::String("soft".into())).is_none());
        assert!(corner.patch_for(&Json::String("sharp".into())).is_some());

        let twice = with("[[variants]]\nid = \"a1\"\nname = \"A\"\n[[variants]]\nid = \"a1\"\nname = \"B\"\n");
        assert!(parse(&twice).is_err());
        let light_in_dark_only = with("[[variants]]\nid = \"a1\"\nname = \"A\"\n[variants.palette.light]\naccent = \"#000000\"\n");
        assert!(parse(&light_in_dark_only).is_err());
        assert!(parse(&with("[[options]]\nid = \"Bad\"\nlabel = \"x\"\ntype = \"switch\"\ndefault = true\n")).is_err());
        assert!(parse(&with("[[options]]\nid = \"a\"\nlabel = \"x\"\ntype = \"switch\"\ndefault = 1\n")).is_err());
        assert!(parse(&with("[[options]]\nid = \"a\"\nlabel = \"x\"\ntype = \"slider\"\ndefault = 1\n")).is_err());
        let bad_default = "[[options]]\nid = \"a\"\nlabel = \"x\"\ntype = \"select\"\ndefault = \"z\"\n[[options.choices]]\nid = \"b\"\nlabel = \"B\"\n[[options.choices]]\nid = \"c\"\nlabel = \"C\"\n";
        assert!(parse(&with(bad_default)).unwrap_err().to_string().contains("default"));
    }

    #[test]
    fn interface_hides_parts_from_the_shared_list() {
        assert_eq!(parse(MINIMAL).unwrap().interface, ThemeInterface::default());
        let (m, warnings) =
            ThemeManifest::parse_with_warnings(&with("[interface]\nhide = [\"game.hltb\", \"card.caption\", \"game.hltb\"]\nmenu = 1\n"))
                .unwrap();
        assert_eq!(m.interface.hide, [UiPart::Hltb, UiPart::CardCaption], "each once, in order");
        assert_eq!(warnings, ["unknown key interface.menu left out"]);

        let err = |extra: &str| parse(&with(extra)).unwrap_err().to_string();
        assert!(err("[interface]\nhide = [\"game.trailer\"]")
            .contains("interface.hide: \"game.trailer\" is not a part Heronite can hide; one of: action.play"));
        assert!(err("[interface]\nhide = [\"search.box\"]").contains("\"search.box\" cannot be hidden"));
        assert!(err("[interface]\nhide = \"action.play\"").contains("interface.hide must be a list"));
        assert!(err("[interface]\nhide = [1]").contains("interface.hide must be text"));
        assert!(parse(&format!("interface = 1\n{MINIMAL}")).unwrap_err().to_string().contains("interface must be a table"));
    }

    #[test]
    fn interface_tabs_name_pages_of_heronite() {
        assert!(parse(MINIMAL).unwrap().interface.tabs.is_empty());
        let m = parse(&with("[interface]\ntabs = [\"downloads\", \"stats\", \"downloads\", \"settings\"]\n")).unwrap();
        assert_eq!(m.interface.tabs, [Route::Downloads, Route::Stats, Route::Settings], "each once, in order");
        assert!(m.interface.hide.is_empty());

        let err = |extra: &str| parse(&with(extra)).unwrap_err().to_string();
        assert!(err("[interface]\ntabs = [\"library\"]")
            .contains("interface.tabs: \"library\" is not a page of Heronite; one of: downloads, stats, wine"));
        assert!(err("[interface]\ntabs = [\"collection\"]").contains("interface.tabs: \"collection\" needs no tab"));
        assert!(err("[interface]\ntabs = [\"ext:aniki/board\"]")
            .contains("interface.tabs: \"ext:aniki/board\" is an extension's page; a theme names only pages of Heronite (downloads,"));
        assert!(err("[interface]\ntabs = \"downloads\"").contains("interface.tabs must be a list"));
        assert!(err("[interface]\ntabs = [1]").contains("interface.tabs must be text"));
    }
}
