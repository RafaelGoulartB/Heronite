//! The scan explains the list of achievements separately from the file
//! that records unlocks. The former can exist before the first save.

use std::path::Path;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_achievements::sources::local::{locate::AppIdFrom, Issue, Report};
use heronite_achievements::Source;
use heronite_i18n::tr;

use super::{AchievementsDialog, Tab};
use crate::icons::Icon;
use crate::services::achievements::GameEntry;
use crate::theme;
use crate::ui::controls::{button_sm, card, error_box, help_text, icon_button_sm, row_lead, ButtonKind};
use crate::ui::heading::mark_box;
use crate::ui::tooltip;

fn explanation(issue: Issue) -> &'static str {
    match issue {
        Issue::Disabled => tr!("Scan again to resume reading files for this game."),
        Issue::MissingId => tr!("No Steam App ID found. Enter the number from the game’s Steam URL or select its numbered save folder."),
        Issue::AppIdChanged => tr!("A different Steam App ID was detected. Your achievements were kept. Enter the new App ID to switch games."),
        Issue::FolderUnavailable => tr!("Heronite can’t open this folder. Check the path and read permissions."),
        Issue::NoFiles => tr!("No unlock file found. Check the folder and App ID. Some games create the save on the first unlock."),
        Issue::InvalidState => tr!("Can’t read the save. Select the folder with the player’s achievements.json or achievements.ini."),
        Issue::ListAsSave => tr!("This is the achievement list. Choose your save folder outside steam_settings."),
        Issue::InvalidSchema => tr!("The achievement list in steam_settings/achievements.json is empty or unreadable."),
        Issue::NoSteamList => tr!("Save found, but the achievement list is unavailable. Check the Steam App ID and connection, or add steam_settings/achievements.json."),
        Issue::NoMatch => tr!("The save and the achievement list have no IDs in common. Check the game and Steam App ID."),
        Issue::SaveFailed => tr!("Couldn’t save the changes. Check that Heronite can write to its data folder."),
    }
}

fn line(id: &'static str, label: &'static str, value: String, icon: Icon) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .py(px(10.))
        .child(mark_box(icon, theme::text_muted()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(px(13.)).font_weight(theme::W_BOLD).child(label))
                .child(
                    div()
                        .id(id)
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(theme::text_muted())
                        .child(value.clone())
                        .tooltip(tooltip(value)),
                ),
        )
        .into_any_element()
}

fn details(report: &Report, entry: &GameEntry, expanded: bool, cx: &mut Context<AchievementsDialog>) -> Div {
    let found = &report.found;
    let mut rows = Vec::new();
    if report.issue == Some(Issue::AppIdChanged) {
        if let Some(previous) = entry.game.set(Source::Local) {
            let saved = format!("{} · {}", tr!("Steam App ID"), previous.external_id);
            rows.push(line("ach-previous-id", tr!("Saved copy"), saved, Icon::Trophy));
        }
    }
    if let Some((id, from)) = &found.app_id {
        let origin = match from {
            AppIdFrom::Pin => tr!("Manual").to_string(),
            AppIdFrom::Folder => tr!("Save folder").to_string(),
            AppIdFrom::File(path) => path.display().to_string(),
            AppIdFrom::LaunchSettings => tr!("Launch settings").to_string(),
            AppIdFrom::Collection => tr!("Collection").to_string(),
        };
        rows.push(line("ach-id-origin", tr!("Steam App ID"), format!("{id} · {origin}"), Icon::BrandSteam));
    }
    if let Some(path) = &found.schema {
        rows.push(line("ach-list-path", tr!("Achievement list"), path.display().to_string(), Icon::Checklist));
    } else if report.cached_list || matches!(report.issue, None | Some(Issue::NoMatch)) {
        let origin = if report.cached_list { tr!("Saved copy") } else { "Steam" };
        rows.push(line("ach-list-origin", tr!("Achievement list"), origin.to_owned(), Icon::Checklist));
    }
    if let Some(path) = found.state.as_ref().filter(|p| Some(*p) != found.schema.as_ref()) {
        rows.push(line("ach-state-path", tr!("Unlock file"), path.display().to_string(), Icon::Folder));
    }
    let mut folders = Vec::new();
    for dir in found.candidates.iter().filter_map(|file| file.parent()) {
        if !folders.contains(&dir) {
            folders.push(dir);
        }
    }
    if !folders.is_empty() {
        let icon = if expanded { Icon::ExpandLess } else { Icon::ExpandMore };
        let toggle = icon_button_sm(
            "ach-paths",
            ButtonKind::Ghost,
            icon,
            tr!("Folders checked ({n})", n = folders.len()),
            true,
            cx.listener(|this, _, _, cx| this.show_paths(cx)),
        );
        let mut paths = div().py(px(6.)).flex().flex_col().items_start().child(toggle);
        if expanded {
            paths = paths.child(div().w_full().pt(px(5.)).children(folders.into_iter().enumerate().map(|(i, dir)| checked(i, dir))));
        }
        rows.push(paths.into_any_element());
    }
    if rows.is_empty() {
        div()
    } else {
        card(rows)
    }
}

fn checked(i: usize, dir: &Path) -> impl IntoElement {
    let path = dir.display().to_string();
    div()
        .id(("checked-folder", i))
        .py(px(3.))
        .w_full()
        .truncate()
        .text_size(px(12.))
        .text_color(theme::text_muted())
        .child(path.clone())
        .tooltip(tooltip(path))
}

pub(super) fn view(entry: &GameEntry, expanded: bool, cx: &mut Context<AchievementsDialog>) -> Div {
    let mut body = div().flex().flex_col().gap(px(12.));
    if entry.local.forgotten {
        return body
            .child(help_text(tr!("Local copy removed. The next refresh can restore it. Choose Scan now to read the files immediately.")));
    }
    let Some(report) = entry.local.report.as_ref() else {
        let label =
            if entry.refreshing { tr!("Scanning…") } else { tr!("Scan to check the Steam App ID, achievement list and unlock file.") };
        return body.child(help_text(label));
    };
    match report.issue {
        Some(issue @ (Issue::Disabled | Issue::MissingId | Issue::NoFiles)) => body = body.child(help_text(explanation(issue))),
        Some(issue) => body = body.child(error_box(explanation(issue))),
        None => {
            if let Some(set) = entry.game.set(Source::Local) {
                let detail = if report.found.state.is_none() {
                    Some(tr!("List found. The unlock file may appear after your first achievement.").to_owned())
                } else if report.unmatched > 0 {
                    Some(tr!("Unmatched IDs in the save ({n})", n = report.unmatched))
                } else {
                    None
                };
                let view = button_sm("ach-show-local", ButtonKind::Glass, tr!("View all {n} →", n = set.total()))
                    .on_click(cx.listener(|this, _, window, cx| this.switch_to(Tab::List(Source::Local), window, cx)));
                body = body.child(
                    row_lead(
                        mark_box(Icon::Trophy, theme::achievement_gold()),
                        tr!("{got} of {total} unlocked", got = set.unlocked(), total = set.total()),
                        detail.as_deref(),
                        view,
                    )
                    .py(px(0.)),
                );
            }
        }
    }
    if report.unsaved.is_some() {
        body = body.child(help_text(tr!("Changes not saved. Heronite kept your previous settings and achievements.")));
    }
    body.child(details(report, entry, expanded, cx))
}
