//! A game's DLC, as the game page's card and the drawer list them.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::maintenance::human_size;
use heronite_data::steam_dlc::SteamDlc;
use heronite_i18n::tr;
use heronite_images::ImageRef;

use crate::icons::Icon;
use crate::theme;
use crate::ui::achievements::long_day;
use crate::ui::icon;

/// The store's header picture, 460×215, at the size of a row.
pub const PICTURE: (f32, f32) = (74., 35.);

pub fn picture_chain(dlc: &SteamDlc) -> Vec<ImageRef> {
    dlc.header_url().map(ImageRef::Url).into_iter().collect()
}

/// "23 of 65 installed", or how many there are when the game itself is not installed.
pub fn count_label(dlc: &[SteamDlc], game_installed: bool) -> String {
    let total = dlc.len();
    if game_installed {
        tr!("{n} of {total} installed", n = dlc.iter().filter(|d| d.in_game()).count(), total)
    } else {
        tr!("{n} owned", n = total)
    }
}

pub fn row(dlc: &SteamDlc, game: &str, game_installed: bool, picture: Option<ImageSource>) -> Div {
    let there = dlc.in_game();
    let dimmed = game_installed && !there;
    let added = dlc.added_at.and_then(|t| chrono::DateTime::from_timestamp(t, 0));
    let mut about: Vec<String> =
        added.map(|t| tr!("Added {date}", date = long_day(t.with_timezone(&chrono::Local).date_naive()))).into_iter().collect();
    if dlc.size_bytes > 0 {
        about.push(human_size(dlc.size_bytes));
    }
    let frame = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(PICTURE.0))
        .h(px(PICTURE.1))
        .rounded(px(5.))
        .overflow_hidden()
        .bg(theme::ink_a(0.06))
        .when(dimmed, |d| d.opacity(0.45))
        .child(match picture {
            Some(src) => img(src).size_full().rounded(px(5.)).object_fit(ObjectFit::Cover).into_any_element(),
            None => icon(Icon::Extension, px(17.), theme::ink_a(0.4)).into_any_element(),
        });
    let state = game_installed.then(|| {
        let ink: Hsla = if there { theme::success().into() } else { theme::ink_a(0.6) };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.))
            .text_size(px(12.))
            .text_color(ink)
            .when(there, |d| d.child(icon(Icon::Check, px(14.), ink)))
            .child(if there { tr!("Installed") } else { tr!("Not installed") })
    });
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_w_0()
        .child(frame)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.33))
                        .truncate()
                        .map(|d| match dimmed {
                            true => d.text_color(theme::ink_a(0.78)),
                            false => d.font_weight(theme::W_BOLD).text_color(theme::text_bright()),
                        })
                        .child(dlc.short_name(game).to_owned()),
                )
                .child(div().text_size(px(12.)).text_color(theme::ink_a(0.6)).truncate().child(about.join(" · "))),
        )
        .children(state)
}
