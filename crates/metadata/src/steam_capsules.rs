//! The portrait cover the Steam store lists for an app (`IStoreBrowseService/GetItems`
//! assets). Newer apps keep theirs only under a hashed address: their plain CDN
//! path ([`heronite_data::art::steam_library_cover`]) is 404, or a grey placeholder.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::http::Http;
use crate::steam_tags::USER_AGENT;

/// Apps per `GetItems` request.
pub const BATCH: usize = 50;
/// Where the store's asset paths (`asset_url_format`) are.
const ASSET_ROOT: &str = "https://shared.akamai.steamstatic.com/store_item_assets/";

/// The portrait cover of each app `GetItems` answered for: its hashed
/// address, or `None` when the store lists none of its own (none, only the
/// plain CDN one, or it no longer lists the app). Apps it did not answer for
/// are absent.
pub fn parse_items(body: &Value) -> Vec<(String, Option<String>)> {
    let items = body.pointer("/response/store_items").and_then(Value::as_array);
    items
        .into_iter()
        .flatten()
        .filter_map(|i| {
            // An app the store no longer lists comes back with `appid` 0.
            let id = ["appid", "id"].iter().find_map(|k| i.get(*k)?.as_u64().filter(|id| *id != 0))?;
            let listed = i.get("success").and_then(Value::as_i64) == Some(1);
            Some((id.to_string(), i.get("assets").filter(|_| listed).and_then(capsule_url)))
        })
        .collect()
}

fn capsule_url(assets: &Value) -> Option<String> {
    let file = ["library_capsule_2x", "library_capsule"].iter().find_map(|k| assets.get(*k)?.as_str().filter(|f| !f.is_empty()))?;
    // Not under a hash: the plain CDN path is that picture, already cached.
    if !file.contains('/') {
        return None;
    }
    let format = assets.get("asset_url_format")?.as_str().filter(|f| f.contains("${FILENAME}"))?;
    // `?t=` is when the assets last changed: the hashed path alone names the picture.
    let path = format.replace("${FILENAME}", file);
    let path = path.split('?').next().unwrap_or_default();
    Some(format!("{ASSET_ROOT}{path}"))
}

/// Asks Steam for the portrait covers of `ids` (at most [`BATCH`], digits only).
pub fn fetch(http: &Http, ids: &[String]) -> Result<Vec<(String, Option<String>)>> {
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
    fn the_cover_is_the_store_s_hashed_address() {
        let body = json!({"response": {"store_items": [
            {"id": 3405690, "appid": 3405690, "success": 1, "assets": {
                "asset_url_format": "steam/apps/3405690/${FILENAME}?t=1789751159",
                "library_capsule": "3e62e74/library_capsule.jpg",
                "library_capsule_2x": "3e62e74/library_capsule_2x.jpg",
                "header": "2d96aa1/header.jpg"}},
            {"id": 400, "appid": 400, "success": 1, "assets": {
                "asset_url_format": "steam/apps/400/${FILENAME}?t=1745368554",
                "library_capsule": "library_600x900.jpg"}},
            {"id": 12750, "appid": 0, "success": 15},
            {"id": 620, "appid": 620, "success": 1, "assets": {"asset_url_format": "steam/apps/620/${FILENAME}", "header": "header.jpg"}}
        ]}});
        assert_eq!(
            parse_items(&body),
            [
                (
                    "3405690".to_owned(),
                    Some(
                        "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/3405690/3e62e74/library_capsule_2x.jpg"
                            .to_owned()
                    )
                ),
                ("400".to_owned(), None),
                ("12750".to_owned(), None),
                ("620".to_owned(), None),
            ],
            "the 2x picture first; none of its own for an app with only the plain one, unlisted, or without a portrait"
        );
    }
}
