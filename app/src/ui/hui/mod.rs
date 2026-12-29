mod dialog;
pub mod effects;
mod game_fields;
pub mod image;
mod markdown;
mod moves;
pub mod pictures;
pub mod render;
mod render_collections;
mod render_inputs;
mod render_layout;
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
pub use game_fields::{game_fields, GameFieldAction, GameFieldRow, OnGameField};
pub use slots::{contribution_slot, widget_slots, Contribution};
pub(crate) use walk::step_valid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveExtJob {
    pub ext_id: String,
    pub ext_name: String,
    pub job_id: String,
    pub label: String,
}

/// Latest immutable extension snapshot, enabled manifests, and active jobs mirrored from `ExtensionsService` so render paths read them in 0 ms without threading `Entity<ExtensionsService>` or running any JS.
#[derive(Clone, Default)]
pub struct ExtUiCache {
    pub snapshot: Arc<ExtSnapshot>,
    pub manifests: Vec<Arc<Manifest>>,
    game_fields: game_fields::GameFields,
    pub active_jobs: Vec<ActiveExtJob>,
}

static CACHE: RwLock<Option<ExtUiCache>> = RwLock::new(None);

/// Updates the shared UI cache from `ExtensionsService` whenever extensions or their published data change.
pub fn sync_ext_cache(snapshot: Arc<ExtSnapshot>, installed: &[InstalledExtSummary]) {
    let manifests = ui_manifests(installed);
    let game_fields = game_fields::GameFields::new(&manifests);
    crate::theme::suggest_ext_sections(suggested_sections(&manifests));
    let mut guard = CACHE.write().unwrap_or_else(|e| e.into_inner());
    let active_jobs = guard.as_ref().map(|c| c.active_jobs.clone()).unwrap_or_default();
    *guard = Some(ExtUiCache { snapshot, manifests, game_fields, active_jobs });
    drop(guard);
    crate::ui::hidden_parts::rebuild_ext();
    crate::ui::replaced_pages::rebuild();
}

/// The manifests the interface draws contributions from: the extensions that
/// run (enabled, loaded, not stopped), with their texts in the interface's
/// language (the installed list holds them so).
pub fn ui_manifests(installed: &[InstalledExtSummary]) -> Vec<Arc<Manifest>> {
    installed.iter().filter(|e| e.enabled() && e.error.is_none() && e.stopped().is_none()).filter_map(|e| e.manifest.clone()).collect()
}

/// Where the widgets on a game's page ask to go until the user places them: `default_anchor = "after:game.<section>"`, one of the page's own sections.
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

pub fn finish_active_job(ext_id: &str, job_id: &str) {
    let mut guard = CACHE.write().unwrap_or_else(|e| e.into_inner());
    if let Some(cache) = guard.as_mut() {
        cache.active_jobs.retain(|j| !(j.ext_id == ext_id && j.job_id == job_id));
    }
}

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

/// Evaluates an extension manifest `when` or `checked` expression in 0 ms against `ExtThemeData` (and optional game flags), with zero JS execution.
pub fn eval_ext_when(expr: &str, ext_id: &str, ext_data: Option<&ExtThemeData>, game: ExtWhenGame) -> bool {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return true;
    }
    let Some(parsed) = parsed_ext_when(trimmed, ext_id, expr) else {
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

/// Whether a manifest's `when` holds now, outside a game (`true` without one).
pub fn holds_in(snapshot: &ExtSnapshot) -> impl Fn(&Manifest, Option<&str>) -> bool + '_ {
    let data = std::cell::OnceCell::new();
    move |m, when| {
        when.is_none_or(|expr| {
            let data = data.get_or_init(|| ExtThemeData {
                installed: Arc::new(snapshot.installed_ids.clone()),
                global: snapshot.global.clone(),
                ..ExtThemeData::default()
            });
            eval_ext_when(expr, &m.id, Some(data), ExtWhenGame::default())
        })
    }
}

/// The expressions parsed so far, by extension and trimmed text (`None`: it
/// does not parse). Read on every render of the header, menus and pages.
type WhenCache = std::collections::HashMap<String, std::collections::HashMap<String, Option<Arc<WhenExpr>>>>;

/// Past this many expressions the cache starts again; manifests hold a few
/// dozen each.
const WHEN_CACHE_MAX: usize = 512;

static WHEN_CACHE: Mutex<Option<(WhenCache, usize)>> = Mutex::new(None);

/// `trimmed` (the non-empty `expr` trimmed) of `ext_id` parsed, once per
/// distinct expression; `None` when it does not parse, said in the log the
/// first time.
fn parsed_ext_when(trimmed: &str, ext_id: &str, expr: &str) -> Option<Arc<WhenExpr>> {
    if let Some(hit) = WHEN_CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|(c, _)| c.get(ext_id)?.get(trimmed)) {
        return hit.clone();
    }
    let parsed = WhenExpr::parse(&normalize_ext_expr(trimmed, ext_id), &[]).ok().map(Arc::new);
    if parsed.is_none() {
        report_bad_when(expr, ext_id);
    }
    let mut guard = WHEN_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let (cache, len) = guard.get_or_insert_with(Default::default);
    if *len >= WHEN_CACHE_MAX {
        cache.clear();
        *len = 0;
    }
    if cache.entry(ext_id.to_owned()).or_default().insert(trimmed.to_owned(), parsed.clone()).is_none() {
        *len += 1;
    }
    parsed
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
    // Support bare own-extension key checks like `playing` or `!playing` when the expression is a single identifier (not a boolean literal or `game.*`/`ext.*`).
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
        "brand-epic-games" => Icon::BrandEpicGames,
        "brand-gog" => Icon::BrandGog,
        "brand-igdb" => Icon::BrandIgdb,
        "brand-metacritic" => Icon::BrandMetacritic,
        "brand-steam" => Icon::BrandSteam,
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

