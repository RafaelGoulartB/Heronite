use heronite_package::id::{check_text, https_url, is_sha256, valid_id};
pub use heronite_package::lists::IndexFile;
use serde_json::{Map, Value};

use crate::layout::LayoutTarget;
use crate::manifest::{
    valid_option_id, valid_tag, BaseScheme, API_VERSION, KIND, MAX_AUTHOR, MAX_DESCRIPTION, MAX_LICENSE, MAX_NAME, MAX_OPTION_LABEL,
};
use crate::package::MAX_ARCHIVE;
use crate::validate::MAX_PREVIEW_BYTES;

/// The `"type"` of a list of themes.
pub const LIST_TYPE: &str = "themes";
/// The version of the list format this build reads.
pub const INDEX_VERSION: u64 = 1;
/// The largest list read.
pub const MAX_INDEX_BYTES: u64 = 1024 * 1024;
/// The most entries a list may have.
pub const MAX_ENTRIES: usize = 500;

/// Why a list cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexError {
    NotJson(String),
    NewerFormat(u64),
    Invalid(String),
    WrongType(String),
}

impl std::fmt::Display for IndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotJson(m) => write!(f, "not a list of themes: {m}"),
            Self::NewerFormat(n) => write!(f, "a list of format {n}; this build reads format {INDEX_VERSION}"),
            Self::Invalid(m) => write!(f, "{m}"),
            Self::WrongType(t) => write!(f, "a list of {t:?} extensions; this is not a list of themes"),
        }
    }
}

impl std::error::Error for IndexError {}

/// A variant, as a list names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexVariant {
    pub id: String,
    pub name: String,
}

/// An option, as a list names it.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexOption {
    pub id: String,
    pub label: String,
    /// `"switch"` or `"select"`.
    pub kind: String,
    /// A boolean for a switch, a choice's id for a select.
    pub default: Value,
    /// A select's choices, `(id, label)`.
    pub choices: Vec<(String, String)>,
}

/// One theme of a list.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeIndexEntry {
    pub id: String,
    pub name: String,
    pub version: semver::Version,
    pub api: u32,
    pub kind: String,
    pub author: String,
    pub license: Option<String>,
    pub homepage: Option<String>,
    /// `repo`: where its code is (`https`): the page of its folder at the
    /// version listed, in heronite-addons' lists.
    pub repo: Option<String>,
    pub description: String,
    pub tags: Vec<String>,
    pub base: BaseScheme,
    pub schemes: Vec<BaseScheme>,
    pub variants: Vec<IndexVariant>,
    pub options: Vec<IndexOption>,
    /// The layouts it replaces.
    pub layouts: Vec<LayoutTarget>,
    pub preview: IndexFile,
    /// `previewLight`: the light scheme's preview.
    pub preview_light: Option<IndexFile>,
    /// The `.heronite-theme` package.
    pub package: IndexFile,
}

impl ThemeIndexEntry {
    /// Whether this build can install it.
    pub fn supported(&self) -> bool {
        self.api <= API_VERSION && self.kind == KIND
    }

    /// The preview of `scheme`: the light one when there is one, else the
    /// main one.
    pub fn preview_for(&self, scheme: BaseScheme) -> &IndexFile {
        match (scheme, &self.preview_light) {
            (BaseScheme::Light, Some(light)) => light,
            _ => &self.preview,
        }
    }
}

/// A list, read and checked.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThemeIndex {
    /// What the list calls itself.
    pub name: Option<String>,
    pub entries: Vec<ThemeIndexEntry>,
}

impl ThemeIndex {
    pub fn get(&self, id: &str) -> Option<&ThemeIndexEntry> {
        self.entries.iter().find(|e| e.id == id)
    }
}

fn invalid(msg: impl Into<String>) -> IndexError {
    IndexError::Invalid(msg.into())
}

struct Entry<'a> {
    map: &'a Map<String, Value>,
    at: String,
}

