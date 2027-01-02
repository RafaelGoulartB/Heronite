//! Text and file helpers shared by the providers: ports of `metadata/blank.ts`,
//! `metadata/match.ts`.

use std::collections::HashSet;

use heronite_data::models::CollectionGameMetadata;
use heronite_data::text::title_key;

macro_rules! re {
    ($pat:expr) => {{
        static RE: ::std::sync::OnceLock<::regex::Regex> = ::std::sync::OnceLock::new();
        RE.get_or_init(|| ::regex::Regex::new($pat).expect("valid regex"))
    }};
}
pub(crate) use re;

/// `blankMetadata`.
pub fn blank_metadata(app_name: &str, runner: &str) -> CollectionGameMetadata {
    CollectionGameMetadata { app_name: app_name.to_owned(), runner: runner.to_owned(), ..Default::default() }
}

/// `uniqueNames`: trims, drops empties, de-duplicates case-insensitively and
/// stops at `max` entries.
pub fn unique_names<'a, I, S>(values: I, max: usize) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: Into<Option<&'a str>>,
{
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        let Some(value) = value.into() else { continue };
        let name = value.trim();
        if name.is_empty() {
            continue;
        }
        if !seen.insert(name.to_lowercase()) {
            continue;
        }
        out.push(name.to_owned());
        if out.len() >= max {
            break;
        }
    }
    out
}

/// `uniqueNames(values)` with the default cap of 12.
pub fn unique_names12<'a, I, S>(values: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: Into<Option<&'a str>>,
{
    unique_names(values, 12)
}

/// `clipText`: collapses whitespace; `None` when empty; over-long text is cut
/// to `max - 1` characters plus an ellipsis.
pub fn clip_text(value: Option<&str>, max: usize) -> Option<String> {
    let text = re!(r"\s+").replace_all(value.unwrap_or(""), " ");
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.chars().count() > max {
        let cut: String = text.chars().take(max.saturating_sub(1)).collect();
        Some(format!("{}…", cut.trim()))
    } else {
        Some(text.to_owned())
    }
}

/// `clipText(value)` with the default cap of 2000.
pub fn clip(value: Option<&str>) -> Option<String> {
    clip_text(value, 2000)
}

/// `stripHtml`.
pub fn strip_html(value: Option<&str>) -> String {
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return String::new();
    };
    let s = re!(r"(?i)<br\s*/?>").replace_all(value, "\n");
    let s = re!(r"(?i)</p>").replace_all(&s, "\n");
    let s = re!(r"<[^>]+>").replace_all(&s, " ");
    let s = s
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    let s = re!(r"\s+\n").replace_all(&s, "\n");
    let s = re!(r"\n{3,}").replace_all(&s, "\n\n");
    let s = re!(r"[ \t]+").replace_all(&s, " ");
    s.trim().to_owned()
}

/// HTML (or plain text) as text that keeps its paragraphs, for a description shown whole
/// (Playnite's).
pub fn html_to_text(value: Option<&str>) -> String {
    let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
        return String::new();
    };
    let s = value.replace("\r\n", "\n").replace('\r', "\n");
    let is_html = re!(r"(?i)<\s*(p|br|div|li|ul|ol|h[1-6]|blockquote|hr|table|tr)\b").is_match(&s);
    let s = if is_html { re!(r"\s*\n\s*").replace_all(&s, " ").into_owned() } else { s };
    let s = re!(r"(?is)<\s*(script|style)\b.*?<\s*/\s*(script|style)\s*>").replace_all(&s, "");
    let s = re!(r"(?i)<\s*br\s*/?\s*>").replace_all(&s, "\n");
    let s = re!(r"(?i)<\s*li\b[^>]*>").replace_all(&s, "\n• ");
    let s = re!(r"(?i)<\s*/\s*li\s*>").replace_all(&s, "");
    let s = re!(r"(?i)<\s*/?\s*(p|div|h[1-6]|ul|ol|blockquote|table|section|article|header|footer|pre)\b[^>]*>|<\s*hr\b[^>]*>")
        .replace_all(&s, "\n\n");
    let s = re!(r"(?i)<\s*/\s*(td|th)\s*>").replace_all(&s, " ");
    let s = re!(r"<[^>]+>").replace_all(&s, "");
    let s = decode_entities(&s);
    let s = re!(r"[ \t\u{a0}\u{2007}\u{202f}]+").replace_all(&s, " ");
    let lines: Vec<&str> = s.split('\n').map(str::trim).collect();
    let s = lines.join("\n");
    let s = re!(r"\n{3,}").replace_all(&s, "\n\n");
    s.trim().to_owned()
}

