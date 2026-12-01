//! The values a layout's attributes hold: colours and gradients
//! ([`ColorExpr`]), radii ([`RadiusExpr`]), sizes ([`Dim`]), alignment,
//! shadows, and the conditions of `<when expr="...">` ([`WhenExpr`]), read
//! by a small recursive-descent parser that only knows a fixed set of
//! variables: nothing in a layout runs code.

use std::collections::BTreeMap;

use serde_json::Value as Json;

use super::ext_data::{parse_ext_path, ExtThemeData};
use crate::manifest::BaseScheme;
use crate::tokens::{parse_hex_rgba, Rgba8};

/// A colour of the theme's scheme a layout names (`$accent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorVar {
    Page,
    Panel,
    Lift,
    Text,
    Muted,
    /// The brightest text: white on a dark scheme, black on a light one.
    Bright,
    Accent,
    /// The scheme's ink: the colour lines and faint fills are drawn in.
    Ink,
    Border,
    Play,
}

impl ColorVar {
    pub const ALL: [ColorVar; 10] = [
        ColorVar::Page,
        ColorVar::Panel,
        ColorVar::Lift,
        ColorVar::Text,
        ColorVar::Muted,
        ColorVar::Bright,
        ColorVar::Accent,
        ColorVar::Ink,
        ColorVar::Border,
        ColorVar::Play,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Panel => "panel",
            Self::Lift => "lift",
            Self::Text => "text",
            Self::Muted => "muted",
            Self::Bright => "bright",
            Self::Accent => "accent",
            Self::Ink => "ink",
            Self::Border => "border",
            Self::Play => "play",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

/// The colours a [`ColorExpr`] is resolved against (one scheme's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorVars {
    pub page: Rgba8,
    pub panel: Rgba8,
    pub lift: Rgba8,
    pub text: Rgba8,
    pub muted: Rgba8,
    pub bright: Rgba8,
    pub accent: Rgba8,
    pub ink: Rgba8,
    pub border: Rgba8,
    pub play: Rgba8,
}

impl ColorVars {
    pub fn get(&self, var: ColorVar) -> Rgba8 {
        match var {
            ColorVar::Page => self.page,
            ColorVar::Panel => self.panel,
            ColorVar::Lift => self.lift,
            ColorVar::Text => self.text,
            ColorVar::Muted => self.muted,
            ColorVar::Bright => self.bright,
            ColorVar::Accent => self.accent,
            ColorVar::Ink => self.ink,
            ColorVar::Border => self.border,
            ColorVar::Play => self.play,
        }
    }
}

/// A colour as a layout writes it: `$accent`, `$ink/14` (14 % of it),
/// `$ext.<id>.<key>[/NN]`, `#rrggbb`, `#rrggbbaa`, `transparent`, or
/// `gradient(<deg>deg, <colour>, <colour>[, <colour>[, <colour>]])`.
#[derive(Clone, Debug, PartialEq)]
pub enum ColorExpr {
    Transparent,
    Hex(Rgba8),
    /// `alpha_pct`: the `/NN` suffix, 0..=100.
    Var {
        var: ColorVar,
        alpha_pct: Option<u8>,
    },
    /// Extension-provided colour (`$ext.<id>.<key>[/NN]`), falling back to `$accent`.
    Ext {
        ext: String,
        key: String,
        alpha: Option<u8>,
    },
    /// 2 to 4 stops, none of them a gradient.
    Gradient {
        angle_deg: f32,
        stops: Vec<ColorExpr>,
    },
}

/// A [`ColorExpr`] resolved.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Solid(Rgba8),
    Gradient { angle_deg: f32, stops: Vec<Rgba8> },
}