impl Entry<'_> {
    fn err(&self, msg: impl std::fmt::Display) -> IndexError {
        invalid(format!("{}: {msg}", self.at))
    }

    fn opt_text(&self, key: &str, max: usize, newlines: bool) -> Result<Option<String>, IndexError> {
        match self.map.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => {
                let s = s.trim().to_owned();
                check_text(key, &s, max, newlines).map_err(|e| self.err(e))?;
                Ok(Some(s))
            }
            Some(_) => Err(self.err(format!("{key} must be text"))),
        }
    }

    fn text(&self, key: &str, max: usize, newlines: bool) -> Result<String, IndexError> {
        self.opt_text(key, max, newlines)?.ok_or_else(|| self.err(format!("{key} is missing")))
    }

    fn array(&self, key: &str) -> Result<&[Value], IndexError> {
        match self.map.get(key) {
            None => Ok(&[]),
            Some(Value::Array(items)) => Ok(items),
            Some(_) => Err(self.err(format!("{key} must be a list"))),
        }
    }

    fn file(&self, key: &str, max: u64) -> Result<Option<IndexFile>, IndexError> {
        let Some(v) = self.map.get(key) else { return Ok(None) };
        let o = v.as_object().ok_or_else(|| self.err(format!("{key} must be an object")))?;
        let url = o.get("url").and_then(Value::as_str).ok_or_else(|| self.err(format!("{key}.url is missing")))?;
        if !https_url(url) {
            return Err(self.err(format!("{key}.url is not an https address")));
        }
        let sha256 = o.get("sha256").and_then(Value::as_str).ok_or_else(|| self.err(format!("{key}.sha256 is missing")))?;
        if !is_sha256(sha256) {
            return Err(self.err(format!("{key}.sha256 is not a SHA-256 (64 lowercase hex digits)")));
        }
        let size = o.get("size").and_then(Value::as_u64).ok_or_else(|| self.err(format!("{key}.size must be a whole number")))?;
        if size == 0 || size > max {
            return Err(self.err(format!("{key}.size must be 1 to {max} bytes")));
        }
        Ok(Some(IndexFile { url: url.to_owned(), sha256: sha256.to_owned(), size }))
    }

    fn scheme(&self, v: &Value, key: &str) -> Result<BaseScheme, IndexError> {
        v.as_str().and_then(BaseScheme::parse).ok_or_else(|| self.err(format!("{key} must be \"dark\" or \"light\"")))
    }
}

