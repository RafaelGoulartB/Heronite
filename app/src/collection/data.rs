//! Builds the Collection view models from `heronite-data`.

use std::sync::Arc;

use gpui_kit::{rgb, Rgba, SharedString};
use heronite_data::appearance::CoverLabel;
use heronite_data::collection::Game;
use heronite_data::collection::{self, FacetKind, RelatedKind};
use heronite_data::focus::focus_data;
use heronite_data::hltb::WikiCache;
use heronite_data::organize::{self, Organize};
use heronite_data::status::display_status;
use heronite_data::text::{format_timestamp, DateLocale};
use heronite_data::ui_state::UiState;
use heronite_data::{CollectionGame, GroupBy, Library, SortMode, ViewQuery};

use super::review_display::{provider_icon, score_name};
use super::vm::*;
use crate::icons::Icon;
use crate::theme;
use heronite_data::reviews::{display_scale, score_text};
use heronite_i18n::{tr, trn};

fn parse_hex(hex: &str) -> Rgba {
    let h = hex.trim_start_matches('#');
    u32::from_str_radix(h, 16).map(rgb).unwrap_or(rgb(0xe5e7eb))
}

/// A card whose caption is `caption` instead of the playtime.
/// `copies`: the game's copies when the card stands for all of them (none otherwise).
fn card_vm_with(g: &CollectionGame, playing: bool, caption: Option<Caption>, copies: &[&Game]) -> Arc<CardVm> {
    Arc::new(CardVm {
        key: g.key.clone().into(),
        title: g.title.clone().into(),
        caption: caption.unwrap_or_else(|| Caption {
            icon: Icon::AccessTime,
            text: collection::playtime_label(g.playtime_minutes).into(),
            muted: false,
            score: None,
            tint: None,
        }),
        installed: g.installed || copies.iter().any(|c| c.installed),
        playing,
        hidden: g.hidden,
        favourite: g.favourite,
        cover_key: g.key.clone().into(),
        copies: copies.len(),
        family: g.family.as_ref().map(|f| f.owner_name.trim().to_string().into()),
    })
}