impl ColorExpr {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if let Some(inner) = s.strip_prefix("gradient(") {
            let inner = inner.strip_suffix(')').ok_or_else(|| format!("\"{s}\": a gradient ends with )"))?;
            let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            if !(3..=5).contains(&parts.len()) {
                return Err(format!("\"{s}\": gradient(<angle>deg, <colour>, <colour>) takes 2 to 4 colours"));
            }
            let angle = parts[0].strip_suffix("deg").ok_or_else(|| format!("\"{s}\": the angle is written like 90deg"))?;
            let angle_deg =
                number(angle).filter(|a| (-360. ..=360.).contains(a)).ok_or_else(|| format!("\"{s}\": {angle} is not an angle"))?;
            let stops = parts[1..].iter().map(|p| Self::parse_solid(p)).collect::<Result<_, _>>()?;
            return Ok(Self::Gradient { angle_deg, stops });
        }
        Self::parse_solid(s)
    }

    /// A colour that is not a gradient.
    pub fn parse_solid(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s == "transparent" {
            return Ok(Self::Transparent);
        }
        if let Some(rest) = s.strip_prefix('$') {
            let (name, alpha) = match rest.split_once('/') {
                Some((n, a)) => (n, Some(a)),
                None => (rest, None),
            };
            let alpha_pct = match alpha {
                None => None,
                Some(a) => {
                    let pct =
                        (!a.is_empty() && a.len() <= 3 && a.bytes().all(|b| b.is_ascii_digit())).then(|| a.parse::<u8>().ok()).flatten();
                    Some(pct.filter(|p| *p <= 100).ok_or_else(|| format!("\"{s}\": /{a} is not a percentage from 0 to 100"))?)
                }
            };
            if name.starts_with("ext.") {
                let (ext, key) =
                    parse_ext_path(name).ok_or_else(|| format!("${name} is not a valid extension colour ($ext.<id>.<key>)"))?;
                return Ok(Self::Ext { ext: ext.to_owned(), key: key.to_owned(), alpha: alpha_pct });
            }
            let var = ColorVar::parse(name).ok_or_else(|| format!("${name} is not a colour of the theme"))?;
            return Ok(Self::Var { var, alpha_pct });
        }
        if s.starts_with('#') && matches!(s.len(), 7 | 9) {
            if let Some(c) = parse_hex_rgba(s) {
                return Ok(Self::Hex(c));
            }
        }
        Err(format!("\"{s}\" is not a colour ($accent, $ink/14, #rrggbb, #rrggbbaa, transparent or gradient(...))"))
    }

    pub fn is_gradient(&self) -> bool {
        matches!(self, Self::Gradient { .. })
    }

    /// The colour against `vars`; a gradient gives its first stop.
    pub fn solid(&self, vars: &ColorVars) -> Rgba8 {
        self.solid_with_ext(vars, None)
    }

    /// The colour against `vars` and optional extension colour data (`$ext.*`
    /// falls back to `$accent` when missing).
    pub fn solid_with_ext(&self, vars: &ColorVars, ext: Option<&ExtThemeData>) -> Rgba8 {
        match self {
            Self::Transparent => Rgba8::TRANSPARENT,
            Self::Hex(c) => *c,
            Self::Var { var, alpha_pct } => {
                let c = vars.get(*var);
                match alpha_pct {
                    Some(p) => c.with_alpha(*p as f32 / 100.),
                    None => c,
                }
            }
            Self::Ext { ext: ext_id, key, alpha } => {
                let c = ext.and_then(|d| d.get_color(ext_id, key)).unwrap_or(vars.accent);
                match alpha {
                    Some(p) => c.with_alpha(*p as f32 / 100.),
                    None => c,
                }
            }
            Self::Gradient { stops, .. } => stops.first().map_or(Rgba8::TRANSPARENT, |s| s.solid_with_ext(vars, ext)),
        }
    }

    pub fn resolve(&self, vars: &ColorVars) -> Paint {
        self.resolve_with_ext(vars, None)
    }

    pub fn resolve_with_ext(&self, vars: &ColorVars, ext: Option<&ExtThemeData>) -> Paint {
        match self {
            Self::Gradient { angle_deg, stops } => {
                Paint::Gradient { angle_deg: *angle_deg, stops: stops.iter().map(|s| s.solid_with_ext(vars, ext)).collect() }
            }
            other => Paint::Solid(other.solid_with_ext(vars, ext)),
        }
    }
}

/// A plain decimal number (`12`, `-4`, `0.5`): no exponent, no `inf`.
pub fn number(s: &str) -> Option<f32> {
    let s = s.trim();
    let digits = s.strip_prefix('-').unwrap_or(s);
    let ok = !digits.is_empty()
        && !digits.starts_with('.')
        && !digits.ends_with('.')
        && digits.bytes().filter(|b| *b == b'.').count() <= 1
        && digits.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    ok.then(|| s.parse::<f32>().ok()).flatten().filter(|n| n.is_finite())
}

/// A corner radius: px, or one of the theme's radii (scaled by its
/// `radius_scale`), or fully round.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RadiusExpr {
    Px(f32),
    Card,
    Item,
    Tile,
    Drawer,
    Full,
}