fn entry(v: &Value, i: usize) -> Result<ThemeIndexEntry, IndexError> {
    let map = v.as_object().ok_or_else(|| invalid(format!("themes[{i}] must be an object")))?;
    let mut e = Entry { map, at: format!("themes[{i}]") };
    let id = e.text("id", 40, false)?;
    if !valid_id(&id) {
        return Err(e.err(format!("\"{id}\" is not a valid id")));
    }
    e.at = format!("theme {id}");
    let version_text = e.text("version", 64, false)?;
    let version = semver::Version::parse(&version_text).map_err(|err| e.err(format!("version \"{version_text}\": {err}")))?;
    let api = match map.get("api").and_then(Value::as_u64) {
        Some(n) if (1..=u32::MAX as u64).contains(&n) => n as u32,
        _ => return Err(e.err("api must be a whole number from 1")),
    };
    let homepage = e.opt_text("homepage", 512, false)?;
    if homepage.as_deref().is_some_and(|h| !https_url(h)) {
        return Err(e.err("homepage is not an https address"));
    }
    let repo = e.opt_text("repo", 512, false)?;
    if repo.as_deref().is_some_and(|r| !https_url(r)) {
        return Err(e.err("repo is not an https address"));
    }
    let mut tags: Vec<String> = Vec::new();
    for t in e.array("tags")? {
        let tag = t.as_str().filter(|t| valid_tag(t)).ok_or_else(|| e.err("tags must be short [a-z0-9-] words"))?;
        if !tags.iter().any(|x| x == tag) {
            tags.push(tag.to_owned());
        }
    }
    let base = match map.get("base") {
        None => BaseScheme::Dark,
        Some(v) => e.scheme(v, "base")?,
    };
    let mut schemes = Vec::new();
    for s in e.array("schemes")? {
        let scheme = e.scheme(s, "schemes")?;
        if schemes.contains(&scheme) {
            return Err(e.err("schemes names one twice"));
        }
        schemes.push(scheme);
    }
    if schemes.is_empty() {
        schemes.push(base);
    }
    if !schemes.contains(&base) {
        return Err(e.err("base must be one of its schemes"));
    }
    let mut variants: Vec<IndexVariant> = Vec::new();
    for (j, v) in e.array("variants")?.iter().enumerate() {
        let o = v.as_object().ok_or_else(|| e.err(format!("variants[{j}] must be an object")))?;
        let ve = Entry { map: o, at: format!("{} variants[{j}]", e.at) };
        let vid = ve.text("id", 40, false)?;
        if !valid_id(&vid) || variants.iter().any(|x| x.id == vid) {
            return Err(ve.err(format!("\"{vid}\" is not a valid, unique id")));
        }
        variants.push(IndexVariant { id: vid, name: ve.text("name", MAX_NAME, false)? });
    }
    let mut options: Vec<IndexOption> = Vec::new();
    for (j, v) in e.array("options")?.iter().enumerate() {
        let o = v.as_object().ok_or_else(|| e.err(format!("options[{j}] must be an object")))?;
        let oe = Entry { map: o, at: format!("{} options[{j}]", e.at) };
        let oid = oe.text("id", 40, false)?;
        if !valid_option_id(&oid) || options.iter().any(|x| x.id == oid) {
            return Err(oe.err(format!("\"{oid}\" is not a valid, unique option id")));
        }
        let label = oe.text("label", MAX_OPTION_LABEL, false)?;
        let kind = oe.text("type", 16, false)?;
        let default = o.get("default").cloned().unwrap_or(Value::Null);
        let mut choices = Vec::new();
        match kind.as_str() {
            "switch" if default.is_boolean() => {}
            "select" => {
                for (k, c) in oe.array("choices")?.iter().enumerate() {
                    let co = c.as_object().ok_or_else(|| oe.err(format!("choices[{k}] must be an object")))?;
                    let ce = Entry { map: co, at: format!("{} choices[{k}]", oe.at) };
                    choices.push((ce.text("id", 40, false)?, ce.text("label", MAX_OPTION_LABEL, false)?));
                }
                if !default.as_str().is_some_and(|d| choices.iter().any(|(c, _)| c == d)) {
                    return Err(oe.err("a select's default must be one of its choices"));
                }
            }
            "switch" => return Err(oe.err("a switch's default must be true or false")),
            other => return Err(oe.err(format!("type \"{other}\" is not switch or select"))),
        }
        options.push(IndexOption { id: oid, label, kind, default, choices });
    }
    let mut layouts = Vec::new();
    for l in e.array("layouts")? {
        let target = l.as_str().and_then(LayoutTarget::parse).ok_or_else(|| e.err("layouts must name a supported layout"))?;
        if !layouts.contains(&target) {
            layouts.push(target);
        }
    }
    // A reader which predates page.xml rejects unknown names in layouts,
    // dropping the entire list. Publishers keep that array compatible and
    // put newer targets here. Future targets must not break the list either.
    for value in e.array("extraLayouts")? {
        let id = value.as_str().filter(|s| valid_id(s)).ok_or_else(|| e.err("extraLayouts must contain layout ids"))?;
        if let Some(target) = LayoutTarget::parse(id).filter(|t| !layouts.contains(t)) {
            layouts.push(target);
        }
    }
    let preview = e.file("preview", MAX_PREVIEW_BYTES)?.ok_or_else(|| e.err("preview is missing"))?;
    let preview_light = e.file("previewLight", MAX_PREVIEW_BYTES)?;
    let package = e.file("package", MAX_ARCHIVE)?.ok_or_else(|| e.err("package is missing"))?;
    Ok(ThemeIndexEntry {
        name: e.text("name", MAX_NAME, false)?,
        kind: e.text("kind", 32, false)?,
        author: e.text("author", MAX_AUTHOR, false)?,
        license: e.opt_text("license", MAX_LICENSE, false)?,
        description: e.text("description", MAX_DESCRIPTION, true)?,
        id,
        version,
        api,
        homepage,
        repo,
        tags,
        base,
        schemes,
        variants,
        options,
        layouts,
        preview,
        preview_light,
        package,
    })
}

