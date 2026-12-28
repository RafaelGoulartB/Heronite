//! Public Store descriptions. The Game Pass catalogue says nothing about the
//! current account's subscription or its right to install a particular title.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::{anyhow, ensure, Result};
use heronite_data::xbox::valid_product_id;
use heronite_i18n::tr;
use heronite_launch::xbox::pc::market;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::live::http::{Http, Net, Request};

const PC_GAMES: &str = "fdd9e2a7-0fee-49f6-ad69-4354098401ff";
const STORE: &str = "https://displaycatalog.mp.microsoft.com/v7.0/products";
// A hundred full Store descriptions average 6 MiB. Leave headroom under
// ureq's 10 MiB response limit and reuse the connection between batches.
const BATCH: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Product {
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
    pub bytes: Option<u64>,
}

pub fn game_pass() -> Result<Vec<Product>> {
    let market = market();
    let language = heronite_i18n::current().code();
    let http = Net::default();
    let url =
        Url::parse_with_params("https://catalog.gamepass.com/sigls/v2", [("id", PC_GAMES), ("language", language), ("market", &market)])?;
    let rows: Vec<Value> = serde_json::from_str(&get(&http, url)?)?;
    // The first row describes the list itself, the rest each name one product.
    ensure!(rows.first().is_some_and(|r| r["siglId"] == PC_GAMES), "Unexpected Game Pass catalogue");
    let ids: Vec<_> = rows.iter().filter_map(|r| r["id"].as_str()).filter(|id| valid_product_id(id)).map(str::to_owned).collect();
    ensure!(!ids.is_empty(), "Empty Game Pass catalogue");
    resolve(&http, ids, &market, language)
}

/// Read a single Store listing, including the games in a bundle.
pub fn store_games(input: &str) -> Result<Vec<Product>> {
    lookup(&Net::default(), input, &market(), heronite_i18n::current().code())
}

fn lookup(http: &dyn Http, input: &str, market: &str, language: &str) -> Result<Vec<Product>> {
    let id = store_id(input).ok_or_else(|| anyhow!(tr!("Enter a Microsoft Store link or a 12-character product ID.")))?;
    resolve(http, vec![id], market, language).map_err(|_| anyhow!(tr!("Could not load this game from the Microsoft Store.")))
}

// Never request the pasted URL. Only a product ID goes to the public catalogue.
fn store_id(input: &str) -> Option<String> {
    let input = input.trim();
    if valid_product_id(input) {
        return Some(input.to_ascii_uppercase());
    }
    if input.len() > 4096 || input.contains('\\') || input.chars().any(char::is_control) {
        return None;
    }
    let url = Url::parse(input).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return None;
    }
    let path = url.path().trim_end_matches('/').to_ascii_lowercase();
    let mut parts = path.rsplit('/');
    let mut id = parts.next()?;
    match url.host_str()? {
        "apps.microsoft.com" if path.contains("/detail/") => {}
        "microsoft.com" | "www.microsoft.com" if path.contains("/store/") || path.contains("/p/") => {}
        "xbox.com" | "www.xbox.com" if path.contains("/games/store/") => {
            // Xbox edition links may end in a four-character SKU.
            if id.len() == 4 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
                id = parts.next()?;
            }
        }
        _ => return None,
    }
    valid_product_id(id).then(|| id.to_ascii_uppercase())
}

fn get(http: &dyn Http, url: Url) -> Result<String> {
    let (status, text) = http.send(Request::get(url.as_str(), Vec::new()))?;
    ensure!(status == 200, "Xbox catalogue returned HTTP {status}");
    Ok(text)
}

fn resolve(http: &dyn Http, mut ids: Vec<String>, market: &str, language: &str) -> Result<Vec<Product>> {
    let start = Instant::now();
    let languages = format!("{language},en-us,neutral");
    let mut seen = HashSet::new();
    let mut games = BTreeMap::new();
    // Editions like Minecraft: Java & Bedrock have no package of their own.
    // Follow up to two levels of bundles, returning each installable ID once.
    for _ in 0..=2 {
        ids.retain_mut(|id| {
            id.make_ascii_uppercase();
            valid_product_id(id) && seen.insert(id.clone())
        });
        ensure!(seen.len() <= 2048, "Too many Xbox catalogue entries");
        if ids.is_empty() {
            break;
        }
        let mut children = Vec::new();
        for batch in ids.chunks(BATCH) {
            ensure!(start.elapsed() < Duration::from_secs(60), "Xbox catalogue request timed out");
            let url = Url::parse_with_params(STORE, [("bigIds", batch.join(",").as_str()), ("market", market), ("languages", &languages)])?;
            let body = get(http, url)?;
            let reply: Reply<'_> = serde_json::from_str(&body)?;
            // A retired product with missing fields must not discard the rest of the batch.
            for raw in reply.products {
                let Ok(mut item) = serde_json::from_str::<Item>(raw.get()) else { continue };
                item.product_id.make_ascii_uppercase();
                if !batch.contains(&item.product_id) {
                    continue;
                }
                if let Some(game) = item.game() {
                    games.insert(game.id.clone(), game);
                } else if ["Game", "Bundle"].iter().any(|kind| item.product_kind.eq_ignore_ascii_case(kind)) {
                    item.children(&mut children);
                }
            }
        }
        ids = children;
    }
    let mut games: Vec<_> = games.into_values().collect();
    games.sort_by_cached_key(|g| g.name.to_lowercase());
    Ok(games)
}

