use std::path::{Path, PathBuf};

use crate::cover_family::CoverFamily;
use crate::library::CollectionGame;
use crate::paths::{percent_decode, DataPaths};

/// One candidate image.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ImageRef {
    File(PathBuf),
    Url(String),
    Fallback,
}

pub fn steam_library_cover(steam_app_id: &str) -> String {
    format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{steam_app_id}/library_600x900_2x.jpg")
}

pub fn steam_library_hero(steam_app_id: &str) -> String {
    format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{steam_app_id}/library_hero_2x.jpg")
}

pub fn steam_header_image(steam_app_id: &str) -> String {
    format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{steam_app_id}/header.jpg")
}

/// URLs `cacheSteamHero` tries, in order, to fill `local_library/heroes/{id}.jpg`.
pub fn steam_hero_download_urls(steam_app_id: &str) -> [String; 5] {
    [
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{steam_app_id}/library_hero_2x.jpg"),
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{steam_app_id}/library_hero.jpg"),
        format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{steam_app_id}/library_hero_2x.jpg"),
        format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{steam_app_id}/library_hero.jpg"),
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{steam_app_id}/page_bg_generated_v6b.jpg"),
    ]
}

/// Steam's CDN logos of an app (the console themes' title logo), newest scheme first.
pub fn steam_logo_urls(steam_app_id: &str) -> [String; 2] {
    [
        format!("https://shared.cloudflare.steamstatic.com/store_item_assets/steam/apps/{steam_app_id}/logo.png"),
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{steam_app_id}/logo.png"),
    ]
}

/// What local files and the screenshots folder resolve against.
#[derive(Debug, Clone, Copy)]
pub struct ArtContext<'a> {
    pub paths: &'a DataPaths,
    pub screenshots_folder: Option<&'a Path>,
}

impl<'a> ArtContext<'a> {
    pub fn new(paths: &'a DataPaths, screenshots_folder: Option<&'a Path>) -> Self {
        Self { paths, screenshots_folder }
    }

    fn is_local(value: &str) -> bool {
        value.starts_with("file:") || value.starts_with("localart:") || value.starts_with('/') || Path::new(value).is_absolute()
    }

    fn local_file(&self, value: &str) -> Option<PathBuf> {
        let path = if value.starts_with("localart:") {
            self.paths.resolve_localart(value, self.screenshots_folder)?
        } else if let Some(rest) = value.strip_prefix("file://") {
            PathBuf::from(percent_decode(rest))
        } else if let Some(rest) = value.strip_prefix("file:") {
            PathBuf::from(percent_decode(rest))
        } else {
            PathBuf::from(value)
        };
        path.exists().then_some(path)
    }

    fn resolve(&self, value: &str) -> Option<ImageRef> {
        if Self::is_local(value) {
            self.local_file(value).map(ImageRef::File)
        } else {
            Some(ImageRef::Url(value.to_owned()))
        }
    }
}

fn present(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.is_empty())
}

fn is_managed_art(value: &str) -> bool {
    value.starts_with("localart:")
}

fn push_unique(chain: &mut Vec<ImageRef>, item: ImageRef) {
    if !chain.contains(&item) {
        chain.push(item);
    }
}

fn format_remote(value: &str, runner: &str) -> ImageRef {
    if value == "fallback" {
        ImageRef::Fallback
    } else if runner == "legendary" {
        ImageRef::Url(format!("{value}?h=400&resize=1&w=300"))
    } else {
        ImageRef::Url(value.to_owned())
    }
}

/// The key of a store game's overlay entry (`local_library/library.json`) that
/// keeps the cover its extension's server gives: `url`, the `auth` secret's
/// name, and `file` once Heronite fetched it.
pub const EXT_COVER_KEY: &str = "extCover";

/// The cover a store extension's server gave `game`, when Heronite fetched it
/// and it is still the game's own (`art_square`: the user did not choose another).
fn store_cover(game: &CollectionGame) -> Option<&str> {
    let file = game.meta.as_deref()?.extra.get(EXT_COVER_KEY)?.get("file")?.as_str()?;
    (game.game.art_square.as_deref() == Some(file)).then_some(file)
}

