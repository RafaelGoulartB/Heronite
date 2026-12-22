use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::FacetKind;
use heronite_data::CollectionGame;
use heronite_emulation::catalog::guess_definition_id;

use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

const MAX_SHOWN: usize = 3;

pub fn store_icon(store: &str) -> Option<Icon> {
    Some(match store {
        // A Steam Family game plays through Steam.
        "Steam" | heronite_data::library::FAMILY_LABEL => Icon::BrandSteam,
        "Epic Games" => Icon::BrandEpicGames,
        "GOG" => Icon::BrandGog,
        "Amazon Games" => Icon::BrandAmazon,
        "Battle.net" => Icon::BrandBattleNet,
        "EA app" => Icon::BrandEa,
        "Ubisoft Connect" => Icon::BrandUbisoft,
        "Rockstar Games" => Icon::BrandRockstar,
        _ => return None,
    })
}

pub fn game_icons(games: &[impl std::ops::Deref<Target = CollectionGame>]) -> Vec<Icon> {
    let store = FacetKind::Store.index();
    once_each(games.iter().flat_map(|g| match emulator_icon(g) {
        Some(i) => vec![i],
        None if g.is_software() => vec![crate::pages::Page::Software.icon()],
        None => g.facets[store].iter().filter_map(|f| store_icon(&f.value)).collect(),
    }))
}

fn emulator_icon(g: &CollectionGame) -> Option<Icon> {
    let meta = g.meta.as_deref().filter(|m| m.launch_kind == "emulator" || m.source == "emulator")?;
    Some(crate::pages::emulators::icon::of_definition(&emulator_definition(meta.emulator_name.as_deref(), meta.emulator_id.as_deref())))
}

fn emulator_definition(name: Option<&str>, id: Option<&str>) -> String {
    let by_name = guess_definition_id(name);
    match id {
        Some(id) if by_name == "custom" => id.to_string(),
        _ => by_name,
    }
}

/// `icons` without the repeats, in order.
fn once_each(icons: impl Iterator<Item = Icon>) -> Vec<Icon> {
    let mut out = Vec::new();
    for i in icons {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out
}

fn shown(stores: &[Icon]) -> (&[Icon], Option<usize>) {
    if stores.len() <= MAX_SHOWN {
        (stores, None)
    } else {
        (&stores[..MAX_SHOWN - 1], Some(stores.len() - (MAX_SHOWN - 1)))
    }
}

pub fn chip(stores: &[Icon]) -> Option<Div> {
    if stores.is_empty() {
        return None;
    }
    let (logos, more) = shown(stores);
    Some(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.8))
            .h(px(21.))
            .px(px(5.8))
            .rounded(px(4.7))
            .bg(theme::black_a(0.62))
            .children(logos.iter().map(|i| icon(*i, px(13.9), theme::white_a(0.92))))
            .children(more.map(|n| {
                div()
                    .text_size(px(11.5))
                    .line_height(px(15.))
                    .font_weight(theme::W_BOLD)
                    .text_color(theme::white_a(0.7))
                    .child(format!("+{n}"))
            })),
    )
}