// Borrow each product from the response. Only decode one at a time and
// skip descriptions, ratings, prices and videos.
#[derive(Deserialize)]
struct Reply<'a> {
    #[serde(rename = "Products", borrow)]
    products: Vec<&'a serde_json::value::RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Item {
    product_id: String,
    product_kind: String,
    localized_properties: Vec<Localized>,
    display_sku_availabilities: Vec<Offer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Localized {
    product_title: String,
    images: Option<Vec<Image>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Image {
    image_purpose: Option<String>,
    uri: Option<String>,
}

#[derive(Deserialize)]
struct Offer {
    #[serde(rename = "Sku")]
    sku: Sku,
}

#[derive(Deserialize)]
struct Sku {
    #[serde(rename = "Properties")]
    properties: Value,
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn text_eq(value: &Value, expected: &str) -> bool {
    value.as_str().is_some_and(|s| s.eq_ignore_ascii_case(expected))
}

impl Item {
    fn game(&self) -> Option<Product> {
        let text = self.localized_properties.first()?;
        let name = text.product_title.trim();
        if !self.product_kind.eq_ignore_ascii_case("Game") || name.is_empty() || name.len() > 512 || name.chars().any(char::is_control) {
            return None;
        }
        // Match Xodus get_content_id. The CLI accepts a product ID, not a
        // package choice, so a later x64 package cannot replace its first pick.
        let package = self
            .display_sku_availabilities
            .iter()
            .flat_map(|s| array(&s.sku.properties["Packages"]))
            .find(|p| array(&p["PlatformDependencies"]).iter().any(|d| d["PlatformName"] == "Windows.Desktop"))?;
        if package["ContentId"].as_str().is_none_or(str::is_empty)
            || !text_eq(&package["PackageFormat"], "MSIXVC")
            || !array(&package["Architectures"]).iter().any(|a| text_eq(a, "x64") || text_eq(a, "x86"))
        {
            return None;
        }
        let bytes = package["MaxDownloadSizeInBytes"].as_u64().filter(|b| *b > 0);
        let cover = text.images.as_deref().and_then(cover);
        Some(Product { id: self.product_id.clone(), name: name.to_owned(), cover, bytes })
    }

    fn children(&self, out: &mut Vec<String>) {
        for offer in &self.display_sku_availabilities {
            let bundled = &offer.sku.properties["BundledSkus"];
            // Some editions encode the array itself as a JSON string.
            let decoded = bundled.as_str().and_then(|s| serde_json::from_str(s).ok());
            let rows = array(decoded.as_ref().unwrap_or(bundled));
            out.extend(rows.iter().filter_map(|r| r["BigId"].as_str()).filter(|id| valid_product_id(id)).map(str::to_owned));
        }
    }
}

fn cover(images: &[Image]) -> Option<String> {
    for purpose in ["Poster", "BrandedKeyArt", "BoxArt", "Logo", "Screenshot"] {
        for raw in images.iter().filter(|i| i.image_purpose.as_deref() == Some(purpose)).filter_map(|i| i.uri.as_deref()) {
            let raw = raw.strip_prefix("https:").unwrap_or(raw);
            if raw.len() > 2048 || !raw.starts_with("//") {
                continue;
            }
            let Ok(mut url) = Url::parse(&format!("https:{raw}")) else { continue };
            if matches!(url.host_str(), Some("store-images.s-microsoft.com" | "store-images.microsoft.com"))
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && url.path().starts_with("/image/")
            {
                url.set_query(Some("w=600"));
                url.set_fragment(None);
                return Some(url.into());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::http::Fake;
    use serde_json::json;

    #[test]
    fn extracts_only_the_product_id_from_store_links() {
        for input in [
            " 9nxp44l49shj ",
            "https://apps.microsoft.com/detail/9nxp44l49shj?hl=pt-br&gl=BR",
            "https://apps.microsoft.com/store/detail/game/9NXP44L49SHJ/",
            "https://www.microsoft.com/en-us/p/game/9NXP44L49SHJ#details",
            "https://www.microsoft.com/store/productId/9NXP44L49SHJ",
            "https://www.xbox.com/pt-BR/games/store/game/9NXP44L49SHJ/0010",
        ] {
            assert_eq!(store_id(input).as_deref(), Some("9NXP44L49SHJ"), "{input}");
        }
        for input in [
            "9NXP44L49SH",
            "9NXP44L49SH?",
            "http://apps.microsoft.com/detail/9NXP44L49SHJ",
            "https://apps.microsoft.com.evil.invalid/detail/9NXP44L49SHJ",
            "https://user@apps.microsoft.com/detail/9NXP44L49SHJ",
            "https://apps.microsoft.com:8443/detail/9NXP44L49SHJ",
            "https://www.xbox.com/search?q=9NXP44L49SHJ",
            "https://apps.microsoft.com/detail/9NXP44L49SHJ%2F",
            "https://apps.microsoft.com/detail/9NXP44L49SHJ/test",
            "https://www.microsoft.com/account/9NXP44L49SHJ",
        ] {
            assert_eq!(store_id(input), None, "{input}");
        }
    }

    #[test]
    fn follows_a_store_edition_once_and_keeps_only_the_pc_game() {
        let edition = json!({"Products":[{"ProductId":"9NXP44L49SHJ","ProductKind":"Game","LocalizedProperties":[],
        "DisplaySkuAvailabilities":[{"Sku":{"Properties":{"Packages":null,"BundledSkus":[
            {"BigId":"9NBLGGH2JHXJ"},{"BigId":"9NXP44L49SHJ"},{"BigId":"../unsafe"},{"BigId":"9NBLGGH2JHXJ"}
        ]}}}]}]});
        let package = |platform: &str, size: u64| {
            json!({"ContentId":"example","PackageFormat":"MSIXVC","Architectures":["x64"],
            "PlatformDependencies":[{"PlatformName":platform}],"MaxDownloadSizeInBytes":size})
        };
        let game = json!({"Products":[null,{"LocalizedProperties":null},{"ProductId":"9NBLGGH2JHXJ","ProductKind":"Game",
        "LocalizedProperties":[{"ProductTitle":"Minecraft for Windows","Images":[
            {"ImagePurpose":"Poster","Uri":"//store-images.microsoft.com.evil.invalid/image/bad"},
            {"ImagePurpose":"BoxArt","Uri":"//store-images.s-microsoft.com/image/game"}
        ]}],"DisplaySkuAvailabilities":[{"Sku":{"Properties":{"Packages":[
            package("Windows.Xbox", 200),package("Windows.Universal", 300),package("Windows.Desktop", 100),
            package("Windows.Desktop", 100),package("Windows.Desktop", 400)
        ]}}}]}]});
        let http = Fake::new(&[(200, &edition.to_string()), (200, &game.to_string())]);
        let result = lookup(&http, "https://apps.microsoft.com/detail/9nxp44l49shj?tracking=discard", "BR", "pt-br").unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].id, "9NBLGGH2JHXJ");
        assert_eq!(result[0].bytes, Some(100));
        assert_eq!(result[0].cover.as_deref(), Some("https://store-images.s-microsoft.com/image/game?w=600"));
        let requests = http.sent();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|r| r.headers.is_empty()));
        assert!(requests[0].url.starts_with(&format!("{STORE}?bigIds=9NXP44L49SHJ&market=BR")));
        assert!(!requests[0].url.contains("tracking"));
        assert!(requests[1].url.contains("bigIds=9NBLGGH2JHXJ&market=BR"));
    }

    #[test]
    fn keeps_only_games_with_a_compatible_first_desktop_package() {
        let item = |id: &str, format: &str, arch: &str, platform: &str| {
            json!({"ProductId":id,"ProductKind":"game","LocalizedProperties":[{"ProductTitle":"Example"}],
            "DisplaySkuAvailabilities":[{"Sku":{"Properties":{"Packages":[{
                "ContentId":"example","PackageFormat":format,"Architectures":[arch],"PlatformDependencies":[{"PlatformName":platform}]
            }]}}}]})
        };
        let mut mixed = item("000000000005", "MSIXVC", "arm64", "Windows.Desktop");
        let next = item("000000000005", "MSIXVC", "x64", "Windows.Desktop");
        mixed["DisplaySkuAvailabilities"].as_array_mut().unwrap().push(next["DisplaySkuAvailabilities"][0].clone());
        let mut missing = item("000000000006", "MSIXVC", "x64", "Windows.Desktop");
        missing["DisplaySkuAvailabilities"][0]["Sku"]["Properties"]["Packages"][0]["ContentId"] = Value::Null;
        let reply = json!({"Products":[
            {"ProductId":"000000000001","ProductKind":"Game","LocalizedProperties":null},
            item("000000000002", "MSIXVC", "x64", "Windows.Xbox"),
            item("00000000000a", "msixvc", "X86", "Windows.Desktop"),
            item("000000000003", "MSIXVC", "arm64", "Windows.Desktop"),
            item("000000000004", "AppxBundle", "x64", "Windows.Desktop"),
            item("000000000007", "MSIXVC", "x64", "Windows.Universal"),
            mixed, missing
        ]});
        let http = Fake::new(&[(200, &reply.to_string())]);
        let ids = array(&reply["Products"]).iter().map(|p| p["ProductId"].as_str().unwrap().to_owned()).collect();
        let games = resolve(&http, ids, "DE", "de").unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id, "00000000000A");
        assert_eq!(games[0].bytes, None);
    }
}