/// Decodes the HTML entities of `text` in one pass (`&amp;lt;` is `&lt;`):
/// numeric ones and the named ones text commonly has; others stay as written.
pub fn decode_entities(text: &str) -> String {
    re!(r"&(#[0-9]{1,7}|#[xX][0-9a-fA-F]{1,6}|[a-zA-Z]{2,8});")
        .replace_all(text, |caps: &regex::Captures| {
            let name = &caps[1];
            let numeric = match name.strip_prefix('#') {
                Some(n) => match n.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => n.parse::<u32>().ok(),
                },
                None => None,
            };
            if name.starts_with('#') {
                return numeric.filter(|c| *c != 0).and_then(char::from_u32).map(String::from).unwrap_or_else(|| caps[0].to_owned());
            }
            let named = match name {
                "amp" => "&",
                "lt" => "<",
                "gt" => ">",
                "quot" => "\"",
                "apos" => "'",
                "nbsp" => " ",
                "ndash" => "–",
                "mdash" => "—",
                "hellip" => "…",
                "lsquo" => "‘",
                "rsquo" => "’",
                "sbquo" => "‚",
                "ldquo" => "“",
                "rdquo" => "”",
                "bdquo" => "„",
                "laquo" => "«",
                "raquo" => "»",
                "bull" => "•",
                "middot" => "·",
                "copy" => "©",
                "reg" => "®",
                "trade" => "™",
                "deg" => "°",
                "times" => "×",
                "euro" => "€",
                "pound" => "£",
                "yen" => "¥",
                "cent" => "¢",
                "sect" => "§",
                "para" => "¶",
                "iexcl" => "¡",
                "iquest" => "¿",
                _ => return caps[0].to_owned(),
            };
            named.to_owned()
        })
        .into_owned()
}

/// [`clip_text`] for text whose lines matter ([`html_to_text`]): `None`
/// when empty; over-long text is cut to `max - 1` characters plus an
/// ellipsis; the line breaks stay.
pub fn clip_lines(value: &str, max: usize) -> Option<String> {
    let text = value.trim();
    if text.is_empty() {
        return None;
    }
    if text.chars().count() > max {
        let cut: String = text.chars().take(max.saturating_sub(1)).collect();
        Some(format!("{}…", cut.trim_end()))
    } else {
        Some(text.to_owned())
    }
}

/// `normalizeTitle` of `playnite/mapper.ts`, but accents fold and letters of
/// any script stay ([`title_key`]). `""` when the title has no letter or digit.
pub fn normalize_title(title: &str) -> String {
    title_key(title)
}

/// `titleQueries` of `metadata/match.ts`: the title as is, without an edition
/// suffix, with `" - "` turned into `": "`, and without a demo/beta marker.
pub fn title_queries(title: &str) -> Vec<String> {
    let cleaned = re!(r"\s+").replace_all(&title.replace('_', " "), " ").trim().to_owned();
    let no_edition =
        re!(r"(?i)\s*[-–:]\s*(definitive|ultimate|complete|goty|deluxe|gold|standard|windows|linux).*$").replace(&cleaned, "").into_owned();
    let colon = re!(r"\s+-\s+").replace_all(&cleaned, ": ").into_owned();
    let no_marker = re!(r"(?i)\s*[-–:]?\s*[(\[]?\s*\b(?:(?:multiplayer|open|closed|public|free)\s+)?(?:demo|beta|alpha|playtest|trial|preview|early\s+access)\b\s*[)\]]?\s*$")
        .replace(&no_edition, "")
        .trim()
        .to_owned();
    let mut seen = HashSet::new();
    [cleaned, no_edition, colon, no_marker].into_iter().filter(|q| seen.insert(q.clone())).filter(|q| q.chars().count() >= 2).collect()
}