/// The key of a game's metadata record (`metadata.json`, kept in `extra`)
/// for the pictures the Steam store lists for the game's app:
/// `{"appId": "…", "url": "…", "hero": "…"}`, the portrait cover and the
/// background, each empty when the store lists none of its own (the plain
/// one, or none).
/// Newer apps keep them only under a hashed address: their plain CDN paths
/// ([`steam_library_cover`], [`steam_library_hero`]) are 404, or a grey
/// placeholder.
pub const STEAM_CAPSULE_KEY: &str = "steamCapsule";
/// The metadata fields [`STEAM_CAPSULE_KEY`] has a picture for, and its key there.
pub const STEAM_LISTED_FIELDS: [(&str, &str); 2] = [("cover", "url"), ("hero", "hero")];

/// The picture `key` the Steam store lists for `game` ([`STEAM_CAPSULE_KEY`])
/// and its app, while the game is still linked to that app.
fn steam_listed<'a>(game: &'a CollectionGame, key: &str) -> Option<(&'a str, &'a str)> {
    let entry = game.metadata.as_deref()?.extra.get(STEAM_CAPSULE_KEY)?;
    let app = entry.get("appId")?.as_str()?;
    if game.tag_steam_id() != Some(app) {
        return None;
    }
    Some((app, entry.get(key)?.as_str().filter(|u| !u.is_empty())?))
}

/// The Steam store's portrait cover of `game` and the plain CDN path it stands in for.
fn steam_capsule(game: &CollectionGame) -> Option<(String, &str)> {
    steam_listed(game, "url").map(|(app, url)| (steam_library_cover(app), url))
}

/// Whether the metadata's cover was chosen by hand (typed, or its field locked).
fn cover_by_hand(game: &CollectionGame) -> bool {
    game.metadata.as_deref().is_some_and(|m| {
        m.field_sources.get("cover").is_some_and(|s| s == "manual")
            || m.extra.get("lockedFields").and_then(|v| v.as_array()).is_some_and(|l| l.iter().any(|f| f.as_str() == Some("cover")))
    })
}

/// Whether a source is assigned, without looking up files or fetching pictures.
/// An offline game with a cover still has one for the purpose of the list.
pub fn has_cover_source(game: &CollectionGame) -> bool {
    let mut found = false;
    visit_covers(game, |value| found |= value != "fallback");
    found
}

fn visit_covers(game: &CollectionGame, mut visit: impl FnMut(&str)) {
    let info = &game.game;
    let steam_cover = game.steam_app_id.as_deref().map(steam_library_cover);
    let steam_header = game.steam_app_id.as_deref().map(steam_header_image);
    let capsule = steam_capsule(game);
    let defaults = [
        game.overrides.as_ref().and_then(|o| o.art_square.as_deref()),
        info.art_square.as_deref(),
        capsule.as_ref().map(|(_, url)| *url),
        info.art_cover.as_deref(),
        steam_cover.as_deref(),
        steam_header.as_deref(),
    ];
    // The Steam store header (a hashed URL from the store's API) when the
    // CDN has no art for newer apps.
    let store_header = game.metadata.as_deref().and_then(|m| m.extra.get("headerUrl")).and_then(|v| v.as_str());
    let metadata_cover = game.metadata.as_deref().and_then(|m| m.cover_url.as_deref());
    let store = store_cover(game);
    let (first, second) = if cover_by_hand(game) { (metadata_cover, store) } else { (store, metadata_cover) };
    let candidates = [game.art.as_deref().and_then(|a| a.cover_url.as_deref()), first, second]
        .into_iter()
        .chain(defaults.into_iter().filter(|v| v.is_some_and(|v| !v.is_empty() && !is_managed_art(v))))
        .chain([store_header]);

    for value in candidates.flatten().filter(|v| !v.is_empty()) {
        let value = match &capsule {
            Some((plain, url)) if value == plain.as_str() => *url,
            _ => value,
        };
        visit(value);
    }
}

/// Card / Focus cover chain (`collectionCoverSources`), in order: the cover
/// set by hand (`art.json`), the metadata's, the store's... A cover a store
/// extension's server gave ([`EXT_COVER_KEY`]) goes before a fetched metadata
/// cover, never before one chosen by hand. The Steam store's portrait
/// ([`STEAM_CAPSULE_KEY`]) replaces the plain CDN path of its app, and goes
/// before any wide picture.
pub fn card_cover(ctx: &ArtContext<'_>, game: &CollectionGame) -> Vec<ImageRef> {
    let mut chain = Vec::new();
    visit_covers(game, |value| {
        let item = if ArtContext::is_local(value) {
            match ctx.resolve(value) {
                Some(item) => item,
                None => return,
            }
        } else {
            format_remote(value, &game.runner)
        };
        push_unique(&mut chain, item);
    });
    if chain.last() != Some(&ImageRef::Fallback) {
        chain.push(ImageRef::Fallback);
    }
    chain
}