impl RadiusExpr {
    pub fn parse(s: &str) -> Result<Self, String> {
        Ok(match s.trim() {
            "$card" => Self::Card,
            "$item" => Self::Item,
            "$tile" => Self::Tile,
            "$drawer" => Self::Drawer,
            "$full" | "full" => Self::Full,
            other => Self::Px(
                number(other)
                    .filter(|n| (0. ..=1000.).contains(n))
                    .ok_or_else(|| format!("radius \"{other}\" is not px from 0 to 1000, $card, $item, $tile, $drawer or $full"))?,
            ),
        })
    }
}

/// A width or height: px, or the whole of what holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dim {
    Px(f32),
    Full,
}

impl Dim {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim() {
            "full" | "100%" => Ok(Self::Full),
            other => number(other)
                .filter(|n| (0. ..=10000.).contains(n))
                .map(Self::Px)
                .ok_or_else(|| format!("\"{other}\" is not px from 0 to 10000 or full")),
        }
    }
}

macro_rules! keyword {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $key:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $key),+
                }
            }

            pub fn parse(s: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|v| v.as_str() == s.trim())
            }

            /// The names it takes, for an error.
            pub fn names() -> String {
                Self::ALL.iter().map(|v| v.as_str()).collect::<Vec<_>>().join(", ")
            }
        }
    };
}

keyword! {
    /// Where children sit across a row or a column (`align`).
    Align { Start = "start", Center = "center", End = "end", Stretch = "stretch" }
}

keyword! {
    /// Where children sit along a row or a column (`justify`).
    Justify { Start = "start", Center = "center", End = "end", Between = "between" }
}

keyword! {
    /// `shadow`.
    ShadowLevel { None = "none", Sm = "sm", Md = "md", Lg = "lg" }
}

/// What a `<when>` is evaluated against.
#[derive(Clone, Copy, Debug)]
pub struct EvalCtx<'a> {
    /// `window.width`, logical px.
    pub window_width: f32,
    /// `scheme` (`'dark'` or `'light'`).
    pub scheme: BaseScheme,
    /// `view.mode` is `'grid'` (else `'list'`).
    pub is_grid: bool,
    /// `variant`: the variant's id, `''` for the theme's own colours.
    pub variant: Option<&'a str>,
    /// `option.<id>`: the options' values in effect.
    pub options: &'a BTreeMap<String, Json>,
    pub game_selected: bool,
    pub game_installed: bool,
    pub game_has_logo: bool,
    pub game_has_hero: bool,
    pub game_playing: bool,
    pub game_favourite: bool,
    /// Optional extension state for `ext.<id>.*` expressions.
    pub ext: Option<&'a ExtThemeData>,
}

impl<'a> EvalCtx<'a> {
    /// A 1280 px wide window on the dark scheme in the grid, no game.
    pub fn new(options: &'a BTreeMap<String, Json>) -> Self {
        Self {
            window_width: 1280.,
            scheme: BaseScheme::Dark,
            is_grid: true,
            variant: None,
            options,
            game_selected: false,
            game_installed: false,
            game_has_logo: false,
            game_has_hero: false,
            game_playing: false,
            game_favourite: false,
            ext: None,
        }
    }

    /// Attaches extension state for `ext.<id>.*` expressions.
    pub fn with_ext(mut self, ext: Option<&'a ExtThemeData>) -> Self {
        self.ext = ext;
        self
    }
}

/// A variable a `<when>` may read.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum WhenVar {
    WindowWidth,
    Scheme,
    ViewMode,
    Variant,
    /// `option.<id>`.
    Option(String),
    /// `ext.<id>.installed` or `ext.<id>.<key>`.
    Ext {
        ext: String,
        path: String,
    },
    GameSelected,
    GameInstalled,
    GameHasLogo,
    GameHasHero,
    GamePlaying,
    GameFavourite,
}

impl WhenVar {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "window.width" => Self::WindowWidth,
            "scheme" => Self::Scheme,
            "view.mode" => Self::ViewMode,
            "variant" => Self::Variant,
            "game.selected" => Self::GameSelected,
            "game.installed" => Self::GameInstalled,
            "game.has_logo" => Self::GameHasLogo,
            "game.has_hero" => Self::GameHasHero,
            "game.playing" => Self::GamePlaying,
            "game.favourite" => Self::GameFavourite,
            other => {
                if let Some((ext, path)) = parse_ext_path(other) {
                    Self::Ext { ext: ext.to_owned(), path: path.to_owned() }
                } else {
                    Self::Option(other.strip_prefix("option.")?.to_owned())
                }
            }
        })
    }
}

