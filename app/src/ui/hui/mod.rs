//! HUI (Heronite UI) desktop declarative renderer, effect executor, and shared
//! 0 ms snapshot/manifest cache for extension contribution slots.
//!
//! Extensions never touch GPUI or raw pixel/colour styling. Every `HuiNode`
//! renders through Heronite's `theme::*` tokens, `ui::controls`, and
//! `ui::fields`, with total rendering functions (zero panics) and a
//! non-spoofable host chrome badge (`"Extension · <Name>"`).

mod dialog;
pub mod effects;
pub mod image;
mod markdown;
mod moves;
pub mod pictures;
pub mod render;
mod render_collections;
mod render_inputs;
pub mod slots;
mod walk;
pub mod widgets;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, RwLock};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::hui::{HuiNode, HuiSurface, Tone};
use heronite_ext::manifest::{Manifest, Tone as BadgeTone};
use heronite_ext::ExtSnapshot;
use heronite_themes::layout::{EvalCtx, WhenExpr};
use heronite_themes::ExtThemeData;

use crate::icons::Icon;
use crate::services::extensions::InstalledExtSummary;
use crate::theme;

pub use dialog::HuiSurfaceView;
pub use slots::{contribution_slot, widget_slots, Contribution};

/// Running background job reported by an extension (displayed in `shell.status.pills`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveExtJob {
    pub ext_id: String,
    pub ext_name: String,
    pub job_id: String,
    pub label: String,
}

/// Latest immutable extension snapshot, enabled manifests, and active jobs
/// mirrored from `ExtensionsService` so render paths read them in 0 ms without
/// threading `Entity<ExtensionsService>` or running any JS.
#[derive(Clone, Default)]
pub struct ExtUiCache {
    pub snapshot: Arc<ExtSnapshot>,
    pub manifests: Vec<Arc<Manifest>>,
    pub active_jobs: Vec<ActiveExtJob>,
}

static CACHE: RwLock<Option<ExtUiCache>> = RwLock::new(None);

/// Updates the shared UI cache from `ExtensionsService` whenever extensions or
/// their published data change.
pub fn sync_ext_cache(snapshot: Arc<ExtSnapshot>, installed: &[InstalledExtSummary]) {
    let manifests: Vec<Arc<Manifest>> =
        installed.iter().filter(|e| e.enabled() && e.error.is_none() && e.stopped().is_none()).filter_map(|e| e.manifest.clone()).collect();
    crate::theme::suggest_ext_sections(suggested_sections(&manifests));
    let mut guard = CACHE.write().unwrap_or_else(|e| e.into_inner());
    let active_jobs = guard.as_ref().map(|c| c.active_jobs.clone()).unwrap_or_default();
    *guard = Some(ExtUiCache { snapshot, manifests, active_jobs });
}

/// Where the widgets on a game's page ask to go until the user places them:
/// `default_anchor = "after:game.<section>"`, one of the page's own sections.
fn suggested_sections(manifests: &[Arc<Manifest>]) -> std::collections::HashMap<String, heronite_data::appearance::Section> {
    use heronite_ext::manifest::WidgetTarget;
    let mut out = std::collections::HashMap::new();
    for m in manifests {
        for w in m.contributes.widgets.iter().filter(|w| w.targets.iter().any(|t| matches!(t, WidgetTarget::Focus | WidgetTarget::Drawer)))
        {
            let after =
                w.default_anchor.as_deref().and_then(|a| a.strip_prefix("after:game.")).and_then(heronite_data::appearance::Section::parse);
            if let Some(section) = after {
                out.insert(format!("ext:{}.{}", m.id, w.id), section);
            }
        }
    }
    out
}

/// Returns the latest immutable `ExtSnapshot` (0 ms `Arc` clone).
pub fn cached_snapshot() -> Arc<ExtSnapshot> {
    CACHE.read().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| c.snapshot.clone()).unwrap_or_default()
}

/// Returns the enabled installed extension manifests (cloned `Arc`s, 0 ms).
pub fn cached_manifests() -> Vec<Arc<Manifest>> {
    CACHE.read().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| c.manifests.clone()).unwrap_or_default()
}

/// Returns the display name of an installed extension, falling back to `ext_id`.
pub fn ext_display_name(ext_id: &str) -> String {
    CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|c| c.manifests.iter().find(|m| m.id == ext_id))
        .map_or_else(|| ext_id.to_owned(), |m| m.name.clone())
}

