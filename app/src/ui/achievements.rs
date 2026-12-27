use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_achievements::{AchievementGroup, AchievementSet, Grade, Section, Source};

use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;
use heronite_i18n::tr;

/// Let an eligible desktop game open setup even when the reader is still off.
pub fn can_find_files(game: &heronite_data::CollectionGame) -> bool {
    !crate::console::active()
        && crate::services::achievements::enabled()
        && !crate::ui::hidden_parts::hidden(heronite_package::ui_parts::UiPart::Achievements)
        && heronite_achievements::target::supports_local(game)
}

/// An achievement's icon; a locked one is dimmed and gets a small lock.
pub fn badge(image: Option<ImageSource>, unlocked: bool, grey: bool, size: f32) -> Div {
    let radius = px((size * 0.22).round());
    let mut d = div().relative().flex_none().size(px(size)).rounded(radius).bg(theme::ink_a(0.08));
    let art = match image {
        Some(src) => img(src).size_full().rounded(radius).object_fit(ObjectFit::Cover).grayscale(grey).into_any_element(),
        None => {
            let tint = if unlocked { theme::achievement_gold() } else { theme::text_muted() };
            icon(Icon::Trophy, px(size * 0.55), tint).into_any_element()
        }
    };
    d = d.child(
        div()
            .flex()
            .items_center()
            .justify_center()
            .size_full()
            .rounded(radius)
            .overflow_hidden()
            .when(!unlocked, |d| d.opacity(0.55))
            .child(art),
    );
    if !unlocked && size >= 26. {
        let lock = (size * 0.44).min(18.);
        d = d.child(
            div()
                .absolute()
                .right(px(-3.))
                .bottom(px(-3.))
                .size(px(lock))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::rgb_a(26, 30, 37, 1.))
                .border_1()
                .border_color(theme::ink_a(0.12))
                // The disc over the artwork stays dark even in light themes.
                .child(icon(Icon::Lock, px(lock * 0.6), theme::white_a(0.7))),
        );
    }
    d
}

/// A progress bar, `fraction` in `0.0..=1.0`.
pub fn bar(fraction: f32, gold: bool, height: f32) -> Div {
    let fill: Hsla = if gold { theme::achievement_gold().into() } else { theme::accent().into() };
    div()
        .w_full()
        .h(px(height))
        .rounded_full()
        .bg(theme::ink_a(0.09))
        .overflow_hidden()
        .child(div().h_full().rounded_full().bg(fill).w(relative(fraction.clamp(0., 1.))))
}

/// "2.1%" in the colour of its rarity tier.
pub fn rarity_pill(percent: f32) -> Div {
    let colour = theme::rarity_colour(theme::rarity_tier(percent));
    div().px(px(6.)).rounded_full().bg(Hsla::from(colour).opacity(0.14)).text_size(px(11.)).text_color(colour).child(percent_label(percent))
}

pub fn percent_label(percent: f32) -> String {
    format!("{}%", heronite_i18n::decimal(percent as f64, 1))
}

/// A PlayStation trophy's grade, as the console names it.
pub fn grade_label(grade: Grade) -> &'static str {
    match grade {
        Grade::Platinum => tr!("Platinum"),
        Grade::Gold => tr!("Gold"),
        Grade::Silver => tr!("Silver"),
        Grade::Bronze => tr!("Bronze"),
    }
}

/// A source's name in the UI: its brand, or "Game files" and "Imported" (translated).
pub fn source_name(source: Source) -> SharedString {
    match source {
        Source::Local => tr!("Game files").into(),
        Source::Extension => tr!("Imported").into(),
        other => other.label().into(),
    }
}

/// Where a set comes from, in the UI: its source's name, with the name of the extension that imported it (the id of one no longer installed).
pub fn set_source_name(set: &AchievementSet) -> SharedString {
    match set.source {
        Source::Extension => tr!("Imported · {name}", name = crate::ui::hui::ext_display_name(&set.external_id)).into(),
        other => source_name(other),
    }
}