/// The line under a card's cover: the value the list is sorted by, so the
/// order explains itself (the playtime for title, last played and playtime).
fn caption(g: &CollectionGame, sort: SortMode, sort_metric: Option<&str>, o: &Organize, locale: DateLocale) -> Option<Caption> {
    let shown = |icon, text: String| Caption { icon, text: text.into(), muted: false, score: None, tint: None };
    let missing = |icon, text: &str| Caption { icon, text: text.to_string().into(), muted: true, score: None, tint: None };
    Some(match sort {
        SortMode::Title | SortMode::LastPlayed | SortMode::Playtime => return None,
        SortMode::DateAdded => match o.added(g) {
            Some(d) => shown(Icon::Inbox, format_timestamp(d, locale)),
            None => missing(Icon::Inbox, tr!("Unknown")),
        },
        SortMode::TimesPlayed => match organize::times_played(g) {
            0 => missing(Icon::Replay, tr!("Never played")),
            n => shown(Icon::Replay, trn!(n, "{n} session", "{n} sessions")),
        },
        SortMode::InstallSize => match o.size(g).filter(|_| g.installed) {
            Some(bytes) => shown(Icon::FaHardDrive, heronite_epic::util::file_size_local(bytes as f64)),
            None if g.installed => missing(Icon::FaHardDrive, tr!("Size unknown")),
            None => missing(Icon::FaHardDrive, tr!("Not installed")),
        },
        SortMode::ReleaseDate => match g.details.release_date.as_deref().filter(|d| organize::release_ymd(d).is_some()) {
            Some(d) => shown(Icon::Event, format_timestamp(d, locale)),
            None => missing(Icon::Event, tr!("Unknown")),
        },
        SortMode::Rating => match o.my_score(g) {
            Some(score) => {
                let name = heronite_data::reviews::ScoreBand::from_score(f64::from(score) * 10.).label();
                Caption {
                    icon: Icon::Star,
                    text: name.into(),
                    muted: false,
                    score: Some(CaptionScore { value: score.to_string().into(), normalized: f64::from(score) * 10. }),
                    tint: None,
                }
            }
            None => missing(Icon::StarBorder, tr!("Not rated")),
        },
        SortMode::CriticReviews => category_rating_caption(g, true, &shown, &missing),
        SortMode::UserReviews => category_rating_caption(g, false, &shown, &missing),
        SortMode::MetacriticScore => {
            rating_caption(g, heronite_data::reviews::METACRITIC_SCORE, tr!("No Metacritic score"), &shown, &missing)
        }
        SortMode::IgdbCriticScore => {
            rating_caption(g, heronite_data::reviews::IGDB_CRITIC_SCORE, tr!("No IGDB critic score"), &shown, &missing)
        }
        SortMode::IgdbUserRating => rating_caption(g, heronite_data::reviews::IGDB_USER_RATING, tr!("No IGDB rating"), &shown, &missing),
        SortMode::GamedbCriticScore => {
            rating_caption(g, heronite_data::reviews::GAMEDB_CRITIC_SCORE, tr!("No GameDB score"), &shown, &missing)
        }
        SortMode::PlayniteCriticScore => {
            rating_caption(g, heronite_data::reviews::PLAYNITE_CRITIC_SCORE, tr!("No Playnite score"), &shown, &missing)
        }
        SortMode::LaunchboxCommunityRating => {
            rating_caption(g, heronite_data::reviews::LAUNCHBOX_COMMUNITY_RATING, tr!("No LaunchBox rating"), &shown, &missing)
        }
        SortMode::ManualScore => rating_caption(g, heronite_data::reviews::MANUAL_CRITIC_SCORE, tr!("No manual score"), &shown, &missing),
        SortMode::SteamReviewsAllTime => {
            rating_caption(g, heronite_data::reviews::STEAM_REVIEWS_ALL_TIME, tr!("No reviews"), &shown, &missing)
        }
        SortMode::SteamReviewsRecent => {
            rating_caption(g, heronite_data::reviews::STEAM_REVIEWS_RECENT, tr!("No reviews"), &shown, &missing)
        }
        SortMode::GogReviewsAllTime => rating_caption(g, heronite_data::reviews::GOG_REVIEWS_ALL_TIME, tr!("No reviews"), &shown, &missing),
        SortMode::EpicReviewsAllTime => {
            rating_caption(g, heronite_data::reviews::EPIC_REVIEWS_ALL_TIME, tr!("No reviews"), &shown, &missing)
        }
        SortMode::CommunityRating => custom_rating_caption(g, sort_metric, &shown, &missing),
    })
}

fn category_rating_caption(
    g: &CollectionGame,
    critic: bool,
    shown: &dyn Fn(Icon, String) -> Caption,
    missing: &dyn Fn(Icon, &str) -> Caption,
) -> Caption {
    let Some((id, rating)) = heronite_data::reviews::preferred_rating(g, critic) else {
        return missing(Icon::BarChart, if critic { tr!("No critic reviews") } else { tr!("No user reviews") });
    };
    score_caption(id, rating, shown, missing, tr!("No score"))
}

fn score_caption(
    id: &str,
    rating: &heronite_data::reviews::IntegrationRating,
    shown: &dyn Fn(Icon, String) -> Caption,
    missing: &dyn Fn(Icon, &str) -> Caption,
    missing_label: &str,
) -> Caption {
    let Some(score) = rating.score.map(|score| score.get()) else { return missing(Icon::BarChart, missing_label) };
    let name = score_name(id, Some(score), rating.qualitative_label(id));
    let value = score_text(score, rating.positive_reviews.is_some(), display_scale(id, rating.score_scale));
    let mut caption = shown(provider_icon(id), name.to_string());
    caption.score = Some(CaptionScore { value: value.into(), normalized: score });
    caption
}