/// Registers an active extension job so `shell.status.pills` can show it.
pub fn register_active_job(job: ActiveExtJob) {
    let mut guard = CACHE.write().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(ExtUiCache::default);
    cache.active_jobs.retain(|j| !(j.ext_id == job.ext_id && j.job_id == job.job_id));
    cache.active_jobs.push(job);
}

/// Removes a completed extension job from `shell.status.pills`.
pub fn finish_active_job(ext_id: &str, job_id: &str) {
    let mut guard = CACHE.write().unwrap_or_else(|e| e.into_inner());
    if let Some(cache) = guard.as_mut() {
        cache.active_jobs.retain(|j| !(j.ext_id == ext_id && j.job_id == job_id));
    }
}

/// Returns currently running extension jobs for `shell.status.pills`.
pub fn active_jobs() -> Vec<ActiveExtJob> {
    CACHE.read().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| c.active_jobs.clone()).unwrap_or_default()
}

/// Game context passed to 0 ms `when` / `checked` expression evaluation.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExtWhenGame {
    pub selected: bool,
    pub installed: bool,
    pub playing: bool,
    pub favourite: bool,
}

/// Evaluates an extension manifest `when` or `checked` expression in 0 ms
/// against `ExtThemeData` (and optional game flags), with zero JS execution.
///
/// Accepts full `WhenExpr` syntax (`ext.<id>.<key>`, `game.installed`,
/// comparisons, `!`, `&&`, `||`) and normalises manifest conveniences:
/// `ext.<id>.game.<key>` → `ext.<id>.<key>` and `data.<key>` → `ext.<ext_id>.<key>`.
pub fn eval_ext_when(expr: &str, ext_id: &str, ext_data: Option<&ExtThemeData>, game: ExtWhenGame) -> bool {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return true;
    }
    let normalized = normalize_ext_expr(trimmed, ext_id);
    let Ok(parsed) = WhenExpr::parse(&normalized, &[]) else {
        report_bad_when(expr, ext_id);
        return false;
    };
    let options = BTreeMap::new();
    let mut ctx = EvalCtx::new(&options).with_ext(ext_data);
    ctx.game_selected = game.selected;
    ctx.game_installed = game.installed;
    ctx.game_playing = game.playing;
    ctx.game_favourite = game.favourite;
    parsed.eval(&ctx)
}

/// Says once per expression that it does not parse (it hides what it guards).
fn report_bad_when(expr: &str, ext_id: &str) {
    static SEEN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < 256 && seen.insert(format!("{ext_id}\u{0}{expr}")) {
        log::debug!("extension {ext_id}: the expression {expr:?} does not parse, so it is false");
    }
}

fn normalize_ext_expr(expr: &str, ext_id: &str) -> String {
    let mut out = expr.replace(&format!("ext.{ext_id}.game."), &format!("ext.{ext_id}."));
    out = out.replace("data.", &format!("ext.{ext_id}."));
    // Support bare own-extension key checks like `playing` or `!playing` when the
    // expression is a single identifier (not a boolean literal or `game.*`/`ext.*`).
    let stripped = out.trim();
    let (neg, ident) = match stripped.strip_prefix('!') {
        Some(rest) => (true, rest.trim()),
        None => (false, stripped),
    };
    let is_bare_key = !ident.is_empty()
        && !matches!(ident, "true" | "false" | "null")
        && !ident.starts_with("ext.")
        && !ident.starts_with("game.")
        && !ident.starts_with("window.")
        && !ident.starts_with("theme.")
        && !ident.starts_with("view.")
        && !ident.starts_with("option.")
        && ident.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.'));
    if is_bare_key {
        return if neg { format!("!ext.{ext_id}.{ident}") } else { format!("ext.{ext_id}.{ident}") };
    }
    out
}

