use serde_json::json;

use super::*;

fn rules() -> Vec<HostRule> {
    ["api.example.org", "*.img.example.org"].iter().map(|r| HostRule::parse(r).unwrap()).collect()
}

fn keys<'a>(title: &'a str, ids: &'a Map<String, Value>, hashes: &'a Map<String, Value>) -> GameKeys<'a> {
    GameKeys { title, year: None, ids, hashes, own: "ext" }
}

fn mark(url: &str) -> String {
    heronite_images::public::marked(url)
}

fn all_fields() -> Vec<String> {
    heronite_data::settings::ALL_FIELDS.iter().map(|f| f.to_string()).collect()
}

#[test]
fn a_hit_by_the_pattern_code_is_sure_only_when_it_is_that_code() {
    let ids: Map<String, Value> = [("ext".to_owned(), json!("RJ123456")), ("steam".to_owned(), json!("620"))].into_iter().collect();
    let hashes = Map::new();
    let found = json!([
        { "id": "RJ999999", "title": "Another", "matchedBy": { "id": "ext" } },
        { "id": "rj123456", "title": "Its name", "matchedBy": { "id": "ext" } },
        { "id": "page", "title": "Elsewhere", "matchedBy": { "id": "steam" } },
    ]);
    let summary: Vec<(String, MatchedBy)> =
        hits(&found, &keys("My Game", &ids, &hashes), &rules()).into_iter().map(|h| (h.id, h.matched_by)).collect();
    assert_eq!(
        summary,
        [
            ("rj123456".to_owned(), MatchedBy::SourceId),
            ("page".to_owned(), MatchedBy::SteamId),
            ("RJ999999".to_owned(), MatchedBy::FuzzyTitle),
        ],
        "another code named as found by it is a guess; other ids keep their rule"
    );
}

#[test]
fn a_title_match_is_sure_only_when_the_titles_agree() {
    let (ids, hashes) = (Map::new(), Map::new());
    let found = json!([
        { "id": "1", "title": "Portal 2: The Lab", "year": 2011 },
        { "id": "2", "title": "portal-2", "year": 2011, "thumb": "https://x.img.example.org/a.jpg" },
        { "id": "3", "title": "Portal 2", "confidence": 0.2 },
        { "id": "", "title": "no id" },
        { "id": "4" },
        { "id": 5, "title": "<b>Portal</b> 2", "year": 1800, "thumb": "https://elsewhere.org/a.jpg", "platform": "PC" },
    ]);
    let game = GameKeys { year: Some(2011), ..keys("Portal 2", &ids, &hashes) };
    let hits = hits(&found, &game, &rules());
    let summary: Vec<(&str, MatchedBy)> = hits.iter().map(|h| (h.id.as_str(), h.matched_by)).collect();
    assert_eq!(
        summary,
        [("2", MatchedBy::ExactTitle), ("1", MatchedBy::FuzzyTitle), ("3", MatchedBy::FuzzyTitle), ("5", MatchedBy::FuzzyTitle)],
        "the same title first, a doubtful one is a guess, no id or no title is dropped"
    );
    assert_eq!(hits[0].thumb.as_deref(), Some(mark("https://x.img.example.org/a.jpg").as_str()));
    assert_eq!(
        (hits[3].title.as_str(), hits[3].year, hits[3].thumb.as_deref()),
        ("Portal 2", None, None),
        "plain text; no year 1800; no foreign host"
    );
    assert_eq!(hits[3].platform.as_deref(), Some("PC"));
}

#[test]
fn a_record_is_clamped_like_the_built_in_mappings() {
    let long = "word ".repeat(1000);
    let value = json!({
        "title": "  Portal   2 ",
        "description": format!("<p>Hello <b>there</b></p>{long}"),
        "releaseDate": "April 18, 2011",
        "developers": ["Valve", "valve", " ", "<i>Valve</i> South", 7],
        "genres": (0..30).map(|i| format!("G{i}")).collect::<Vec<_>>(),
        "series": "Portal",
        "score": 95.4,
        "features": ["Controller"],
        "ageRatings": [{ "system": "esrb", "rating": "E10+", "descriptors": ["Fantasy Violence"] }, { "system": "nope", "rating": "X" }],
        "websites": ["https://portal2.example.org", "javascript:alert(1)", "ftp://x.org"],
        "images": [
            { "kind": "cover", "url": "https://api.example.org/c.jpg" },
            { "kind": "cover", "url": "https://api.example.org/second.jpg" },
            { "kind": "cover", "shape": "square", "url": "http://api.example.org/s.jpg" },
            { "kind": "cover", "shape": "wide", "url": "https://x.img.example.org/w.jpg", "adult": true },
            { "kind": "background", "url": "file:///etc/passwd" },
            { "kind": "logo", "url": "https://api.example.org/l.png" },
        ],
        "extras": { "engine": "Source" },
    });
    let r = record(&value, "a", "sideload", &all_fields(), None, &rules(), false).unwrap();
    let md = &r.metadata;
    assert_eq!(md.title.as_deref(), Some("Portal 2"));
    let description = md.description.as_deref().unwrap();
    assert!(description.starts_with("Hello there") && !description.contains('<'));
    assert_eq!(description.chars().count(), 2000);
    assert_eq!(md.release_date.as_deref(), Some("2011-04-18"));
    assert_eq!(md.developers, ["Valve", "Valve South"]);
    assert_eq!(md.genres.len(), 12);
    assert_eq!(md.critic_score.map(|s| s.get()), Some(95.0));
    assert_eq!(md.age_ratings.len(), 1);
    assert_eq!(md.websites, ["https://portal2.example.org"]);
    assert_eq!(md.cover_url.as_deref(), Some(mark("https://api.example.org/c.jpg").as_str()), "the first cover wins");
    assert_eq!(md.cover_square_url, None, "plain http to a host listed for https only");
    assert_eq!(md.cover_wide_url.as_deref(), Some(mark("https://x.img.example.org/w.jpg").as_str()));
    assert!(md.cover_url.as_deref().is_some_and(heronite_images::public::is_extension_url), "downloaded the safe way, later too");
    assert_eq!(md.hero_url, None);
    assert_eq!(md.logo_url.as_deref(), Some(mark("https://api.example.org/l.png").as_str()));
    assert_eq!(r.adult, ["coverWide"]);

    let r = record(&value, "a", "sideload", &["description".into(), "cover".into()], None, &rules(), false).unwrap();
    assert!(r.metadata.developers.is_empty() && r.metadata.series.is_none() && r.metadata.cover_wide_url.is_none());
    assert!(r.metadata.description.is_some() && r.metadata.cover_url.is_some() && r.adult.is_empty());
    let r = record(&value, "a", "sideload", &all_fields(), Some(&["cover".into()]), &rules(), false).unwrap();
    assert!(r.metadata.description.is_none() && r.metadata.cover_url.is_some());
    let r = record(&value, "a", "sideload", &all_fields(), None, &rules(), true).unwrap();
    assert_eq!(r.adult, ["cover", "coverWide", "logo"]);
    assert!(record(&Value::Null, "a", "sideload", &all_fields(), None, &rules(), false).is_none());
    assert!(record(&json!({"score": 400}), "a", "sideload", &all_fields(), None, &rules(), false).unwrap().metadata.critic_score.is_none());
}