fn custom_rating_caption(
    g: &CollectionGame,
    metric: Option<&str>,
    shown: &dyn Fn(Icon, String) -> Caption,
    missing: &dyn Fn(Icon, &str) -> Caption,
) -> Caption {
    let Some(metric) = metric else { return missing(Icon::BarChart, tr!("No rating")) };
    rating_caption(g, metric, tr!("No rating"), shown, missing)
}

fn rating_caption(
    g: &CollectionGame,
    field: &str,
    missing_label: &str,
    shown: &dyn Fn(Icon, String) -> Caption,
    missing: &dyn Fn(Icon, &str) -> Caption,
) -> Caption {
    if !heronite_data::reviews::rating_available(g, field) {
        return missing(Icon::BarChart, missing_label);
    }
    let Some(rating) = g.metadata.as_ref().and_then(|md| md.community_ratings.get(field)) else {
        return missing(Icon::BarChart, missing_label);
    };
    score_caption(field, rating, shown, missing, missing_label)
}

fn integration_review_url(g: &CollectionGame, id: &str, stored: Option<&str>) -> Option<SharedString> {
    let web = |url: &str| url.trim().starts_with("https://");
    if let Some(url) = stored.map(str::trim).filter(|url| web(url)) {
        return Some(url.to_owned().into());
    }
    if id.starts_with("igdb.") {
        let slug = g.metadata.as_ref()?.igdb_slug.as_deref()?;
        if !slug.is_empty() && slug.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
            return Some(format!("https://www.igdb.com/games/{slug}").into());
        }
    }
    if id.starts_with("steam.") {
        let steam_id = [g.steam_app_id.as_deref(), g.metadata.as_ref().and_then(|m| m.steam_app_id.as_deref())]
            .into_iter()
            .flatten()
            .find(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))?;
        return Some(format!("https://store.steampowered.com/app/{steam_id}/reviews/").into());
    }
    if id.starts_with("epic.") && g.game.runner == "legendary" {
        // A manually linked Epic product may differ from the library entry.
        // Its URL must come from the linked rating itself.
        let linked = g
            .metadata
            .as_ref()
            .and_then(|md| md.extra.get("sourceMatches"))
            .and_then(|matches| matches.get("epic"))
            .and_then(|m| m.get("pinned"))
            .and_then(serde_json::Value::as_bool)
            == Some(true);
        if linked {
            return None;
        }
        return g
            .game
            .extra
            .as_ref()
            .and_then(|extra| extra.get("storeUrl"))
            .or_else(|| g.game.rest.get("store_url"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|url| web(url))
            .map(Into::into);
    }
    None
}

fn integration_review_target(g: &CollectionGame, id: &str, stored: Option<&str>) -> Option<ReviewTarget> {
    if id.starts_with("gog.") {
        let valid_id = |id: &str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
        // A pinned GOG match takes precedence over the native library entry.
        let pinned = g
            .metadata
            .as_ref()
            .and_then(|md| md.extra.get("sourceMatches"))
            .and_then(|matches| matches.get("gog"))
            .filter(|m| m.get("pinned").and_then(serde_json::Value::as_bool) == Some(true))
            .and_then(|m| m.get("id").and_then(serde_json::Value::as_str))
            .filter(|id| valid_id(id));
        let native = (g.runner == "gog")
            .then_some(g.app_name.as_str())
            .filter(|id| valid_id(id))
            .or_else(|| g.meta.as_ref().filter(|m| m.source == "gog").and_then(|m| m.store_game_id.as_deref()).filter(|id| valid_id(id)));
        return pinned.or(native).map(|id| ReviewTarget::GogProduct(id.to_owned().into()));
    }
    integration_review_url(g, id, stored).map(ReviewTarget::Url)
}