/// `scoreTitle`.
pub fn score_title(query: &str, name: &str) -> i32 {
    let wanted = normalize_title(query);
    let got = normalize_title(name);
    if wanted.is_empty() || got.is_empty() {
        return 0;
    }
    if wanted == got {
        return 100;
    }
    if got.starts_with(&wanted) || wanted.starts_with(&got) {
        let diff = (got.chars().count() as i32 - wanted.chars().count() as i32).abs();
        return 60.max(90 - diff);
    }
    if got.contains(&wanted) || wanted.contains(&got) {
        return 50;
    }
    let parts: Vec<&str> = wanted.split(' ').filter(|p| !p.is_empty()).collect();
    let hits = parts.iter().filter(|p| got.contains(**p)).count();
    if !parts.is_empty() && hits as f64 / parts.len() as f64 >= 0.7 {
        return 40;
    }
    0
}

/// `pickBestMatch` (first best score wins ties).
pub fn pick_best_match<'a, T>(title: &str, items: &'a [T], name_of: impl Fn(&T) -> String, min_score: i32) -> Option<&'a T> {
    let mut best: Option<(&T, i32)> = None;
    for item in items {
        let score = score_title(title, &name_of(item));
        if score < min_score {
            continue;
        }
        if best.is_none_or(|(_, s)| score > s) {
            best = Some((item, score));
        }
    }
    best.map(|(i, _)| i)
}

/// Default `minScore` of `pickBestMatch`.
pub const MIN_MATCH_SCORE: i32 = 45;

/// `folderName`: `${runner}_${appName}` with runs of unusual characters
/// replaced by `_`, at most 120 characters.
pub fn folder_name(runner: &str, app_name: &str) -> String {
    let joined = format!("{runner}_{app_name}");
    let replaced = re!(r"[^a-zA-Z0-9._-]+").replace_all(&joined, "_");
    replaced.chars().take(120).collect()
}

/// `encodeURIComponent`.
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `localArtUrl(kind, ...segments)`.
pub fn local_art_url(kind: &str, segments: &[&str]) -> String {
    let rest: Vec<String> = segments.iter().map(|s| encode_uri_component(s)).collect();
    format!("localart://{kind}/{}", rest.join("/"))
}

/// Image type from the first bytes. `extended` also knows GIF, AVIF and JPEG XL
/// (`art.ts`'s form; `metadata/images.ts` has the narrower one). AVIF is an
/// ISO media file with an AVIF brand ([`heronite_images::is_avif`]), not
/// any `ftyp` file: an MP4 is none.
pub fn sniff_image_ext(bytes: &[u8], extended: bool) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 {
        return Some("jpg");
    }
    if bytes.len() >= 8 && bytes[..4] == [0x89, 0x50, 0x4e, 0x47] {
        return Some("png");
    }
    if extended && bytes.len() >= 6 && bytes[..3] == *b"GIF" {
        return Some("gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    if extended && heronite_images::is_avif(bytes) {
        return Some("avif");
    }
    if extended && heronite_images::is_jxl(bytes) {
        return Some("jxl");
    }
    None
}

pub const ALLOWED_EXT: [&str; 7] = ["jpg", "jpeg", "png", "webp", "gif", "avif", "jxl"];

/// Videos a game's background or cover may be (an animated one): it plays
/// with "Animated backgrounds" or "Animated covers" on, else shows its first
/// frame.
pub const VIDEO_EXT: [&str; 5] = ["webm", "mp4", "mkv", "mov", "m4v"];