/// `==`, `!=`, `<`, `<=`, `>`, `>=`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// A `<when expr="...">` condition: `!`, `&&`, `||`, parentheses,
/// comparisons, `true`/`false`, numbers, `'text'` and the variables of
/// [`WhenVar`].
#[derive(Clone, Debug, PartialEq)]
pub enum WhenExpr {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Var(WhenVar),
    Not(Box<WhenExpr>),
    And(Box<WhenExpr>, Box<WhenExpr>),
    Or(Box<WhenExpr>, Box<WhenExpr>),
    Cmp(Box<WhenExpr>, CmpOp, Box<WhenExpr>),
}

impl WhenExpr {
    /// Calls `f` on every variable referenced by this expression.
    pub fn visit_vars(&self, f: &mut impl FnMut(&WhenVar)) {
        match self {
            Self::Null | Self::Bool(_) | Self::Num(_) | Self::Str(_) => {}
            Self::Var(v) => f(v),
            Self::Not(inner) => inner.visit_vars(f),
            Self::And(a, b) | Self::Or(a, b) | Self::Cmp(a, _, b) => {
                a.visit_vars(f);
                b.visit_vars(f);
            }
        }
    }
}

/// The longest expression read.
pub const MAX_EXPR_LEN: usize = 512;
/// The deepest an expression may nest.
pub const MAX_EXPR_DEPTH: usize = 16;

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    And,
    Or,
    Not,
    Open,
    Close,
    Cmp(CmpOp),
    Num(f64),
    Str(String),
    Ident(String),
}

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i];
        let two = b.get(i..i + 2);
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let (tok, len) = match (c, two) {
            (_, Some(b"&&")) => (Tok::And, 2),
            (_, Some(b"||")) => (Tok::Or, 2),
            (_, Some(b"==")) => (Tok::Cmp(CmpOp::Eq), 2),
            (_, Some(b"!=")) => (Tok::Cmp(CmpOp::Ne), 2),
            (_, Some(b">=")) => (Tok::Cmp(CmpOp::Ge), 2),
            (_, Some(b"<=")) => (Tok::Cmp(CmpOp::Le), 2),
            (b'>', _) => (Tok::Cmp(CmpOp::Gt), 1),
            (b'<', _) => (Tok::Cmp(CmpOp::Lt), 1),
            (b'!', _) => (Tok::Not, 1),
            (b'(', _) => (Tok::Open, 1),
            (b')', _) => (Tok::Close, 1),
            (b'\'', _) => {
                let end = s[i + 1..].find('\'').ok_or("a '...' text is not closed")?;
                (Tok::Str(s[i + 1..i + 1 + end].to_owned()), end + 2)
            }
            (b'0'..=b'9', _) => {
                let len = b[i..].iter().take_while(|c| c.is_ascii_digit() || **c == b'.').count();
                let n = number(&s[i..i + len]).ok_or_else(|| format!("{} is not a number", &s[i..i + len]))?;
                (Tok::Num(n as f64), len)
            }
            (c, _) if c.is_ascii_alphabetic() || c == b'_' => {
                let len = b[i..].iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(**c, b'_' | b'.' | b'-')).count();
                (Tok::Ident(s[i..i + len].to_owned()), len)
            }
            _ => return Err(format!("can't read \"{}\"", &s[i..])),
        };
        out.push(tok);
        i += len;
    }
    Ok(out)
}