/// The line under a cover for Settings → Appearance → "Under the cover";
/// `None` keeps the playtime. Title and Nothing hide the line.
fn chosen_caption(g: &CollectionGame, lib: &Library, ui: &UiState, o: &Organize) -> Option<Caption> {
    match theme::appearance().cover_label {
        CoverLabel::Auto => caption(g, ui.sort, ui.sort_metric.as_deref(), o, lib.date_locale),
        CoverLabel::Playtime | CoverLabel::Title | CoverLabel::Nothing => None,
        CoverLabel::LastPlayed => Some(match g.last_played.as_deref().and_then(days_since) {
            Some(days) => Caption { icon: Icon::History, text: days_ago(days).into(), muted: false, score: None, tint: None },
            None => Caption { icon: Icon::History, text: tr!("Never played").into(), muted: true, score: None, tint: None },
        }),
        CoverLabel::Status => display_status(g.status_raw.as_deref(), &lib.statuses).map(|st| Caption {
            icon: Icon::Flag,
            text: heronite_data::status::status_label(&st.name).to_string().into(),
            muted: false,
            score: None,
            tint: Some(theme::status_color(&st.slug).into()),
        }),
    }
}

/// The icon a section header of `by` shows instead of the status dot.
pub(super) fn group_icon(by: GroupBy) -> Option<Icon> {
    Some(match by {
        GroupBy::None | GroupBy::Status => return None,
        GroupBy::Category => Icon::Label,
        GroupBy::Store => Icon::Storefront,
        GroupBy::Platform => Icon::Tv,
        GroupBy::Emulator => Icon::Memory,
        GroupBy::Genre => Icon::Palette,
        GroupBy::Developer => Icon::Build,
        GroupBy::Series => Icon::Folder,
        GroupBy::GameMode => Icon::AccountCircle,
        GroupBy::Year => Icon::Event,
        GroupBy::Playtime => Icon::AccessTime,
        GroupBy::InstallSize => Icon::FaHardDrive,
        GroupBy::Installed => Icon::Download,
        GroupBy::CriticReviews | GroupBy::UserReviews => Icon::BarChart,
        GroupBy::MyScore => Icon::Star,
    })
}

/// The list's query: the search and the View menu's filters and sort (the
/// app's own conditions are [`CollectionView::keeps_game`](super::CollectionView::keeps_game)).
pub(super) fn view_query(ui: &UiState, search: &str) -> ViewQuery {
    ViewQuery {
        search: search.to_string(),
        install: ui.install_filter,
        facets: ui.facet_filters.clone(),
        sort: ui.sort,
        sort_metric: ui.sort_metric.clone(),
        descending: ui.sort_descending,
        favourites_only: ui.only.favourites,
        offline_only: ui.only.offline,
        age: ui.age,
        systems: ui.systems.clone(),
        emulators: ui.emulators.clone(),
    }
}

/// `keep`: the app's own conditions (categories, statuses, games with an update).
pub(super) fn build_groups(
    lib: &Library,
    ui: &UiState,
    search: &str,
    keep: &dyn Fn(&CollectionGame) -> bool,
    is_playing: &dyn Fn(&str) -> bool,
    launch_step: &dyn Fn(&str) -> Option<SharedString>,
    organize: &Organize,
    smart: &[organize::SmartSection],
) -> Vec<GroupVm> {
    let mut filtered = collection::filter_games_organized(&lib.games, &view_query(ui, search), keep, organize);
    if ui.group_copies {
        filtered = lib.copies.collapse(filtered);
    }
    let copies = |g: &Game| if ui.group_copies && lib.copies.get(&g.key).is_some() { lib.copies_of(&g.key) } else { Vec::new() };
    let card = |g: &Game| {
        // A launch that is preparing says its step under the cover.
        let step = launch_step(&g.key).map(|text| Caption { icon: Icon::Refresh, text, muted: false, score: None, tint: None });
        card_vm_with(g, is_playing(&g.key), step.or_else(|| chosen_caption(g, lib, ui, organize)), &copies(g))
    };
    let icon = group_icon(ui.group_by);
    organize::group_games_with(&filtered, ui.group_by, organize, smart)
        .into_iter()
        .map(|sg| GroupVm {
            collapsed: ui.group_by != GroupBy::None && ui.collapsed_groups.contains(&sg.id),
            show_header: ui.group_by != GroupBy::None,
            id: sg.id.clone().into(),
            name: sg.name.clone().into(),
            color: sg.color.map(parse_hex).unwrap_or(theme::status_color("custom")),
            icon,
            cards: sg.games.iter().map(card).collect(),
        })
        .collect()
}