/// Maps every allowlisted HUI / manifest semantic icon name to a built-in [`Icon`].
pub fn ext_icon(name: &str) -> Icon {
    match name {
        "activity" | "zap" => Icon::AutoAwesome,
        "alert" | "alert-circle" | "alert-triangle" => Icon::Warning,
        "archive" | "box" | "package" | "layers" => Icon::Collections,
        "arrow-down" => Icon::ArrowDownward,
        "arrow-left" | "chevron-left" => Icon::ChevronLeft,
        "arrow-right" => Icon::ArrowForward,
        "arrow-up" => Icon::ArrowUpward,
        "award" | "trophy" => Icon::Trophy,
        "bell" | "info" | "help" => Icon::InfoOutlined,
        "bookmark" => Icon::Bookmark,
        "calendar" => Icon::Event,
        "cast" | "monitor" => Icon::Tv,
        "check" | "check-circle" => Icon::Check,
        "chevron-down" => Icon::ExpandMore,
        "chevron-right" => Icon::ChevronRight,
        "chevron-up" => Icon::ExpandLess,
        "clock" => Icon::AccessTime,
        "cloud" => Icon::CloudSync,
        "code" | "terminal" => Icon::Terminal,
        "cog" | "settings" => Icon::Settings,
        "compass" | "globe" | "news" | "rss" => Icon::TravelExplore,
        "copy" => Icon::ContentCopy,
        "database" | "hard-drive" | "server" => Icon::FaHardDrive,
        "download" => Icon::Download,
        "edit" => Icon::Edit,
        "external-link" | "share" => Icon::OpenInNew,
        "eye" => Icon::Visibility,
        "file" => Icon::Description,
        "filter" | "sliders" => Icon::Tune,
        "flag" => Icon::Flag,
        "folder" => Icon::Folder,
        "folder-open" => Icon::FolderOpen,
        "folder-plus" | "plus" => Icon::Add,
        "gamepad" => Icon::SportsEsports,
        "grid" | "library" => Icon::GridView,
        "heart" => Icon::Favorite,
        "home" => Icon::Home,
        "image" => Icon::Image,
        "inbox" => Icon::Inbox,
        "key" | "lock" | "shield" => Icon::Lock,
        "link" => Icon::Link,
        "list" => Icon::ViewList,
        "log-in" => Icon::AccountCircle,
        "log-out" => Icon::Logout,
        "menu" => Icon::Menu,
        "minus" | "x" | "x-circle" => Icon::Close,
        "palette" => Icon::Palette,
        "pause" => Icon::Pause,
        "pin" => Icon::PushPin,
        "play" => Icon::PlayArrow,
        "puzzle" => Icon::Extension,
        "refresh" | "sync" => Icon::Refresh,
        "save" => Icon::Save,
        "search" => Icon::FaSearch,
        "sparkle" => Icon::AutoAwesome,
        "star" => Icon::Star,
        "stop" => Icon::Stop,
        "tag" => Icon::Label,
        "trash" => Icon::DeleteOutline,
        "undo" => Icon::Undo,
        "unlock" => Icon::AccountCircle,
        "upload" => Icon::CloudDownload,
        "user" => Icon::AccountCircle,
        "wifi" => Icon::CloudSync,
        "wrench" => Icon::Build,
        _ => Icon::Extension,
    }
}

/// Foreground, subtle background fill, and border for a HUI semantic [`Tone`],
/// derived exclusively from `theme::*` tokens (zero hard-coded hex colours).
pub fn tone_colors(tone: Tone) -> (Hsla, Hsla, Hsla) {
    match tone {
        Tone::Neutral => (theme::text_primary().into(), theme::card_fill(), theme::card_border()),
        Tone::Accent => (theme::readable(theme::accent()), theme::accent_tint(), theme::accent_tint_border()),
        Tone::Success => {
            let fg: Hsla = theme::success().into();
            (theme::readable(fg), Hsla { a: 0.14, ..fg }, Hsla { a: 0.34, ..fg })
        }
        Tone::Warning => {
            let fg: Hsla = theme::warning().into();
            (theme::readable(fg), Hsla { a: 0.15, ..fg }, Hsla { a: 0.36, ..fg })
        }
        Tone::Danger => {
            let fg: Hsla = theme::danger_text().into();
            (fg, theme::danger_fill(), Hsla { a: 0.40, ..Hsla::from(theme::danger()) })
        }
        Tone::Muted => (theme::text_muted().into(), theme::ink_a(0.05), theme::ink_a(0.08)),
    }
}

/// Converts a manifest card-badge [`BadgeTone`] into a HUI [`Tone`].
pub fn badge_tone(t: BadgeTone) -> Tone {
    match t {
        BadgeTone::Accent | BadgeTone::Info => Tone::Accent,
        BadgeTone::Success => Tone::Success,
        BadgeTone::Warning => Tone::Warning,
        BadgeTone::Danger => Tone::Danger,
        BadgeTone::Muted => Tone::Muted,
    }
}

/// A static card of `nodes` (no callbacks, no pictures): what a widget shows
/// before its surface has a first frame, from the published data.
pub fn render_widget_nodes(nodes: &[HuiNode]) -> AnyElement {
    let inputs = std::collections::HashMap::new();
    let tabs = std::collections::HashMap::new();
    let open_selects = std::collections::HashSet::new();
    let pictures = pictures::FramePictures::default();
    let videos = std::collections::HashMap::new();
    let st = render::RenderState {
        inputs: &inputs,
        tabs: &tabs,
        open_selects: &open_selects,
        busy: false,
        cb: None,
        pictures: &pictures,
        videos: &videos,
    };
    div().flex().flex_col().w_full().child(render::render_nodes(nodes, heronite_ext::hui::Gap::Normal, &st)).into_any_element()
}