/// Reads and checks a list (see the module).
pub fn parse(bytes: &[u8]) -> Result<ThemeIndex, IndexError> {
    if bytes.len() as u64 > MAX_INDEX_BYTES {
        return Err(invalid(format!("larger than {MAX_INDEX_BYTES} bytes")));
    }
    let doc: Value = serde_json::from_slice(bytes).map_err(|e| IndexError::NotJson(e.to_string()))?;
    let root = doc.as_object().ok_or_else(|| IndexError::NotJson("not an object".into()))?;
    match root.get("type") {
        Some(Value::String(t)) if t == LIST_TYPE => {}
        Some(Value::String(t)) => return Err(IndexError::WrongType(t.clone())),
        _ => return Err(invalid(format!("\"type\" must be \"{LIST_TYPE}\""))),
    }
    match root.get("index").and_then(Value::as_u64) {
        Some(INDEX_VERSION) => {}
        Some(n) if n > INDEX_VERSION => return Err(IndexError::NewerFormat(n)),
        _ => return Err(invalid(format!("\"index\" must be {INDEX_VERSION}"))),
    }
    let name = match root.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let s = s.trim().to_owned();
            check_text("name", &s, 60, false).map_err(invalid)?;
            Some(s)
        }
        Some(_) => return Err(invalid("name must be text")),
    };
    let items = match root.get("themes") {
        Some(Value::Array(items)) => items,
        _ => return Err(invalid("\"themes\" must be a list")),
    };
    let entries = heronite_package::releases::Catalog {
        primary: items,
        releases: doc.get("releases"),
        limit: MAX_ENTRIES,
        contract: ("api", API_VERSION),
    }
    .select(entry, |e| (&e.id, &e.version, e.supported()), None)
    .map_err(IndexError::Invalid)?
    .entries;
    Ok(ThemeIndex { name, entries })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sha(c: char) -> String {
        c.to_string().repeat(64)
    }

    fn sample() -> Value {
        json!({
            "index": 1,
            "type": "themes",
            "name": "Mine",
            "later": {"x": 1},
            "themes": [{
                "id": "nord",
                "name": "Nord",
                "version": "1.2.0",
                "api": 1,
                "kind": "desktop",
                "author": "Me",
                "license": "MIT",
                "homepage": "https://github.com/me/nord",
                "repo": "https://github.com/me/nord/tree/0123456789abcdef0123456789abcdef01234567/nord",
                "description": "Cold.\nAnd blue.",
                "tags": ["cold", "dark"],
                "base": "dark",
                "schemes": ["dark", "light"],
                "variants": [{"id": "frost", "name": "Frost"}],
                "options": [
                    {"id": "neon", "label": "Neon", "type": "switch", "default": true},
                    {"id": "corner", "label": "Corners", "type": "select", "default": "soft", "choices": [{"id": "soft", "label": "Soft"}, {"id": "sharp", "label": "Sharp"}]}
                ],
                "layouts": ["card", "focus"],
                "preview": {"url": "https://a.org/p.webp", "sha256": sha('a'), "size": 100},
                "previewLight": {"url": "https://a.org/pl.webp", "sha256": sha('b'), "size": 100},
                "package": {"url": "https://a.org/nord-1.2.0.heronite-theme", "sha256": sha('c'), "size": 1000},
                "laterKey": true
            }]
        })
    }

    fn parsed(v: &Value) -> Result<ThemeIndex, IndexError> {
        parse(&serde_json::to_vec(v).unwrap())
    }

    #[test]
    fn new_layouts_do_not_invalidate_the_rest_of_the_catalog() {
        let mut v = sample();
        v["themes"][0]["api"] = json!(API_VERSION);
        v["themes"][0]["extraLayouts"] = json!(["page", "page", "future"]);
        assert_eq!(parsed(&v).unwrap().entries[0].layouts, [LayoutTarget::Card, LayoutTarget::Focus, LayoutTarget::Page]);
        v["themes"][0]["extraLayouts"] = json!([42]);
        assert!(parsed(&v).is_err());
    }

    #[test]
    fn newest_compatible_release_supplies_the_entire_card() {
        let mut list = sample();
        let mut current = list["themes"][0].clone();
        current["api"] = json!(API_VERSION);
        current["version"] = json!("1.10.0");
        current["name"] = json!("Nord II");
        current["package"]["sha256"] = json!(sha('d'));
        current["preview"]["url"] = json!("https://a.org/new.webp");
        current["layouts"] = json!(["shell"]);
        let mut older = current.clone();
        older["version"] = json!("1.9.0");
        let mut new_id = current.clone();
        new_id["id"] = json!("sunset");
        list["releases"] = json!([
            {"id": "nord", "api": API_VERSION + 1, "version": "3.0.0", "layouts": ["future"]},
            current, older, new_id,
            {"id": "future", "api": 1, "minHeronite": "9999.0.0"}
        ]);
        let index = parsed(&list).unwrap();
        assert_eq!(index.entries.len(), 2);
        assert_eq!(index.get("nord"), Some(&entry(&current, 0).unwrap()));
        assert_eq!(index.get("sunset"), Some(&entry(&new_id, 0).unwrap()));
        list["releases"][1]["package"]["sha256"] = json!("broken");
        assert!(parsed(&list).is_err(), "a compatible release still needs validated files");
    }

    #[test]
    fn release_arrays_are_bounded_and_unambiguous() {
        let mut list = sample();
        let first = list["themes"][0].clone();
        list["releases"] = json!([first]);
        assert!(parsed(&list).unwrap_err().to_string().contains("twice"));
        list["releases"] = json!([{"minHeronite": "2.x"}]);
        assert!(parsed(&list).unwrap_err().to_string().contains("minHeronite"));
        list["releases"] = json!(vec![json!({"api": 99}); MAX_ENTRIES]);
        assert!(parsed(&list).unwrap_err().to_string().contains("more than"));
    }

    #[test]
    fn strict_where_it_matters() {
        let mut newer = sample();
        assert!(parsed(&newer).unwrap().entries[0].supported(), "older themes still work");
        newer["themes"][0]["api"] = json!(API_VERSION);
        assert!(parsed(&newer).unwrap().entries[0].supported());
        newer["themes"][0]["api"] = json!(API_VERSION + 1);
        assert!(!parsed(&newer).unwrap().entries[0].supported(), "listed, not installable");
        let cases: Vec<(fn(&mut Value), &str)> = vec![
            (|v| v["type"] = json!("metadata"), "of \"metadata\""),
            (|v| v.as_object_mut().unwrap().remove("type").map(|_| ()).unwrap(), "type"),
            (|v| v["index"] = json!(2), "format 2"),
            (|v| v["themes"][0]["id"] = json!("../x"), "id"),
            (|v| v["themes"][0]["version"] = json!("1.0"), "version"),
            (|v| v["themes"][0]["package"]["url"] = json!("http://a.org/x"), "https"),
            (|v| v["themes"][0]["package"]["sha256"] = json!("ABC"), "SHA-256"),
            (|v| v["themes"][0]["package"]["size"] = json!(MAX_ARCHIVE + 1), "size"),
            (|v| v["themes"][0]["preview"]["size"] = json!(0), "size"),
            (|v| v["themes"][0].as_object_mut().unwrap().remove("preview").map(|_| ()).unwrap(), "preview"),
            (|v| v["themes"][0]["schemes"] = json!(["dark", "sepia"]), "schemes"),
            (
                |v| {
                    v["themes"][0]["schemes"] = json!(["dark"]);
                    v["themes"][0]["base"] = json!("light");
                },
                "base",
            ),
            (|v| v["themes"][0]["base"] = json!("sepia"), "base"),
            (|v| v["themes"][0]["options"][0]["default"] = json!("on"), "true or false"),
            (|v| v["themes"][0]["options"][1]["default"] = json!("round"), "choices"),
            (|v| v["themes"][0]["layouts"] = json!(["header"]), "layouts"),
            (|v| v["themes"][0]["name"] = json!("a\u{202e}b"), "invisible"),
            (|v| v["themes"][0]["homepage"] = json!("javascript:alert(1)"), "homepage"),
            (|v| v["themes"][0]["repo"] = json!("http://github.com/me/nord"), "repo"),
            (|v| v["themes"][0]["tags"] = json!(["Bad Tag"]), "tags"),
            (
                |v| {
                    let first = v["themes"][0].clone();
                    v["themes"].as_array_mut().unwrap().push(first);
                },
                "twice",
            ),
        ];
        for (change, says) in cases {
            let mut v = sample();
            change(&mut v);
            let e = parsed(&v).unwrap_err();
            assert!(e.to_string().contains(says), "{e} should say {says}");
        }
        assert!(matches!(parse(b"[1]"), Err(IndexError::NotJson(_))));
        assert!(matches!(parse(b"not json"), Err(IndexError::NotJson(_))));
        assert!(parse(&vec![b' '; MAX_INDEX_BYTES as usize + 1]).is_err());
    }
}