#[test]
fn formatted_descriptions_keep_the_full_article_and_respect_field_selection() {
    let body = "Zażółć gęślą jaźń. ".repeat(250);
    let html = format!("<h2>Fabuła</h2><p><strong>Wstęp</strong>, <em>opis</em>.</p><p>{body}</p><h2>Rozgrywka</h2><p>Koniec.</p>");
    let value = json!({ "description": "Short fallback", "descriptionHtml": html });
    let r = record(&value, "a", "sideload", &all_fields(), None, &rules(), false).unwrap();
    assert!(r.metadata.description_is_html);
    let expected = format!("<div>{html}</div>");
    assert_eq!(r.metadata.description.as_deref(), Some(expected.as_str()));
    assert!(r.metadata.description.unwrap().chars().count() > 2000);
    let r = record(&value, "a", "sideload", &all_fields(), Some(&["cover".into()]), &rules(), false).unwrap();
    assert!(r.metadata.description.is_none() && !r.metadata.description_is_html);
    let r = record(&value, "a", "sideload", &["cover".into()], None, &rules(), false).unwrap();
    assert!(r.metadata.description.is_none() && !r.metadata.description_is_html);
}

#[test]
fn formatted_descriptions_accept_only_bounded_text_markup() {
    let valid = "<p>A &amp; B<br />C</p><ul><li><b>One</b></li><li><i>Two</i></li></ul>";
    let prose = "<p>👩‍💻 می\u{200c}روم \u{200f}שלום\u{200e} co\u{ad}op &#x200D;</p>";
    assert_eq!(description_html(Some(&json!(prose))), Some(format!("<div>{prose}</div>")));
    assert_eq!(description_html(Some(&json!(valid))), Some(format!("<div>{valid}</div>")));
    for invalid in [
        "<p></p>",
        "<p>&nbsp;</p>",
        "<p>text",
        "<p><b>text</p></b>",
        "<p onclick=\"alert(1)\">text</p>",
        "<p><img src=\"https://elsewhere.org/image.png\">text</p>",
        "<script>alert(1)</script>",
        "<style>p { color: red }</style>",
        "<a href=\"file:///etc/passwd\">text</a>",
        "<p>&#x202e;text</p>",
        "<p>&#x2066;text</p>",
        "<p>\u{200b}\u{200d}</p>",
        "<p>&#x+202E;text</p>",
        "<p>&#+8238;text</p>",
        "<p>&#x+0;text</p>",
        "\u{2028}<p>text</p>",
        "<p>&#00000000;text</p>",
        "<p>&#x0000000;text</p>",
        "<p>\u{0007}text</p>",
        "<p><br></p>",
    ] {
        let value = json!({ "description": "Safe fallback", "descriptionHtml": invalid });
        let r = record(&value, "a", "sideload", &all_fields(), None, &rules(), false).unwrap();
        assert_eq!(r.metadata.description.as_deref(), Some("Safe fallback"), "{invalid:?}");
        assert!(!r.metadata.description_is_html);
    }
    for too_big in [
        format!("<p>{}</p>", "ą".repeat(MAX_DESCRIPTION_HTML_BYTES)),
        format!("{}text{}", "<b>".repeat(MAX_DESCRIPTION_DEPTH + 1), "</b>".repeat(MAX_DESCRIPTION_DEPTH + 1)),
        format!("<p>{}text</p>", "<br>".repeat(MAX_DESCRIPTION_TAGS)),
    ] {
        assert!(description_html(Some(&json!(too_big))).is_none());
    }
    assert!(description_html(Some(&json!(42))).is_none());
    assert_eq!(description_html(Some(&json!("<p>&lt;img src=x&gt;</p>"))), Some("<div><p>&lt;img src=x&gt;</p></div>".to_owned()));
}