struct Parser<'a> {
    toks: Vec<Tok>,
    at: usize,
    options: &'a [&'a str],
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.at).cloned();
        self.at += 1;
        t
    }

    fn deeper(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_EXPR_DEPTH {
            return Err(format!("nests deeper than {MAX_EXPR_DEPTH}"));
        }
        Ok(())
    }

    fn or(&mut self) -> Result<WhenExpr, String> {
        let mut left = self.and()?;
        while self.peek() == Some(&Tok::Or) {
            self.next();
            left = WhenExpr::Or(Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<WhenExpr, String> {
        let mut left = self.unary()?;
        while self.peek() == Some(&Tok::And) {
            self.next();
            left = WhenExpr::And(Box::new(left), Box::new(self.unary()?));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<WhenExpr, String> {
        if self.peek() == Some(&Tok::Not) {
            self.next();
            self.deeper()?;
            let inner = self.unary()?;
            self.depth -= 1;
            return Ok(WhenExpr::Not(Box::new(inner)));
        }
        self.cmp()
    }

    fn cmp(&mut self) -> Result<WhenExpr, String> {
        let left = self.primary()?;
        if let Some(Tok::Cmp(op)) = self.peek().cloned() {
            self.next();
            let right = self.primary()?;
            return Ok(WhenExpr::Cmp(Box::new(left), op, Box::new(right)));
        }
        Ok(left)
    }

    fn primary(&mut self) -> Result<WhenExpr, String> {
        match self.next() {
            Some(Tok::Open) => {
                self.deeper()?;
                let inner = self.or()?;
                self.depth -= 1;
                match self.next() {
                    Some(Tok::Close) => Ok(inner),
                    _ => Err("a ( is not closed".into()),
                }
            }
            Some(Tok::Num(n)) => Ok(WhenExpr::Num(n)),
            Some(Tok::Str(s)) => Ok(WhenExpr::Str(s)),
            Some(Tok::Ident(name)) => match name.as_str() {
                "null" => Ok(WhenExpr::Null),
                "true" => Ok(WhenExpr::Bool(true)),
                "false" => Ok(WhenExpr::Bool(false)),
                _ => {
                    let var = WhenVar::parse(&name).ok_or_else(|| format!("unknown variable {name}"))?;
                    if let WhenVar::Option(id) = &var {
                        if !self.options.contains(&id.as_str()) {
                            return Err(format!("{name} names no option of the theme"));
                        }
                    }
                    Ok(WhenExpr::Var(var))
                }
            },
            Some(t) => Err(format!("unexpected {t:?}")),
            None => Err("ends too soon".into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
}

impl Val {
    fn truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(b) => *b,
            Self::Num(n) => *n != 0.,
            Self::Str(s) => !s.is_empty(),
        }
    }
}

impl WhenExpr {
    /// Reads `s`; `options` are the ids of the theme's options
    /// (`option.<id>` must name one).
    pub fn parse(s: &str, options: &[&str]) -> Result<Self, String> {
        if s.len() > MAX_EXPR_LEN {
            return Err(format!("longer than {MAX_EXPR_LEN} characters"));
        }
        let toks = lex(s)?;
        if toks.is_empty() {
            return Err("is empty".into());
        }
        let mut p = Parser { toks, at: 0, options, depth: 0 };
        let expr = p.or()?;
        if p.at < p.toks.len() {
            return Err(format!("unexpected {:?}", p.toks[p.at]));
        }
        Ok(expr)
    }

    /// The `option.<id>` it reads.
    pub fn options(&self) -> Vec<&str> {
        let mut out = Vec::new();
        self.walk(&mut |e| {
            if let WhenExpr::Var(WhenVar::Option(id)) = e {
                out.push(id.as_str());
            }
        });
        out
    }

    fn walk<'s>(&'s self, f: &mut impl FnMut(&'s WhenExpr)) {
        f(self);
        match self {
            Self::Not(a) => a.walk(f),
            Self::And(a, b) | Self::Or(a, b) | Self::Cmp(a, _, b) => {
                a.walk(f);
                b.walk(f);
            }
            _ => {}
        }
    }

    pub fn eval(&self, ctx: &EvalCtx) -> bool {
        self.value(ctx).truthy()
    }

    fn value(&self, ctx: &EvalCtx) -> Val {
        match self {
            Self::Null => Val::Null,
            Self::Bool(b) => Val::Bool(*b),
            Self::Num(n) => Val::Num(*n),
            Self::Str(s) => Val::Str(s.clone()),
            Self::Var(v) => match v {
                WhenVar::WindowWidth => Val::Num(ctx.window_width as f64),
                WhenVar::Scheme => Val::Str(ctx.scheme.as_str().into()),
                WhenVar::ViewMode => Val::Str(if ctx.is_grid { "grid" } else { "list" }.into()),
                WhenVar::Variant => Val::Str(ctx.variant.unwrap_or("").into()),
                WhenVar::Option(id) => match ctx.options.get(id) {
                    Some(Json::Bool(b)) => Val::Bool(*b),
                    Some(Json::String(s)) => Val::Str(s.clone()),
                    Some(Json::Number(n)) => Val::Num(n.as_f64().unwrap_or(0.)),
                    _ => Val::Bool(false),
                },
                WhenVar::Ext { ext, path } => {
                    if path == "installed" {
                        Val::Bool(ctx.ext.is_some_and(|d| d.is_installed(ext)))
                    } else {
                        match ctx.ext.and_then(|d| d.get(ext, path)) {
                            Some(Json::Bool(b)) => Val::Bool(*b),
                            Some(Json::String(s)) => Val::Str(s.clone()),
                            Some(Json::Number(n)) => n.as_f64().filter(|f| f.is_finite()).map_or(Val::Null, Val::Num),
                            _ => Val::Null,
                        }
                    }
                }
                WhenVar::GameSelected => Val::Bool(ctx.game_selected),
                WhenVar::GameInstalled => Val::Bool(ctx.game_installed),
                WhenVar::GameHasLogo => Val::Bool(ctx.game_has_logo),
                WhenVar::GameHasHero => Val::Bool(ctx.game_has_hero),
                WhenVar::GamePlaying => Val::Bool(ctx.game_playing),
                WhenVar::GameFavourite => Val::Bool(ctx.game_favourite),
            },
            Self::Not(a) => Val::Bool(!a.value(ctx).truthy()),
            Self::And(a, b) => Val::Bool(a.value(ctx).truthy() && b.value(ctx).truthy()),
            Self::Or(a, b) => Val::Bool(a.value(ctx).truthy() || b.value(ctx).truthy()),
            Self::Cmp(a, op, b) => {
                let (a, b) = (a.value(ctx), b.value(ctx));
                let same = match (&a, &b) {
                    (Val::Null, Val::Null) => Some(true),
                    (Val::Bool(x), Val::Bool(y)) => Some(x == y),
                    (Val::Str(x), Val::Str(y)) => Some(x == y),
                    (Val::Num(x), Val::Num(y)) => Some(x == y),
                    _ => None,
                };
                Val::Bool(match op {
                    CmpOp::Eq => same == Some(true),
                    CmpOp::Ne => same != Some(true),
                    _ => match (a, b) {
                        (Val::Num(x), Val::Num(y)) => match op {
                            CmpOp::Lt => x < y,
                            CmpOp::Le => x <= y,
                            CmpOp::Gt => x > y,
                            _ => x >= y,
                        },
                        _ => false,
                    },
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> ColorVars {
        ColorVars {
            page: Rgba8::rgb(8, 5, 20),
            panel: Rgba8::rgb(18, 13, 40),
            lift: Rgba8::rgb(30, 22, 66),
            text: Rgba8::rgb(243, 239, 255),
            muted: Rgba8::rgb(171, 163, 214),
            bright: Rgba8::WHITE,
            accent: Rgba8::rgb(0, 229, 255),
            ink: Rgba8::WHITE,
            border: Rgba8::rgb(44, 35, 99),
            play: Rgba8::rgb(255, 46, 151),
        }
    }

    #[test]
    fn colours() {
        assert_eq!(ColorExpr::parse("$accent").unwrap(), ColorExpr::Var { var: ColorVar::Accent, alpha_pct: None });
        assert_eq!(ColorExpr::parse("$ink/14").unwrap(), ColorExpr::Var { var: ColorVar::Ink, alpha_pct: Some(14) });
        assert_eq!(ColorExpr::parse("transparent").unwrap(), ColorExpr::Transparent);
        assert_eq!(ColorExpr::parse("#000000e0").unwrap(), ColorExpr::Hex(Rgba8 { r: 0, g: 0, b: 0, a: 0xe0 }));
        for v in ColorVar::ALL {
            assert!(ColorExpr::parse(&format!("${}/100", v.as_str())).is_ok());
        }
        for bad in ["$accent/101", "$accent/", "$accent/x", "$accent/-1", "$nope", "#fff", "#fffff", "red", "", "$accent/1000", "accent"] {
            assert!(ColorExpr::parse(bad).is_err(), "{bad}");
        }
        let v = vars();
        assert_eq!(ColorExpr::parse("$accent/55").unwrap().solid(&v), Rgba8 { r: 0, g: 229, b: 255, a: 140 });
        assert_eq!(ColorExpr::parse("$ink/10").unwrap().solid(&v).a, 26);
        assert_eq!(ColorExpr::parse("$play").unwrap().solid(&v), v.play);
    }

    #[test]
    fn gradients() {
        let g = ColorExpr::parse("gradient(90deg, $accent, $accent/15)").unwrap();
        assert!(g.is_gradient());
        let Paint::Gradient { angle_deg, stops } = g.resolve(&vars()) else { panic!() };
        assert_eq!(angle_deg, 90.);
        assert_eq!(stops, [vars().accent, vars().accent.with_alpha(0.15)]);
        let g = ColorExpr::parse("gradient(180deg, #00000000, $page)").unwrap();
        assert_eq!(
            g,
            ColorExpr::Gradient {
                angle_deg: 180.,
                stops: vec![ColorExpr::Hex(Rgba8::TRANSPARENT), ColorExpr::Var { var: ColorVar::Page, alpha_pct: None }]
            }
        );
        assert!(ColorExpr::parse("gradient(135deg,$lift,$page)").is_ok());
        assert!(ColorExpr::parse("gradient(-45.5deg, #000000, #111111, #222222, #333333)").is_ok());
        for bad in [
            "gradient(90deg, $accent)",
            "gradient(90, $accent, $page)",
            "gradient(90deg, $accent, $page",
            "gradient(90deg, gradient(0deg, $a, $b), $page)",
            "gradient(90deg, #000000, #111111, #222222, #333333, #444444)",
            "gradient(xdeg, #000000, #111111)",
            "gradient(720deg, #000000, #111111)",
        ] {
            assert!(ColorExpr::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn sizes_radii_keywords() {
        assert_eq!(RadiusExpr::parse("$tile").unwrap(), RadiusExpr::Tile);
        assert_eq!(RadiusExpr::parse("12").unwrap(), RadiusExpr::Px(12.));
        assert_eq!(RadiusExpr::parse("$full").unwrap(), RadiusExpr::Full);
        assert!(RadiusExpr::parse("-1").is_err() && RadiusExpr::parse("$big").is_err());
        assert_eq!(Dim::parse("310").unwrap(), Dim::Px(310.));
        assert_eq!(Dim::parse("full").unwrap(), Dim::Full);
        for bad in ["1e3", "inf", "NaN", "12px", "", ".5", "5.", "-3", "20000"] {
            assert!(Dim::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(number("-4.5"), Some(-4.5));
        assert_eq!(Align::parse("end"), Some(Align::End));
        assert_eq!(Justify::parse("between"), Some(Justify::Between));
        assert_eq!(ShadowLevel::parse("lg"), Some(ShadowLevel::Lg));
        assert_eq!(Align::parse("middle"), None);
    }

    fn eval(expr: &str, ctx: &EvalCtx) -> bool {
        WhenExpr::parse(expr, &["compact_hero", "corner"]).unwrap().eval(ctx)
    }

    #[test]
    fn when_expressions() {
        let mut options = BTreeMap::new();
        options.insert("compact_hero".to_owned(), Json::Bool(true));
        options.insert("corner".to_owned(), Json::String("sharp".into()));
        let mut ctx = EvalCtx::new(&options);
        ctx.window_width = 1200.;
        ctx.game_has_hero = true;
        assert!(eval("window.width >= 1100", &ctx));
        assert!(!eval("window.width < 1100", &ctx));
        assert!(eval("option.compact_hero", &ctx));
        assert!(!eval("!option.compact_hero", &ctx));
        assert!(eval("game.has_hero && !game.has_logo", &ctx));
        assert!(eval("game.playing || (window.width > 1000 && scheme == 'dark')", &ctx));
        assert!(eval("option.corner == 'sharp' && view.mode == 'grid'", &ctx));
        assert!(eval("variant == ''", &ctx));
        assert!(eval("!!true", &ctx));
        assert!(!eval("option.corner > 3", &ctx), "no order between text and numbers");
        assert!(eval("option.corner != 3", &ctx));
        assert!(WhenExpr::parse("1 < 2 == true", &[]).is_err(), "comparisons do not chain");
        assert!(eval("(1 < 2) == true", &ctx));
        ctx.variant = Some("crimson");
        ctx.scheme = BaseScheme::Light;
        ctx.is_grid = false;
        assert!(eval("variant == 'crimson' && scheme == 'light' && view.mode == 'list'", &ctx));
        assert!(!eval("game.favourite || game.installed || game.selected", &ctx));
        let empty = BTreeMap::new();
        assert!(!eval("option.compact_hero", &EvalCtx::new(&empty)), "a missing value is false");
    }

    #[test]
    fn bad_expressions_are_refused() {
        for bad in [
            "",
            "   ",
            "option.missing",
            "window.height > 3",
            "game.has_hero &&",
            "(game.has_hero",
            "game.has_hero)",
            "a = b",
            "'open",
            "game.has_hero & game.has_logo",
            "1.2.3 > 1",
            "eval('x')",
            "window.width >= 1100 1",
        ] {
            assert!(WhenExpr::parse(bad, &["compact_hero"]).is_err(), "{bad}");
        }
        let deep = format!("{}true{}", "(".repeat(40), ")".repeat(40));
        assert!(WhenExpr::parse(&deep, &[]).unwrap_err().contains("deeper"));
        let nots = format!("{}true", "!".repeat(40));
        assert!(WhenExpr::parse(&nots, &[]).is_err());
        assert!(WhenExpr::parse(&"x".repeat(600), &[]).is_err());
        assert_eq!(
            WhenExpr::parse("option.compact_hero || !option.compact_hero", &["compact_hero"]).unwrap().options(),
            ["compact_hero", "compact_hero"]
        );
    }

    #[test]
    fn ext_colors_and_when_expressions() {
        use serde_json::json;
        use std::collections::BTreeSet;

        let ext = ExtThemeData {
            installed: BTreeSet::from(["aniki-pro".into()]),
            global: BTreeMap::from([("aniki-pro.mode".into(), json!("compact"))]),
            game: BTreeMap::from([("aniki-pro.score".into(), json!(92)), ("aniki-pro.verified".into(), json!(true))]),
            colors: BTreeMap::from([("aniki-pro.accent".into(), "#ff2e97".into())]),
        };

        // $ext.<id>.<key>[/NN] parsing, resolution, and fallback to $accent.
        let c = ColorExpr::parse("$ext.aniki-pro.accent/50").unwrap();
        assert_eq!(c, ColorExpr::Ext { ext: "aniki-pro".into(), key: "accent".into(), alpha: Some(50) });
        let v = vars();
        assert_eq!(c.solid_with_ext(&v, Some(&ext)), Rgba8::rgb(0xff, 0x2e, 0x97).with_alpha(0.5));
        assert_eq!(c.solid(&v), v.accent.with_alpha(0.5), "missing ext data falls back to $accent");
        let missing = ColorExpr::parse("$ext.aniki-pro.missing").unwrap();
        assert_eq!(missing.solid_with_ext(&v, Some(&ext)), v.accent, "missing key falls back to $accent");
        let grad = ColorExpr::parse("gradient(90deg, $ext.aniki-pro.accent, $ext.missing.bg/20)").unwrap();
        let Paint::Gradient { stops, .. } = grad.resolve_with_ext(&v, Some(&ext)) else { panic!() };
        assert_eq!(stops, [Rgba8::rgb(0xff, 0x2e, 0x97), v.accent.with_alpha(0.2)]);
        for bad in ["$ext.", "$ext.only", "$ext..key", "$ext.Bad.key", "$ext.aniki.accent/101"] {
            assert!(ColorExpr::parse(bad).is_err(), "{bad}");
        }

        // WhenVar::Ext evaluation: installed, game/global keys, missing -> false/null.
        let opts = BTreeMap::new();
        let ctx = EvalCtx::new(&opts).with_ext(Some(&ext));
        let run = |s: &str, c: &EvalCtx| WhenExpr::parse(s, &[]).unwrap().eval(c);
        assert!(run("ext.aniki-pro.installed", &ctx));
        assert!(!run("ext.other.installed", &ctx));
        assert!(run("ext.other.installed == false", &ctx));
        assert!(run("ext.aniki-pro.score >= 90 && ext.aniki-pro.verified", &ctx));
        assert!(run("ext.aniki-pro.mode == 'compact'", &ctx));
        assert!(!run("ext.aniki-pro.missing", &ctx));
        assert!(run("!ext.aniki-pro.missing", &ctx));
        assert!(run("ext.aniki-pro.missing == null", &ctx));
        assert!(!run("ext.aniki-pro.missing > 0", &ctx));

        // Without ext data at all: everything evaluates safely to false/null.
        let bare = EvalCtx::new(&opts);
        assert!(!run("ext.aniki-pro.installed", &bare));
        assert!(!run("ext.aniki-pro.score > 0", &bare));
        assert!(run("ext.aniki-pro.score == null", &bare));
    }
}