/// Stage / hero chain (`collectionStageArt`, which in the TS picks the first
/// hit and keeps only the Steam hero as fallback; here every step is kept), in
/// order:
pub fn stage_art(ctx: &ArtContext<'_>, game: &CollectionGame) -> Vec<ImageRef> {
    let mut chain = backdrop_chain(ctx, game, metadata_hero(game));
    for value in stage_covers(game) {
        if let Some(item) = ctx.resolve(value) {
            push_unique(&mut chain, item);
        }
    }
    chain
}

fn stage_covers(game: &CollectionGame) -> impl Iterator<Item = &str> {
    [
        present(game.overrides.as_ref().and_then(|o| o.art_cover.as_deref())),
        present(game.game.art_cover.as_deref()),
        present(game.game.art_square.as_deref()),
    ]
    .into_iter()
    .flatten()
    .filter(|v| !is_managed_art(v))
}

fn metadata_hero(game: &CollectionGame) -> Option<&str> {
    game.metadata.as_ref()?.hero_url.as_deref()
}

// Store metadata can reuse the game's portrait cover when it has no background.
fn showcase_hero(game: &CollectionGame) -> Option<&str> {
    metadata_hero(game).filter(|url| Some(*url) != game.game.art_square.as_deref())
}

/// Heroes and backgrounds only. A missing hero must not turn a cover into a full-screen picture.
pub fn backdrop_art(ctx: &ArtContext<'_>, game: &CollectionGame) -> Vec<ImageRef> {
    backdrop_chain(ctx, game, showcase_hero(game))
}

fn backdrop_chain(ctx: &ArtContext<'_>, game: &CollectionGame, metadata: Option<&str>) -> Vec<ImageRef> {
    let info = &game.game;
    let mut chain = Vec::new();

    let managed = [game.art.as_deref().and_then(|a| a.hero_url.as_deref()), metadata];
    for value in managed.into_iter().flatten().filter(|v| !v.is_empty()) {
        if let Some(item) = ctx.resolve(value) {
            push_unique(&mut chain, item);
        }
    }

    if let Some(id) = game.steam_app_id.as_deref() {
        let cached = ctx.paths.steam_hero(id);
        if cached.exists() {
            push_unique(&mut chain, ImageRef::File(cached));
        }
    }

    // The address the store lists, before the plain ones a newer app does not have.
    let listed_hero = steam_listed(game, "hero").map(|(_, url)| url);
    let background = [present(info.art_background.as_deref()), listed_hero];
    // The hero URLs; the last download URL is Steam's generated page
    // background, which is darkened and blurred: not a hero.
    let steam_id = game.steam_app_id.as_deref().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
    let steam_hero = steam_id.map(steam_hero_download_urls);
    let steam_hero = steam_hero.iter().flat_map(|urls| urls[..4].iter().map(|u| Some(u.as_str())));
    for value in background.into_iter().chain(steam_hero).flatten().filter(|v| !is_managed_art(v)) {
        if let Some(item) = ctx.resolve(value) {
            push_unique(&mut chain, item);
        }
    }
    chain
}

/// A possible hero or background for Showcase, without checking every file.
pub fn has_stage_source(game: &CollectionGame) -> bool {
    has_backdrop(None, game, showcase_hero(game))
}

/// Fast check equivalent to `!stage_art(ctx, game).is_empty()` without
/// allocating the URL list.
pub fn has_stage_art(ctx: &ArtContext<'_>, game: &CollectionGame) -> bool {
    has_backdrop(Some(ctx), game, metadata_hero(game))
        || stage_covers(game).any(|value| !ArtContext::is_local(value) || ctx.local_file(value).is_some())
}

/// Like [`has_stage_art`], excluding cover fallbacks.
pub fn has_backdrop_art(ctx: &ArtContext<'_>, game: &CollectionGame) -> bool {
    has_backdrop(Some(ctx), game, showcase_hero(game))
}