/// The game's Steam tags for its Details, without the ones its genres,
/// themes, features or game modes already show.
fn steam_tags_shown(g: &CollectionGame, d: &heronite_data::focus::Details) -> Vec<String> {
    let shown: std::collections::HashSet<String> =
        [&d.genres, &d.themes, &d.features, &d.game_modes].into_iter().flatten().map(|v| heronite_data::text::facet_key(v)).collect();
    g.facets[FacetKind::Tag.index()].iter().filter(|t| !shown.contains(&t.key)).map(|t| t.value.clone()).collect()
}

/// The first plausible 4-digit year in a date as shown ("Oct 10, 2007",
/// "2011-04-19").
pub(super) fn year_in(date: &str) -> Option<i32> {
    let bytes = date.as_bytes();
    (0..bytes.len().saturating_sub(3)).find_map(|i| {
        let w = &bytes[i..i + 4];
        let edge = |j: Option<&u8>| j.is_none_or(|b| !b.is_ascii_digit());
        let alone = edge(i.checked_sub(1).and_then(|j| bytes.get(j))) && edge(bytes.get(i + 4));
        let y: i32 = std::str::from_utf8(w).ok().filter(|_| alone && w.iter().all(u8::is_ascii_digit))?.parse().ok()?;
        (1950..=2200).contains(&y).then_some(y)
    })
}

