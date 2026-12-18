//! Shared presentation for review scores in the sidebar and collection captions.

use gpui_kit::SharedString;
use heronite_i18n::tr;

use crate::icons::Icon;

pub(super) fn provider_icon(id: &str) -> Icon {
    match id.split('.').next().unwrap_or_default() {
        "metacritic" => Icon::BrandMetacritic,
        "igdb" => Icon::BrandIgdb,
        "steam" => Icon::BrandSteam,
        "gog" => Icon::BrandGog,
        "epic" => Icon::BrandEpicGames,
        _ => Icon::BarChart,
    }
}

pub(super) fn score_name(id: &str, score: Option<f64>, label: Option<&str>) -> SharedString {
    // Providers without a verdict use the same score bands as the sidebar.
    let name = label.map(str::to_owned).unwrap_or_else(|| {
        match score {
            Some(score) => heronite_data::reviews::ScoreBand::from_score(score).label(),
            None => tr!("Score"),
        }
        .to_string()
    });
    match id {
        heronite_data::reviews::STEAM_REVIEWS_RECENT => format!("{} - {name}", tr!("Last 30 days")).into(),
        _ => name.into(),
    }
}