fn has_backdrop(ctx: Option<&ArtContext<'_>>, game: &CollectionGame, metadata: Option<&str>) -> bool {
    let available = |value| ctx.is_none_or(|ctx| !ArtContext::is_local(value) || ctx.local_file(value).is_some());
    let info = &game.game;
    let managed = [game.art.as_deref().and_then(|a| a.hero_url.as_deref()), metadata];
    for value in managed.into_iter().flatten().filter(|v| !v.is_empty()) {
        if available(value) {
            return true;
        }
    }
    if let Some(id) = game.steam_app_id.as_deref() {
        if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
            return true;
        }
        if ctx.is_none_or(|ctx| ctx.paths.steam_hero(id).exists()) {
            return true;
        }
    }
    let fallbacks = [steam_listed(game, "hero").map(|(_, url)| url), present(info.art_background.as_deref())];
    for value in fallbacks.into_iter().flatten().filter(|v| !is_managed_art(v)) {
        if available(value) {
            return true;
        }
    }
    false
}

/// Fast check equivalent to `!family_art(ctx, game, family).is_empty()`.
pub fn has_family_art(ctx: &ArtContext<'_>, game: &CollectionGame, family: CoverFamily) -> bool {
    let (custom, fetched) = match family {
        CoverFamily::Tall => return false,
        CoverFamily::Square => (
            game.art.as_deref().and_then(|a| a.cover_square_url.as_deref()),
            game.metadata.as_deref().and_then(|m| m.cover_square_url.as_deref()),
        ),
        CoverFamily::Wide => (
            game.art.as_deref().and_then(|a| a.cover_wide_url.as_deref()),
            game.metadata.as_deref().and_then(|m| m.cover_wide_url.as_deref()),
        ),
    };
    for value in [custom, fetched].into_iter().flatten().filter(|v| !v.is_empty()) {
        if value == "fallback" {
            continue;
        }
        if !ArtContext::is_local(value) || ctx.local_file(value).is_some() {
            return true;
        }
    }
    false
}

/// Where the picture a view draws for a cover family comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverOrigin {
    Own,
    Background,
    Tall,
}

impl CoverOrigin {
    /// Not a picture of the family: shown cropped from another one.
    pub fn is_cropped(self) -> bool {
        self != Self::Own
    }
}

/// The game's own pictures of `family`: the one set by hand (`art.json`),
/// then the fetched one (`metadata.json`); missing local files left out.
pub fn family_art(ctx: &ArtContext<'_>, game: &CollectionGame, family: CoverFamily) -> Vec<ImageRef> {
    let (custom, fetched) = match family {
        CoverFamily::Tall => return Vec::new(),
        CoverFamily::Square => (
            game.art.as_deref().and_then(|a| a.cover_square_url.as_deref()),
            game.metadata.as_deref().and_then(|m| m.cover_square_url.as_deref()),
        ),
        CoverFamily::Wide => (
            game.art.as_deref().and_then(|a| a.cover_wide_url.as_deref()),
            game.metadata.as_deref().and_then(|m| m.cover_wide_url.as_deref()),
        ),
    };
    let mut chain = Vec::new();
    for value in [custom, fetched].into_iter().flatten().filter(|v| !v.is_empty()) {
        let item = if ArtContext::is_local(value) { ctx.resolve(value) } else { Some(format_remote(value, &game.runner)) };
        if let Some(item) = item.filter(|i| *i != ImageRef::Fallback) {
            push_unique(&mut chain, item);
        }
    }
    chain
}

/// What a view of `family` draws, from the parts already resolved: `own`
/// ([`family_art`]), `stage` ([`stage_art`]) and `tall` ([`card_cover`]).
pub fn pick_family<T: Clone>(family: CoverFamily, own: &[T], stage: &[T], tall: &[T]) -> (Vec<T>, CoverOrigin) {
    let origin = family_origin(family, !own.is_empty(), !stage.is_empty());
    let behind = if family == CoverFamily::Wide && !stage.is_empty() { stage } else { tall };
    let chain = match origin {
        CoverOrigin::Own if family == CoverFamily::Tall => tall.to_vec(),
        CoverOrigin::Own => own.iter().chain(behind).cloned().collect(),
        CoverOrigin::Background => stage.to_vec(),
        CoverOrigin::Tall => tall.to_vec(),
    };
    (chain, origin)
}