pub(super) fn focus_vm(lib: &Library, wiki: &WikiCache, g: &CollectionGame, playing: bool) -> FocusVm {
    let fd = focus_data(lib, g, wiki);
    let d = &fd.details;
    let mut rows = Vec::new();
    let text = |s: &str| DetailValue::Text(s.to_string().into());
    // Every value: Details shows one line of them and "+N" for the rest.
    let chips = |v: &[String], facet: Option<&'static str>| DetailValue::Chips {
        values: v.iter().map(|s| SharedString::from(s.clone())).collect(),
        facet,
    };

    if !d.developers.is_empty() {
        rows.push(DetailRow {
            field: DetailField::Developer,
            label: tr!("Developer").into(),
            value: chips(&d.developers, Some("developer")),
            split: false,
        });
    }
    if !d.publishers.is_empty() {
        rows.push(DetailRow {
            field: DetailField::Publisher,
            label: tr!("Publisher").into(),
            value: chips(&d.publishers, Some("publisher")),
            split: false,
        });
    }
    if let Some(series) = &d.series {
        rows.push(DetailRow {
            field: DetailField::Series,
            label: tr!("Series").into(),
            value: chips(std::slice::from_ref(series), Some("series")),
            split: false,
        });
    }
    let last_played = match g.last_played.as_deref().and_then(days_since) {
        Some(days) if days < 60 => Some(days_ago(days)),
        _ => fd.last_played.clone(),
    };
    rows.push(DetailRow {
        field: DetailField::LastPlayed,
        label: tr!("Last Played").into(),
        value: text(last_played.as_deref().unwrap_or(tr!("Never"))),
        split: false,
    });
    rows.push(DetailRow { field: DetailField::Playtime, label: tr!("Playtime").into(), value: text(&fd.playtime), split: false });
    if !d.features.is_empty() {
        rows.push(DetailRow {
            field: DetailField::Features,
            label: tr!("Features").into(),
            // Steam's features (no metadata) are not a filter.
            value: chips(&d.features, (!g.facets[FacetKind::Feature.index()].is_empty()).then_some("feature")),
            split: true,
        });
    }
    if !d.themes.is_empty() {
        rows.push(DetailRow {
            field: DetailField::Themes,
            label: tr!("Themes").into(),
            value: chips(&d.themes, Some("theme")),
            split: true,
        });
    }
    if !d.game_modes.is_empty() {
        rows.push(DetailRow {
            field: DetailField::GameModes,
            label: tr!("Game modes").into(),
            value: chips(&d.game_modes, Some("gameMode")),
            split: true,
        });
    }
    if d.platforms.len() > 1 {
        // The PC ones first: this is a PC launcher.
        let mut platforms = d.platforms.clone();
        platforms.sort_by_key(|p| !is_pc_platform(p));
        rows.push(DetailRow {
            field: DetailField::Platforms,
            label: tr!("Platforms").into(),
            value: chips(&platforms, Some("platform")),
            split: true,
        });
    }
    if !d.genres.is_empty() {
        rows.push(DetailRow {
            field: DetailField::Genres,
            label: tr!("Genres").into(),
            value: chips(&d.genres, Some("genre")),
            split: true,
        });
    }
    let steam_tags = steam_tags_shown(g, d);
    if !steam_tags.is_empty() {
        rows.push(DetailRow {
            field: DetailField::SteamTags,
            label: tr!("Steam tags").into(),
            value: chips(&steam_tags, Some("tag")),
            split: true,
        });
    }
    // Every board that rated it, in the order they are looked for.
    let age_shown = lib.settings.metadata.show_age_ratings;
    let boards = if age_shown { age_boards(lib, g) } else { Vec::new() };
    if !boards.is_empty() {
        rows.push(DetailRow { field: DetailField::AgeRating, label: tr!("Age rating").into(), value: chips(&boards, None), split: true });
    }
    if let Some(notes) = d.notes.as_ref().filter(|n| !n.is_empty()) {
        rows.push(DetailRow { field: DetailField::Notes, label: tr!("Notes").into(), value: text(notes), split: true });
    }

    let related = collection::related_games_for(g, &lib.games)
        .into_iter()
        .filter(|r| !r.games.is_empty())
        .map(|r| RelatedGroupVm {
            title: match r.kind {
                RelatedKind::Series => tr!("Same series").into(),
                RelatedKind::Developer => tr!("Same developer").into(),
                RelatedKind::Similar => tr!("Similar").into(),
            },
            games: r.games.iter().map(|x| related_game_vm(lib, x)).collect(),
        })
        .collect();

    let overview = if !d.description.trim().is_empty() { Some(d.description.clone().into()) } else { None };
    let overview_html = d.description_html.as_deref().map(super::html::parse).filter(|b| !b.is_empty()).map(Arc::new);
    let metadata = g.metadata.as_ref();
    let mut community_ratings = Vec::new();
    if let Some(metadata) = metadata {
        for (id, rating) in &metadata.community_ratings {
            if !heronite_data::reviews::rating_available(g, id) {
                continue;
            }
            if rating.total_reviews == Some(0)
                || (rating.score.is_none() && rating.score_label.as_deref().is_none_or(|label| label.trim().is_empty()))
            {
                continue;
            }
            let critic = heronite_data::reviews::is_critic_rating(id, rating);
            let average = rating.kind.or_else(|| heronite_data::reviews::definition(id).map(|definition| definition.kind))
                == Some(heronite_data::reviews::RatingKind::AverageRating)
                || (rating.score_scale.is_some() && rating.positive_reviews.is_none());
            let detail = rating.total_reviews.map(|total| {
                if total == 0 {
                    tr!("No reviews").into()
                } else if critic {
                    trn!(total, "{count} critic review", "{count} critic reviews", count = heronite_i18n::grouped(total as i64)).into()
                } else if average {
                    trn!(total, "{count} rating", "{count} ratings", count = heronite_i18n::grouped(total as i64)).into()
                } else {
                    trn!(total, "{count} review", "{count} reviews", count = heronite_i18n::grouped(total as i64)).into()
                }
            });
            community_ratings.push(CommunityRatingVm {
                id: id.clone().into(),
                kind: rating.kind.or_else(|| heronite_data::reviews::definition(id).map(|definition| definition.kind)),
                score: rating.score.map(|s| s.get()),
                score_label: rating.qualitative_label(id).map(|label| label.to_owned().into()),
                percentage: rating.positive_reviews.is_some(),
                // Older IGDB user ratings were stored on the normalized
                // 100-point scale without their display scale.
                score_scale: display_scale(id, rating.score_scale),
                detail,
                review_target: integration_review_target(g, id, rating.review_url.as_deref()),
            });
        }
        // Keep a linked IGDB source discoverable when it has critic data but
        // no user rating. Never substitute the critic aggregate for a rating
        // from players.
        let igdb = heronite_data::reviews::IGDB_USER_RATING;
        if heronite_data::reviews::rating_available(g, igdb) && !community_ratings.iter().any(|rating| rating.id.as_ref() == igdb) {
            if let Some(critic) = metadata.community_ratings.get(heronite_data::reviews::IGDB_CRITIC_SCORE) {
                community_ratings.push(CommunityRatingVm {
                    id: igdb.into(),
                    kind: Some(heronite_data::reviews::RatingKind::AverageRating),
                    score: None,
                    score_label: Some(tr!("No user reviews").into()),
                    percentage: false,
                    score_scale: Some(10.0),
                    detail: None,
                    review_target: integration_review_target(g, igdb, critic.review_url.as_deref()),
                });
            }
        }
    }
    FocusVm {
        key: g.key.clone().into(),
        title: g.title.clone().into(),
        meta_line: fd.meta_line.clone().into(),
        cover_key: g.key.clone().into(),
        overview,
        overview_html,
        related,
        details: rows,
        age: age_vm(g),
        age_shown,
        hltb: fd.hltb.as_ref().filter(|h| h.main_story > 0. || h.main_extra > 0.).map(|h| HltbVm {
            main: Some(h.main_story as f32),
            extra: Some(h.main_extra as f32),
            complete: Some(h.completionist as f32),
            played_hours: g.playtime_minutes as f32 / 60.,
            link: h.game_web_link.clone().filter(|l| l.starts_with("https://")).map(Into::into),
            name: h
                .game_name
                .clone()
                .filter(|n| heronite_data::text::title_key(n) != heronite_data::text::title_key(&g.title))
                .map(Into::into),
            close: h.is_close_match(),
            manual: h.is_manual_match(),
        }),
        hltb_checked: fd.hltb_checked,
        hltb_game_id: fd.hltb.as_ref().and_then(|h| h.game_id),
        release_year: d.release_date.as_deref().and_then(year_in),
        status: display_status(g.status_raw.as_deref(), &lib.statuses).map(|st| StatusVm {
            id: st.id.clone().into(),
            name: heronite_data::status::status_label(&st.name).to_string().into(),
            color: theme::status_color(&st.slug),
        }),
        community_ratings,
        review_priority: heronite_data::reviews::native_review_provider(g).map(Into::into),
        library: library_label(g).into(),
        install_size: d.install_size.clone().filter(|s| s != "0").map(Into::into),
        installed: g.installed,
        playing,
        favourite: g.favourite,
        playtime: fd.playtime.clone().into(),
        last_played: last_played.map(Into::into),
    }
}

