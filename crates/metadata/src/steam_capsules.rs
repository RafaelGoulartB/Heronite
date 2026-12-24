//! The portrait cover, the background and the header the Steam store lists for an app
//! (`IStoreBrowseService/GetItems` assets). Newer apps keep theirs only under a
//! hashed address: their plain CDN paths ([`heronite_data::art::steam_library_cover`],
//! [`heronite_data::art::steam_library_hero`]) are 404, or a grey placeholder.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::http::Http;
use crate::steam_tags::USER_AGENT;

/// Apps per `GetItems` request.
pub const BATCH: usize = 50;
/// Where the store's asset paths (`asset_url_format`) are.
const ASSET_ROOT: &str = "https://shared.akamai.steamstatic.com/store_item_assets/";

/// Where one picture of an app is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Picture {
    /// The store did not say (it no longer lists the app, or did not answer).
    #[default]
    Unknown,
    /// At the app's plain CDN path.
    Plain,
    /// At this address.
    At(String),
    /// The app has none.
    Missing,
}

impl Picture {
    /// The address, when it is not the plain CDN path.
    pub fn own(&self) -> Option<&str> {
        match self {
            Self::At(url) => Some(url),
            Self::Unknown | Self::Plain | Self::Missing => None,
        }
    }
}

/// The pictures the store lists for an app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listed {
    pub cover: Picture,
    pub hero: Picture,
    pub header: Picture,
}

/// The pictures of each app `GetItems` answered for (unknown for an app it
/// no longer lists). Apps it did not answer for are absent.
pub fn parse_items(body: &Value) -> Vec<(String, Listed)> {
    let items = body.pointer("/response/store_items").and_then(Value::as_array);
    items
        .into_iter()
        .flatten()
        .filter_map(|i| {
            // An app the store no longer lists comes back with `appid` 0.
            let id = ["appid", "id"].iter().find_map(|k| i.get(*k)?.as_u64().filter(|id| *id != 0))?;
            let listed = i.get("success").and_then(Value::as_i64) == Some(1);
            let pictures = i.get("assets").filter(|_| listed).map(|assets| Listed {
                // The plain CDN path is that picture, already cached. A few apps have a file of another name.
                cover: picture(assets, &["library_capsule_2x", "library_capsule"], |file| file.starts_with("library_600x900")),
                // Older apps have the small file only.
                hero: picture(assets, &["library_hero_2x", "library_hero"], |file| file == "library_hero_2x.jpg"),
                header: picture(assets, &["header"], |file| file == "header.jpg"),
            });
            Some((id.to_string(), pictures.unwrap_or_default()))
        })
        .collect()
}

/// The first of the assets `keys` the app has; `is_plain`: whether that file is at the plain CDN path.
fn picture(assets: &Value, keys: &[&str], is_plain: impl Fn(&str) -> bool) -> Picture {
    let Some(file) = keys.iter().find_map(|k| assets.get(*k)?.as_str().filter(|f| !f.is_empty())) else { return Picture::Missing };
    if is_plain(file) {
        return Picture::Plain;
    }
    asset_url(assets, file).map_or(Picture::Plain, Picture::At)
}

fn asset_url(assets: &Value, file: &str) -> Option<String> {
    let format = assets.get("asset_url_format")?.as_str().filter(|f| f.contains("${FILENAME}"))?;
    // `?t=` is when the assets last changed: the hashed path alone names the picture.
    let path = format.replace("${FILENAME}", file);
    let path = path.split('?').next().unwrap_or_default();
    Some(format!("{ASSET_ROOT}{path}"))
}

/// Asks Steam for the pictures of `ids` (at most [`BATCH`], digits only).
pub fn fetch(http: &Http, ids: &[String]) -> Result<Vec<(String, Listed)>> {
    let ids: Vec<Value> = ids.iter().filter_map(|id| id.parse::<u64>().ok()).map(|id| json!({ "appid": id })).collect();
    let input = json!({
        "ids": ids,
        "context": { "language": "english", "country_code": "US" },
        "data_request": { "include_assets": true },
    });
    let url = format!("{}/IStoreBrowseService/GetItems/v1/", http.endpoints.steam_api);
    let body: Value = http
        .get(url)
        .query(&[("input_json", input.to_string().as_str())])
        .header("User-Agent", USER_AGENT)
        .timeout_secs(20)
        .send_ok()?
        .json()?;
    if body.pointer("/response").is_none() {
        return Err(anyhow!("GetItems answered without a response"));
    }
    Ok(parse_items(&body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_are_at_the_store_s_hashed_addresses() {
        let body = json!({"response": {"store_items": [
            {"id": 3405690, "appid": 3405690, "success": 1, "assets": {
                "asset_url_format": "steam/apps/3405690/${FILENAME}?t=1789751159",
                "library_capsule": "3e62e74/library_capsule.jpg",
                "library_capsule_2x": "3e62e74/library_capsule_2x.jpg",
                "library_hero": "18dc125/library_hero.jpg",
                "library_hero_2x": "18dc125/library_hero_2x.jpg",
                "header": "2d96aa1/header.jpg"}},
            {"id": 400, "appid": 400, "success": 1, "assets": {
                "asset_url_format": "steam/apps/400/${FILENAME}?t=1745368554",
                "library_capsule": "library_600x900.jpg",
                "library_hero": "library_hero.jpg"}},
            {"id": 570, "appid": 570, "success": 1, "assets": {
                "asset_url_format": "steam/apps/570/${FILENAME}",
                "library_capsule_2x": "library_600x900_2x.jpg",
                "library_hero_2x": "library_hero_2x.jpg"}},
            {"id": 463150, "appid": 463150, "success": 1, "assets": {
                "asset_url_format": "steam/apps/463150/${FILENAME}?t=1",
                "library_capsule": "portrait.png"}},
            {"id": 12750, "appid": 0, "success": 15},
            {"id": 620, "appid": 620, "success": 1, "assets": {"asset_url_format": "steam/apps/620/${FILENAME}", "header": "header.jpg"}}
        ]}});
        let at = |path: &str| Picture::At(format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{path}"));
        let listed = |id: &str, cover, hero, header| (id.to_owned(), Listed { cover, hero, header });
        assert_eq!(
            parse_items(&body),
            [
                listed(
                    "3405690",
                    at("3405690/3e62e74/library_capsule_2x.jpg"),
                    at("3405690/18dc125/library_hero_2x.jpg"),
                    at("3405690/2d96aa1/header.jpg")
                ),
                listed("400", Picture::Plain, at("400/library_hero.jpg"), Picture::Missing),
                listed("570", Picture::Plain, Picture::Plain, Picture::Missing),
                listed("463150", at("463150/portrait.png"), Picture::Missing, Picture::Missing),
                listed("12750", Picture::Unknown, Picture::Unknown, Picture::Unknown),
                listed("620", Picture::Missing, Picture::Missing, Picture::Plain),
            ],
            "the 2x picture first; unknown for an app no longer listed; none for one without the picture"
        );
    }
}