/// Foreground, subtle background fill, and border for a HUI semantic [`Tone`], derived exclusively from `theme::*` tokens (zero hard-coded hex colours).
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

pub fn badge_tone(t: BadgeTone) -> Tone {
    match t {
        BadgeTone::Accent | BadgeTone::Info => Tone::Accent,
        BadgeTone::Success => Tone::Success,
        BadgeTone::Warning => Tone::Warning,
        BadgeTone::Danger => Tone::Danger,
        BadgeTone::Muted => Tone::Muted,
    }
}

/// A static card of `nodes` (no callbacks, no pictures): what a widget shows before its surface has a first frame, from the published data.
pub fn render_widget_nodes(nodes: &[HuiNode]) -> AnyElement {
    let inputs = std::collections::HashMap::new();
    let selections = walk::Selections::default();
    let open_selects = std::collections::HashSet::new();
    let pictures = pictures::FramePictures::default();
    let videos = std::collections::HashMap::new();
    let st = render::RenderState {
        inputs: &inputs,
        selections: &selections,
        open_selects: &open_selects,
        busy: false,
        cb: None,
        pictures: &pictures,
        videos: &videos,
    };
    div().flex().flex_col().w_full().child(render::render_nodes(nodes, heronite_ext::hui::Gap::Normal, &st)).into_any_element()
}

/// Non-spoofable host chrome badge shown at the top of extension dialogs, wizards, pages, sheets, and widget panels.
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

    use heronite_themes::layout::{EvalCtx, WhenExpr};
    use heronite_themes::ExtThemeData;

    use super::{eval_ext_when, normalize_ext_expr, ExtWhenGame, WHEN_CACHE, WHEN_CACHE_MAX};

    fn data(ready: bool) -> ExtThemeData {
        ExtThemeData {
            installed: std::sync::Arc::new(BTreeSet::from(["a".to_owned(), "b".to_owned()])),
            global: std::sync::Arc::new(BTreeMap::from([
                ("a.ready".to_owned(), serde_json::json!(ready)),
                ("a.count".to_owned(), serde_json::json!(3)),
            ])),
            ..ExtThemeData::default()
        }
    }

    /// What `eval_ext_when` gives, parsing every time.
    fn uncached(expr: &str, ext_id: &str, ext_data: Option<&ExtThemeData>, game: ExtWhenGame) -> bool {
        let trimmed = expr.trim();
        if trimmed.is_empty() {
            return true;
        }
        let Ok(parsed) = WhenExpr::parse(&normalize_ext_expr(trimmed, ext_id), &[]) else { return false };
        let options = BTreeMap::new();
        let mut ctx = EvalCtx::new(&options).with_ext(ext_data);
        ctx.game_selected = game.selected;
        ctx.game_installed = game.installed;
        ctx.game_playing = game.playing;
        ctx.game_favourite = game.favourite;
        parsed.eval(&ctx)
    }

    #[test]
    fn a_cached_expression_evaluates_as_a_fresh_parse_does() {
        let game = ExtWhenGame { selected: true, installed: false, playing: true, favourite: false };
        for expr in
            ["", "  ", "data.ready", " !ready ", "data.count > 2", "game.playing && !game.installed", "true", "((", "a ==", "ready ||"]
        {
            for d in [None, Some(&data(true)), Some(&data(false))] {
                for ext in ["a", "b"] {
                    let want = uncached(expr, ext, d, game);
                    assert_eq!(eval_ext_when(expr, ext, d, game), want, "{expr:?} of {ext}, first");
                    assert_eq!(eval_ext_when(expr, ext, d, game), want, "{expr:?} of {ext}, cached");
                }
            }
        }
    }

    #[test]
    fn the_cache_keeps_the_expression_not_its_value() {
        let game = ExtWhenGame::default();
        assert!(eval_ext_when("data.ready", "a", Some(&data(true)), game));
        assert!(!eval_ext_when("data.ready", "a", Some(&data(false)), game), "new data, new value");
        assert!(!eval_ext_when("data.ready", "b", Some(&data(true)), game), "another extension's own data");
        assert!(eval_ext_when("game.selected", "a", None, ExtWhenGame { selected: true, ..game }));
        assert!(!eval_ext_when("game.selected", "a", None, game));
    }

    #[test]
    fn an_expression_that_does_not_parse_is_kept_as_such_and_the_cache_stays_small() {
        assert!(!eval_ext_when("data.ready ==", "bad-one", Some(&data(true)), ExtWhenGame::default()));
        let cached =
            |expr: &str| WHEN_CACHE.lock().unwrap().as_ref().and_then(|(c, _)| c.get("bad-one")?.get(expr).cloned()).map(|p| p.is_some());
        // Another test may have started the cache again meanwhile.
        assert_ne!(cached("data.ready =="), Some(true));
        assert!(!eval_ext_when("data.ready ==", "bad-one", Some(&data(true)), ExtWhenGame::default()));

        for i in 0..WHEN_CACHE_MAX * 2 {
            eval_ext_when(&format!("data.count > {i}"), "many", Some(&data(true)), ExtWhenGame::default());
        }
        let len = WHEN_CACHE.lock().unwrap().as_ref().map_or(0, |(c, len)| {
            assert_eq!(*len, c.values().map(|m| m.len()).sum::<usize>());
            *len
        });
        assert!(len <= WHEN_CACHE_MAX, "{len}");
    }
}