/// The Details panel's Library: the source, with who shares a game of the
/// Steam Family (and that someone else was playing it at the last read).
fn library_label(g: &CollectionGame) -> String {
    let Some(f) = &g.family else { return g.source_label.to_string() };
    let owner = f.owner_name.trim();
    match (owner.is_empty(), f.in_use) {
        (true, false) => g.source_label.to_string(),
        (true, true) => tr!("{library} (in use by another member)", library = g.source_label).to_string(),
        (false, false) => tr!("{library}, shared by {owner}", library = g.source_label, owner = owner).to_string(),
        (false, true) => {
            tr!("{library}, shared by {owner} (in use by another member)", library = g.source_label, owner = owner).to_string()
        }
    }
}

/// "ESRB T", "PEGI 12"... of every board that rated `g`, in
/// [`Library::age_order`].
fn age_boards(lib: &Library, g: &CollectionGame) -> Vec<String> {
    let ratings = g.metadata.as_ref().map(|m| m.age_ratings.as_slice()).unwrap_or_default();
    lib.age_order
        .iter()
        .filter_map(|b| ratings.iter().find(|r| r.board() == Some(*b)).map(|r| format!("{} {}", b.name(), r.badge())))
        .collect()
}

fn age_vm(g: &CollectionGame) -> Option<AgeVm> {
    let shown = g.age_rating.as_ref()?;
    Some(AgeVm {
        board: shown.board().map_or("", |b| b.name()).into(),
        badge: shown.badge().into(),
        title: shown.title().into(),
        reasons: shown.descriptors.join(", ").into(),
        min_age: shown.min_age(),
    })
}