/// Where [`pick_family`] takes the picture from, without building the
/// chain: `has_own` the game has art of the family, `has_stage` a
/// background.
pub fn family_origin(family: CoverFamily, has_own: bool, has_stage: bool) -> CoverOrigin {
    match family {
        CoverFamily::Tall => CoverOrigin::Own,
        _ if has_own => CoverOrigin::Own,
        CoverFamily::Wide if has_stage => CoverOrigin::Background,
        _ => CoverOrigin::Tall,
    }
}

/// The picture a view of `family` draws for `game`, and where it comes
/// from (see [`pick_family`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FamilyCover {
    pub chain: Vec<ImageRef>,
    pub origin: CoverOrigin,
}

/// [`pick_family`] for one game: every cover request goes through it (the
/// app through the parts it keeps per game).
pub fn family_cover(ctx: &ArtContext<'_>, game: &CollectionGame, family: CoverFamily) -> FamilyCover {
    let own = family_art(ctx, game, family);
    let stage = if family == CoverFamily::Wide { stage_art(ctx, game) } else { Vec::new() };
    let (chain, origin) = pick_family(family, &own, &stage, &card_cover(ctx, game));
    FamilyCover { chain, origin }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests_support::game_with;
    use std::fs;

    fn setup() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        fs::create_dir_all(paths.art_dir().join("sideload_x")).unwrap();
        fs::create_dir_all(paths.heroes_dir()).unwrap();
        fs::create_dir_all(paths.metadata_art_dir()).unwrap();
        (dir, paths)
    }

    #[test]
    fn cover_chain_order_and_epic_params() {
        let (_d, paths) = setup();
        fs::write(paths.art_dir().join("sideload_x/cover-1.png"), b"x").unwrap();
        let ctx = ArtContext::new(&paths, None);
        let g = game_with("x", "legendary", |info, art, metadata, meta, overrides| {
            info.art_square = Some("https://cdn/epic-square".into());
            info.art_cover = Some("https://cdn/epic-cover".into());
            art.cover_url = Some("localart://art/sideload_x/cover-1.png".into());
            metadata.cover_url = Some("https://images.igdb.com/c.jpg".into());
            meta.steam_app_id = Some("42".into());
            overrides.art_square = Some("https://cdn/override".into());
        });
        let chain = card_cover(&ctx, &g);
        assert_eq!(
            chain,
            vec![
                ImageRef::File(paths.art_dir().join("sideload_x/cover-1.png")),
                ImageRef::Url("https://images.igdb.com/c.jpg?h=400&resize=1&w=300".into()),
                ImageRef::Url("https://cdn/override?h=400&resize=1&w=300".into()),
                ImageRef::Url("https://cdn/epic-square?h=400&resize=1&w=300".into()),
                ImageRef::Url("https://cdn/epic-cover?h=400&resize=1&w=300".into()),
                ImageRef::Url(steam_library_cover("42") + "?h=400&resize=1&w=300"),
                ImageRef::Url(steam_header_image("42") + "?h=400&resize=1&w=300"),
                ImageRef::Fallback,
            ]
        );
    }

    #[test]
    fn the_steam_store_s_portrait_replaces_the_plain_cdn_one_while_the_game_is_its_app() {
        let (_d, paths) = setup();
        let ctx = ArtContext::new(&paths, None);
        let capsule = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/42/abc/library_capsule_2x.jpg";
        let game = |app: &str, url: &str| {
            game_with("steam_42", "sideload", |info, _, metadata, meta, _| {
                info.art_square = Some(steam_library_cover("42"));
                info.art_cover = Some(steam_header_image("42"));
                metadata.cover_url = Some(steam_library_cover("42"));
                metadata.extra.insert(STEAM_CAPSULE_KEY.into(), serde_json::json!({ "appId": app, "url": url }));
                meta.steam_app_id = Some("42".into());
            })
        };
        let urls = |g: &CollectionGame| card_cover(&ctx, g);
        assert_eq!(
            urls(&game("42", capsule)),
            [ImageRef::Url(capsule.into()), ImageRef::Url(steam_header_image("42")), ImageRef::Fallback],
            "the plain path may hold a grey placeholder"
        );
        let without = [ImageRef::Url(steam_library_cover("42")), ImageRef::Url(steam_header_image("42")), ImageRef::Fallback];
        assert_eq!(urls(&game("7", capsule)), without, "the portrait of the app the game was linked to before");
        assert_eq!(urls(&game("42", "")), without, "the store lists none");
    }

    #[test]
    fn a_store_s_fetched_cover_beats_a_fetched_metadata_cover_but_not_one_chosen_by_hand() {
        let (_d, paths) = setup();
        let store = paths.root.join("extensions/data/romm/covers/x-0123456789ab.png");
        fs::create_dir_all(store.parent().unwrap()).unwrap();
        fs::write(&store, b"x").unwrap();
        fs::write(paths.art_dir().join("sideload_x/cover-1.png"), b"x").unwrap();
        let ctx = ArtContext::new(&paths, None);
        let file = store.to_string_lossy().into_owned();
        let game = |own_art: bool, square: &str, source: Option<&str>, locked: bool| {
            game_with("x", "sideload", |info, art, metadata, meta, _| {
                info.art_square = Some(square.into());
                metadata.cover_url = Some("https://images.igdb.com/c.jpg".into());
                if let Some(source) = source {
                    metadata.field_sources.insert("cover".into(), source.into());
                }
                if locked {
                    metadata.extra.insert("lockedFields".into(), serde_json::json!(["cover"]));
                }
                if own_art {
                    art.cover_url = Some("localart://art/sideload_x/cover-1.png".into());
                }
                meta.extra.insert(EXT_COVER_KEY.into(), serde_json::json!({ "url": "http://nas/c.png", "file": file }));
            })
        };
        let first_two = |g: &CollectionGame| card_cover(&ctx, g).into_iter().take(2).collect::<Vec<_>>();
        let igdb = ImageRef::Url("https://images.igdb.com/c.jpg".into());
        let fetched = ImageRef::File(store.clone());
        assert_eq!(first_two(&game(false, &file, Some("igdb"), false)), [fetched.clone(), igdb.clone()]);
        assert_eq!(first_two(&game(false, &file, None, false)), [fetched.clone(), igdb.clone()]);
        // Chosen by hand: typed in the metadata, its field locked, or a picture of the user's own.
        assert_eq!(first_two(&game(false, &file, Some("manual"), false)), [igdb.clone(), fetched.clone()]);
        assert_eq!(first_two(&game(false, &file, Some("igdb"), true)), [igdb.clone(), fetched.clone()]);
        assert_eq!(first_two(&game(true, &file, Some("igdb"), false))[0], ImageRef::File(paths.art_dir().join("sideload_x/cover-1.png")));
        // The game's square art is another one (the user's): the store's file is not promoted.
        let other = game(false, "https://example.org/mine.png", Some("igdb"), false);
        assert_eq!(first_two(&other), [igdb, ImageRef::Url("https://example.org/mine.png".into())]);
    }

    #[test]
    fn covers_alone_do_not_qualify_for_showcase() {
        let (_d, paths) = setup();
        let ctx = ArtContext::new(&paths, None);
        let cover = "https://example.org/portrait.png";
        for index in 0..3 {
            let game = game_with("x", "sideload", |info, _, _, _, overrides| match index {
                0 => overrides.art_cover = Some(cover.into()),
                1 => info.art_cover = Some(cover.into()),
                _ => info.art_square = Some(cover.into()),
            });
            assert!(has_stage_art(&ctx, &game));
            assert_eq!(stage_art(&ctx, &game), [ImageRef::Url(cover.into())]);
            assert!(!has_stage_source(&game));
            assert!(!has_backdrop_art(&ctx, &game));
            assert!(backdrop_art(&ctx, &game).is_empty());
        }
    }

    #[test]
    fn showcase_skips_a_square_reused_as_a_metadata_hero_but_keeps_a_custom_one() {
        let (_d, paths) = setup();
        let ctx = ArtContext::new(&paths, None);
        let square = "https://cdn/square.jpg";
        let hero = "https://cdn/hero.jpg";
        let cover = "https://cdn/override.jpg";
        let urls = |values: &[&str]| values.iter().map(|s| ImageRef::Url((*s).into())).collect::<Vec<_>>();
        for (custom, fetched, showcase, classic) in [
            (None, square, urls(&[]), urls(&[square, cover])),
            (None, hero, urls(&[hero]), urls(&[hero, cover, square])),
            (Some(square), hero, urls(&[square, hero]), urls(&[square, hero, cover])),
        ] {
            let game = game_with("x", "legendary", |info, art, metadata, _, overrides| {
                info.art_square = Some(square.into());
                info.art_cover = Some(square.into());
                overrides.art_cover = Some(cover.into());
                art.hero_url = custom.map(str::to_owned);
                metadata.hero_url = Some(fetched.into());
            });
            assert!(has_stage_art(&ctx, &game));
            assert_eq!(stage_art(&ctx, &game), classic);
            assert_eq!(has_stage_source(&game), !showcase.is_empty());
            assert_eq!(has_backdrop_art(&ctx, &game), !showcase.is_empty());
            assert_eq!(backdrop_art(&ctx, &game), showcase);
        }
    }

    #[test]
    fn a_listed_stage_source_may_still_be_missing_on_disk() {
        let (_d, paths) = setup();
        let ctx = ArtContext::new(&paths, None);
        let game = game_with("x", "sideload", |_, art, _, _, _| {
            art.hero_url = Some("localart://art/sideload_x/scene.png".into());
        });
        assert!(has_stage_source(&game));
        assert!(!has_stage_art(&ctx, &game));
        assert!(!has_backdrop_art(&ctx, &game));
        fs::write(paths.art_dir().join("sideload_x/scene.png"), b"x").unwrap();
        assert!(has_stage_art(&ctx, &game));
        assert!(has_backdrop_art(&ctx, &game));
        assert!(!has_stage_source(&game_with("bare", "sideload", |_, _, _, _, _| {})));
    }

    #[test]
    fn stage_chain_prefers_custom_then_metadata_then_cached_hero() {
        let (_d, paths) = setup();
        fs::write(paths.art_dir().join("sideload_x/hero-1.png"), b"x").unwrap();
        fs::write(paths.metadata_art_dir().join("h.jpg"), b"x").unwrap();
        fs::write(paths.heroes_dir().join("42.jpg"), b"x").unwrap();
        let ctx = ArtContext::new(&paths, None);
        let g = game_with("x", "legendary", |info, art, metadata, meta, _o| {
            info.art_background = Some("https://cdn/bg.jpg".into());
            info.art_cover = Some("https://cdn/cover.jpg".into());
            info.art_square = Some("https://cdn/square.jpg".into());
            art.hero_url = Some("localart://art/sideload_x/hero-1.png".into());
            metadata.hero_url = Some("localart://metadata-art/h.jpg".into());
            meta.steam_app_id = Some("42".into());
        });
        assert_eq!(
            stage_art(&ctx, &g),
            vec![
                ImageRef::File(paths.art_dir().join("sideload_x/hero-1.png")),
                ImageRef::File(paths.metadata_art_dir().join("h.jpg")),
                ImageRef::File(paths.heroes_dir().join("42.jpg")),
                ImageRef::Url("https://cdn/bg.jpg".into()),
                ImageRef::Url(steam_library_hero("42")),
                ImageRef::Url("https://cdn.cloudflare.steamstatic.com/steam/apps/42/library_hero.jpg".into()),
                ImageRef::Url("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/42/library_hero_2x.jpg".into()),
                ImageRef::Url("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/42/library_hero.jpg".into()),
                ImageRef::Url("https://cdn/cover.jpg".into()),
                ImageRef::Url("https://cdn/square.jpg".into()),
            ]
        );
        let classic = stage_art(&ctx, &g);
        assert_eq!(backdrop_art(&ctx, &g), &classic[..classic.len() - 2]);
        let bare = game_with("y", "sideload", |_, _, _, _, _| {});
        assert!(stage_art(&ctx, &bare).is_empty());
        let hashed = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/43/18dc125/library_hero_2x.jpg";
        let listed = game_with("z", "sideload", |_, _, metadata, meta, _| {
            meta.steam_app_id = Some("43".into());
            metadata.extra.insert(STEAM_CAPSULE_KEY.into(), serde_json::json!({ "appId": "43", "url": "", "hero": hashed }));
        });
        assert_eq!(stage_art(&ctx, &listed)[0], ImageRef::Url(hashed.into()), "the plain Steam paths may be 404");
        assert_eq!(backdrop_art(&ctx, &listed), stage_art(&ctx, &listed));
    }
}