/// Non-spoofable host chrome badge shown at the top of extension dialogs,
/// wizards, pages, sheets, and widget panels.
pub fn host_badge(ext_name: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(9.))
        .py(px(3.))
        .rounded_full()
        .bg(theme::ink_a(0.07))
        .border_1()
        .border_color(theme::ink_a(0.10))
        .text_size(px(11.5))
        .font_weight(theme::W_500)
        .text_color(theme::text_muted())
        .child(crate::ui::icon(Icon::Extension, px(13.), theme::accent()))
        .child(heronite_i18n::tr!("Extension \u{b7} {name}", name = ext_name))
}

/// Extracts a human title from any [`HuiSurface`], falling back to `fallback`.
pub fn surface_title<'a>(surface: &'a HuiSurface, fallback: &'a str) -> &'a str {
    match surface {
        HuiSurface::Dialog { title, .. }
        | HuiSurface::Wizard { title, .. }
        | HuiSurface::Page { title, .. }
        | HuiSurface::Sheet { title, .. }
            if !title.is_empty() =>
        {
            title.as_str()
        }
        _ => fallback,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use serde_json::json;

    use super::{eval_ext_when, ext_icon, suggested_sections, ExtWhenGame};
    use crate::icons::Icon;

    #[test]
    fn a_widget_asks_for_its_place_on_a_game_page() {
        let m = heronite_ext::manifest::parse(
            r#"
api = 1
id = "pc-check"
name = "PC Check"
version = "1.0.0"
author = "Tests"
main = "main.js"

[[contributes.widgets]]
id = "requirements"
targets = ["focus", "drawer"]
default_anchor = "after:game.related"
surface = "requirements"

[[contributes.widgets]]
id = "elsewhere"
targets = ["focus"]
default_anchor = "after:game.hltb"
surface = "elsewhere"

[[contributes.widgets]]
id = "top-bar"
targets = ["shell"]
default_anchor = "after:game.related"
surface = "top"
"#,
        )
        .unwrap();
        let suggested = suggested_sections(&[std::sync::Arc::new(m)]);
        // A theme's region that is not one of the page's sections, and a widget
        // that is not on a game's page, ask for nothing here.
        assert_eq!(
            suggested,
            std::collections::HashMap::from([("ext:pc-check.requirements".to_owned(), heronite_data::appearance::Section::Related)])
        );
    }

    #[test]
    fn evaluates_extension_when_and_checked_expressions_in_zero_ms() {
        let data = heronite_themes::ExtThemeData {
            installed: BTreeSet::from(["backloggd-status".into()]),
            global: BTreeMap::from([("backloggd-status.signed_in".into(), json!(true))]),
            game: BTreeMap::from([
                ("backloggd-status.playing".into(), json!(true)),
                ("backloggd-status.played".into(), json!("completed")),
            ]),
            colors: BTreeMap::new(),
        };
        let g = ExtWhenGame { selected: true, installed: true, playing: false, favourite: false };
        assert!(eval_ext_when("ext.backloggd-status.playing", "backloggd-status", Some(&data), g));
        assert!(eval_ext_when("ext.backloggd-status.game.playing", "backloggd-status", Some(&data), g));
        assert!(eval_ext_when("ext.backloggd-status.played == 'completed'", "backloggd-status", Some(&data), g));
        assert!(!eval_ext_when("ext.backloggd-status.played == 'shelved'", "backloggd-status", Some(&data), g));
        assert!(eval_ext_when("playing", "backloggd-status", Some(&data), g));
        assert!(!eval_ext_when("!playing", "backloggd-status", Some(&data), g));
        assert!(eval_ext_when("game.installed && ext.backloggd-status.signed_in", "backloggd-status", Some(&data), g));
        assert!(!eval_ext_when("invalid ((( syntax", "backloggd-status", Some(&data), g));
    }

    #[test]
    fn maps_hui_icons_cleanly() {
        assert_eq!(ext_icon("folder-plus"), Icon::Add);
        assert_eq!(ext_icon("play"), Icon::PlayArrow);
        assert_eq!(ext_icon("unknown-future-icon"), Icon::Extension);
    }
}