fn is_pc_platform(name: &str) -> bool {
    let n = name.to_lowercase();
    ["pc", "windows", "linux", "mac", "steamos", "dos"].iter().any(|w| n.split(|c: char| !c.is_alphanumeric()).any(|part| part == *w))
}

fn related_game_vm(lib: &Library, g: &CollectionGame) -> RelatedGameVm {
    let status = display_status(g.status_raw.as_deref(), &lib.statuses);
    let line = if g.playtime_minutes > 0 {
        collection::format_playtime_minutes(g.playtime_minutes)
    } else {
        status.map_or_else(|| tr!("Never played").to_string(), |st| heronite_data::status::status_label(&st.name).to_string())
    };
    RelatedGameVm {
        key: g.key.clone().into(),
        title: g.title.clone().into(),
        cover_key: g.key.clone().into(),
        status_color: status.map(|st| theme::status_color(&st.slug)),
        line: line.into(),
    }
}

/// Whole local days from an RFC 3339 moment to today (0 = today).
pub(super) fn days_since(rfc3339: &str) -> Option<i64> {
    let at = chrono::DateTime::parse_from_rfc3339(rfc3339).ok()?.with_timezone(&chrono::Local);
    Some((chrono::Local::now().date_naive() - at.date_naive()).num_days().max(0))
}

/// "Today", "Yesterday", "3 days ago", "5 weeks ago", "4 months ago".
pub(super) fn days_ago(days: i64) -> String {
    match days {
        ..=0 => tr!("Today").to_string(),
        1 => tr!("Yesterday").to_string(),
        2..=13 => tr!("{days} days ago", days),
        14..=59 => tr!("{weeks} weeks ago", weeks = days / 7),
        _ => tr!("{months} months ago", months = days / 30),
    }
}

/// The day of a "YYYY-MM-DD..." text (a date or the start of a timestamp).
pub(super) fn parse_day(text: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(text.get(..10)?, "%Y-%m-%d").ok()
}

/// [`days_ago`] for a last-played moment: an RFC 3339 time, or just a day.
pub(super) fn played_ago(last_played: &str) -> Option<String> {
    let days = days_since(last_played).or_else(|| Some((chrono::Local::now().date_naive() - parse_day(last_played)?).num_days().max(0)))?;
    Some(days_ago(days))
}

#[cfg(test)]
mod hltb_year_tests {
    use super::year_in;

    #[test]
    fn the_year_of_a_shown_date() {
        assert_eq!(year_in("Oct 10, 2007"), Some(2007));
        assert_eq!(year_in("2011-04-19"), Some(2011));
        assert_eq!(year_in("19 abr. 2011"), Some(2011));
        assert_eq!(year_in("TBA"), None);
        assert_eq!(year_in("12345"), None, "not part of a longer number");
        assert_eq!(year_in("1234"), None, "not a plausible year");
    }
}