/// Whether a file of extension `ext` (normalized) can be the art of `kind`:
/// a picture, or a video for the background and the covers.
pub fn art_ext_allowed(kind: crate::types::ArtKind, ext: &str) -> bool {
    ALLOWED_EXT.contains(&ext) || (kind != crate::types::ArtKind::Logo && VIDEO_EXT.contains(&ext))
}

/// Lowercase extension without the dot; the JPEG ones (`jpeg`, `jfif`,
/// `jpe`, `jif`) become `jpg`.
pub fn normalize_ext(ext: &str) -> String {
    let v = ext.trim_start_matches('.').to_lowercase();
    if matches!(v.as_str(), "jpeg" | "jfif" | "jpe" | "jif") {
        "jpg".into()
    } else {
        v
    }
}

/// Current time as JS `Date.now()`.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// `new Date().toISOString()`.
pub fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jxl_art_format() {
        let bytes = include_bytes!("../../images/tests/fixtures/container-4x3.jxl");
        assert_eq!(sniff_image_ext(bytes, true), Some("jxl"));
        assert!(art_ext_allowed(crate::types::ArtKind::Logo, "jxl"));
    }

    #[test]
    fn scoring() {
        assert_eq!(score_title("Portal 2", "portal-2"), 100);
        assert_eq!(score_title("Portal", "Portal 2"), 90 - 2);
        assert_eq!(score_title("Portal 2", "The Portal 2 Thing"), 50);
        assert_eq!(score_title("one two three four", "four three xx two"), 40);
        assert_eq!(score_title("abc", "zzz"), 0);
        let items = ["Portal Maze 2", "Portal 2: In Motion", "Portal 2"];
        let best = pick_best_match("Portal 2", &items, |s| s.to_string(), MIN_MATCH_SCORE);
        assert_eq!(best, Some(&"Portal 2"));
    }

    #[test]
    fn accents_and_other_scripts_match() {
        assert_eq!(normalize_title("Pokémon Red"), "pokemon red");
        assert_eq!(score_title("Pokemon Red", "Pokémon Red"), 100);
        assert_eq!(score_title("Pokémon Red", "Pokémon Red Version"), 90 - 8);
        assert_eq!(score_title("ファイナルファンタジーVII", "ファイナルファンタジーVII"), 100);
        assert_eq!(score_title("ファイナルファンタジーVII", "ファイナルファンタジーVIII"), 89);
        assert_eq!(score_title("ファイナルファンタジー", "ドラゴンクエスト"), 0);
        assert_eq!(score_title("Ведьмак 3", "ведьмак 3"), 100);
        assert_eq!(normalize_title("「」"), "");
        assert_eq!(score_title("「」", "Portal"), 0);
        assert_eq!(score_title("Portal", "…"), 0);
        assert_eq!(score_title("", ""), 0);
    }

    #[test]
    fn html_to_text_keeps_paragraphs() {
        let html = "<h2>About</h2>\n<p>Hello&nbsp;<b>wor</b>ld &amp; co.</p>\n<p>Line2<br/>Line3</p><ul><li>One</li><li>Two &#8217;s</li></ul><div>Done&hellip;</div>";
        assert_eq!(html_to_text(Some(html)), "About\n\nHello world & co.\n\nLine2\nLine3\n\n• One\n• Two ’s\n\nDone…");
        assert_eq!(html_to_text(Some("First line\r\n\r\n\r\n\r\nSecond  line &quot;x&quot;\n")), "First line\n\nSecond line \"x\"");
        assert_eq!(html_to_text(Some("<p>one\ntwo</p>")), "one two");
        assert_eq!(html_to_text(Some("<style>p{}</style><script>x()</script><p>a</p>")), "a");
        assert_eq!(html_to_text(Some("   ")), "");
        assert_eq!(html_to_text(None), "");
    }
}