/// [`source_chip`] of a set, naming the extension that imported it.
pub fn set_chip(set: &AchievementSet) -> Div {
    chip(set.source, set_source_name(set))
}

pub fn source_chip(source: Source) -> Div {
    chip(source, source_name(source))
}

fn chip(source: Source, name: SharedString) -> Div {
    let dot = match source {
        Source::Steam => theme::rgb_a(102, 192, 244, 1.),
        Source::Gog => theme::rgb_a(164, 107, 220, 1.),
        Source::Epic => theme::rgb_a(217, 217, 217, 1.),
        Source::RetroAchievements => theme::rgb_a(240, 180, 41, 1.),
        // No brand: a neutral dot.
        Source::Local => theme::rgb_a(150, 160, 175, 1.),
        Source::Rpcs3 => theme::rgb_a(112, 128, 232, 1.),
        Source::ShadPs4 => theme::rgb_a(64, 156, 255, 1.),
        Source::Xenia => theme::rgb_a(92, 184, 72, 1.),
        // Not a store: the accent, like the extensions' own parts.
        Source::Extension => theme::accent(),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .px(px(7.))
        .py(px(2.))
        .rounded_full()
        .bg(theme::ink_a(0.08))
        .text_size(px(11.))
        .text_color(theme::ink_a(0.78))
        .child(div().size(px(6.)).rounded_full().bg(dot))
        .child(div().truncate().child(name))
}

pub fn gold_a(a: f32) -> Hsla {
    Hsla::from(theme::achievement_gold()).opacity(a)
}

/// "Oct 7", or "Oct 7, 2025" outside the current year.
pub fn short_day(date: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    let (month, d) = (heronite_i18n::month_short(date.month()), date.day());
    if date.year() == chrono::Local::now().year() {
        tr!("{month} {d}", month, d)
    } else {
        tr!("{month} {d}, {year}", month, d, year = date.year())
    }
}

/// "Oct 7, 2026".
pub fn long_day(date: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    tr!("{month} {d}, {year}", month = heronite_i18n::month_short(date.month()), d = date.day(), year = date.year())
}

/// "Updated just now", "Updated 5 min ago", "Updated 3 h ago", "Updated Oct 7".
pub fn synced_label(at: chrono::DateTime<chrono::Utc>) -> String {
    let mins = (chrono::Utc::now() - at).num_minutes();
    match mins {
        ..=0 => tr!("Updated just now").to_string(),
        1..=59 => tr!("Updated {n} min ago", n = mins),
        60..=1439 => tr!("Updated {n} h ago", n = mins / 60),
        _ if at.timestamp() <= 0 => tr!("Not updated yet").to_string(),
        _ => tr!("Updated {date}", date = short_day(at.with_timezone(&chrono::Local).date_naive())),
    }
}

/// The name of a section of a game's achievements (one of Steam's Achievement Sets): the developer's name, else "Base game" for Steam's unnamed base group (DLC id 0, or id `0` when the source gives no DLC id, as the client's schema), else "Other achievements" (no known group).
pub fn section_label(group: Option<&AchievementGroup>) -> String {
    match group {
        Some(g) if !g.name.is_empty() => g.name.clone(),
        Some(g) if g.dlc_app_id == Some(0) || (g.dlc_app_id.is_none() && g.id == "0") => tr!("Base game").to_string(),
        _ => tr!("Other achievements").to_string(),
    }
}

/// "The Pale Reach · DLC · 3/8": a section's name, whether it needs a DLC (as far as the source says) and its unlocked/total count.
pub fn section_line(section: &Section) -> String {
    let name = section_label(section.group);
    let count = format!("{}/{}", section.unlocked(), section.total());
    if section.group.is_some_and(AchievementGroup::is_dlc) {
        format!("{name} · {} · {count}", tr!("DLC"))
    } else {
        format!("{name} · {count}")
    }
}
