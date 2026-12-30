use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use heronite_i18n::Lang;

#[derive(Debug, Clone)]
struct Use {
    key: String,
    at: String,
    plural: bool,
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

fn sources(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    rust_files(&root.join("app/src"), &mut files);
    for c in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
        rust_files(&c.path().join("src"), &mut files);
    }
    files.sort();
    files
}

fn string_literal(s: &str) -> Option<(String, usize)> {
    let b = s.as_bytes();
    if b.first() == Some(&b'r') {
        let hashes = s[1..].bytes().take_while(|&c| c == b'#').count();
        if b.get(1 + hashes) != Some(&b'"') {
            return None;
        }
        let body = 2 + hashes;
        let close = format!("\"{}", "#".repeat(hashes));
        let end = s[body..].find(&close)?;
        return Some((s[body..body + end].to_string(), body + end + close.len()));
    }
    if b.first() != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = s[1..].char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, i + 2)),
            '\\' => {
                let (_, e) = chars.next()?;
                match e {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '0' => out.push('\0'),
                    '\\' | '"' | '\'' => out.push(e),
                    'x' => {
                        let hex: String = (0..2).filter_map(|_| chars.next().map(|(_, c)| c)).collect();
                        out.push(u8::from_str_radix(&hex, 16).ok()? as char);
                    }
                    'u' => {
                        chars.next(); // {
                        let mut hex = String::new();
                        for (_, c) in chars.by_ref() {
                            if c == '}' {
                                break;
                            }
                            hex.push(c);
                        }
                        out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                    }
                    '\n' => {
                        let rest = &s[1 + i + 2..];
                        let skip = rest.len() - rest.trim_start().len();
                        for _ in 0..rest[..skip].chars().count() {
                            chars.next();
                        }
                    }
                    _ => return None,
                }
            }
            c => out.push(c),
        }
    }
    None
}

fn skip_expr(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
            }
            b',' if depth == 0 => return Some(i),
            b'"' => i += string_literal(&s[i..])?.1 - 1,
            b'\'' if b.get(i + 2) == Some(&b'\'') => i += 2,
            _ => {}
        }
        i += 1;
    }
    None
}

fn literal_after(s: &str, at: &mut usize) -> Option<String> {
    let rest = &s[*at..];
    let ws = rest.len() - rest.trim_start().len();
    let (v, n) = string_literal(&rest[ws..])?;
    *at += ws + n;
    Some(v)
}

fn comma_after(s: &str, at: &mut usize) -> Option<()> {
    let rest = &s[*at..];
    let ws = rest.len() - rest.trim_start().len();
    (rest[ws..].starts_with(',')).then(|| *at += ws + 1)
}

const MACROS: [&str; 4] = ["tr!(", "trn!(", "trc!(", "n_!("];

static USES: LazyLock<Vec<Use>> = LazyLock::new(|| {
    let root = workspace();
    let mut uses = Vec::new();
    for path in sources(&root) {
        let text = std::fs::read_to_string(&path).unwrap();
        if MACROS.iter().any(|mac| text.contains(mac)) {
            scan(path.strip_prefix(&root).unwrap_or(&path), &text.replace("\r\n", "\n"), &mut uses);
        }
    }
    uses
});

fn scan(path: &Path, text: &str, uses: &mut Vec<Use>) {
    let rel = path.display();
    let text = text.find("#[cfg(test)]\nmod tests").map_or(text, |end| &text[..end]);
    let mut code = String::with_capacity(text.len());
    for line in text.lines() {
        if line.trim_start().starts_with("//") {
            code.push_str(&" ".repeat(line.len()));
        } else {
            code.push_str(line);
        }
        code.push('\n');
    }
    for mac in MACROS {
        let mut from = 0;
        let mut line = 1;
        let mut counted = 0;
        while let Some(found) = code[from..].find(mac) {
            let start = from + found;
            from = start + mac.len();
            if code[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            // Matches for this macro advance in source order.
            line += code[counted..start].matches('\n').count();
            counted = start;
            let at = format!("{rel}:{line}");
            let mut i = from;
            let mut keys = Vec::new();
            let mut plural = false;
            let ok = (|| {
                match mac {
                    "trn!(" => {
                        i += skip_expr(&code[i..])? + 1;
                        keys.push(literal_after(&code, &mut i)?);
                        comma_after(&code, &mut i)?;
                        keys.push(literal_after(&code, &mut i)?);
                        plural = true;
                    }
                    "trc!(" => {
                        let ctx = literal_after(&code, &mut i)?;
                        comma_after(&code, &mut i)?;
                        keys.push(format!("{ctx}|{}", literal_after(&code, &mut i)?));
                    }
                    _ => keys.push(literal_after(&code, &mut i)?),
                }
                Some(())
            })();
            assert!(ok.is_some(), "{at}: could not read the literal of {mac}…); keys must be plain string literals");
            uses.extend(keys.into_iter().map(|key| Use { key, at: at.clone(), plural }));
        }
    }
}

#[test]
fn scan_keeps_source_locations_across_comments_and_skipped_matches() {
    let mut uses = Vec::new();
    let text = r#"tr!("One"); tr!("Two");
    // tr!("Comment")
    other_tr!("Skip");
    trn!(count, "Game", "Games");
    tr!("Three");
    #[cfg(test)]
mod tests { tr!("Ignore"); }"#;
    scan(Path::new("sample.rs"), text, &mut uses);
    let locations: Vec<_> = uses.iter().map(|u| (u.key.as_str(), u.at.as_str())).collect();
    assert_eq!(
        locations,
        [("One", "sample.rs:1"), ("Two", "sample.rs:1"), ("Three", "sample.rs:5"), ("Game", "sample.rs:4"), ("Games", "sample.rs:4")]
    );
}

fn placeholders(s: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        let tail = &rest[i + 1..];
        if let Some(after) = tail.strip_prefix('{') {
            rest = after;
            continue;
        }
        match tail.find('}') {
            Some(end) if !tail[..end].is_empty() && tail[..end].chars().all(|c| c.is_alphanumeric() || c == '_') => {
                out.insert(tail[..end].to_string());
                rest = &tail[end + 1..];
            }
            _ => rest = tail,
        }
    }
    out
}

#[test]
fn every_key_is_translated_and_every_translation_used() {
    assert!(USES.len() > 10, "the scan found almost nothing ({} keys)", USES.len());
    // Each catalog is independent. Join in language order so diagnostics stay reproducible.
    let problems: Vec<_> = std::thread::scope(|scope| {
        let checks = Lang::TRANSLATED.map(|lang| scope.spawn(move || check_language(lang, &USES)));
        checks.into_iter().flat_map(|check| check.join().unwrap()).collect()
    });
    assert!(problems.is_empty(), "{} problem(s):\n{}", problems.len(), problems.join("\n"));
}

/// `plurals/pl.json` holds the four Polish forms (`one`, `few`, `many`,
/// `other`) of each `trn!` pair, keyed by its English singular, then plural.
#[test]
fn every_plural_pair_has_its_polish_forms() {
    // `scan` pushes the singular and plural of each `trn!` one after the other.
    let plurals: Vec<&Use> = USES.iter().filter(|u| u.plural).collect();
    assert!(plurals.len() > 10 && plurals.len().is_multiple_of(2), "the scan found {} plural keys", plurals.len());
    let mut pairs: BTreeMap<(&str, &str), &str> = BTreeMap::new();
    for pair in plurals.as_chunks::<2>().0 {
        pairs.entry((pair[0].key.as_str(), pair[1].key.as_str())).or_insert(pair[0].at.as_str());
    }

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("plurals/pl.json");
    let catalog: BTreeMap<String, BTreeMap<String, Vec<String>>> = serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
        .expect("plurals/pl.json: a map of singular → plural → [one, few, many, other]");

    let mut problems = Vec::new();
    for ((one, other), at) in &pairs {
        if !catalog.get(*one).is_some_and(|p| p.contains_key(*other)) {
            problems.push(format!("{at}: ({one:?}, {other:?}) has no forms in plurals/pl.json"));
        }
    }
    for (one, by_other) in &catalog {
        for (other, forms) in by_other {
            if !pairs.contains_key(&(one.as_str(), other.as_str())) {
                problems.push(format!("plurals/pl.json: ({one:?}, {other:?}) is not a trn! pair anywhere"));
                continue;
            }
            if forms.len() != 4 {
                problems.push(format!("plurals/pl.json: ({one:?}, {other:?}) has {} forms, not 4", forms.len()));
            }
            let mut allowed = placeholders(one);
            allowed.extend(placeholders(other));
            allowed.insert("n".into());
            for form in forms {
                if form.trim().is_empty() {
                    problems.push(format!("plurals/pl.json: ({one:?}, {other:?}) has an empty form"));
                    continue;
                }
                let extra: Vec<_> = placeholders(form).difference(&allowed).cloned().collect();
                if !extra.is_empty() {
                    problems.push(format!("plurals/pl.json: {form:?} uses {extra:?}, which ({one:?}, {other:?}) does not have"));
                }
                if let Some(problem) = marks_problem(one, form) {
                    problems.push(format!("plurals/pl.json: {form:?} {problem} ({one:?})"));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{} problem(s):\n{}", problems.len(), problems.join("\n"));
}

/// `plurals/uk.json` holds the four Ukrainian forms (`one`, `few`, `many`,
/// `other`) of each `trn!` pair, keyed by its English singular, then plural.
#[test]
fn every_plural_pair_has_its_ukrainian_forms() {
    // `scan` pushes the singular and plural of each `trn!` one after the other.
    let plurals: Vec<&Use> = USES.iter().filter(|u| u.plural).collect();
    assert!(plurals.len() > 10 && plurals.len().is_multiple_of(2), "the scan found {} plural keys", plurals.len());
    let mut pairs: BTreeMap<(&str, &str), &str> = BTreeMap::new();
    for pair in plurals.as_chunks::<2>().0 {
        pairs.entry((pair[0].key.as_str(), pair[1].key.as_str())).or_insert(pair[0].at.as_str());
    }

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("plurals/uk.json");
    let catalog: BTreeMap<String, BTreeMap<String, Vec<String>>> = serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
        .expect("plurals/uk.json: a map of singular → plural → [one, few, many, other]");

    let mut problems = Vec::new();
    for ((one, other), at) in &pairs {
        if !catalog.get(*one).is_some_and(|p| p.contains_key(*other)) {
            problems.push(format!("{at}: ({one:?}, {other:?}) has no forms in plurals/uk.json"));
        }
    }
    for (one, by_other) in &catalog {
        for (other, forms) in by_other {
            if !pairs.contains_key(&(one.as_str(), other.as_str())) {
                problems.push(format!("plurals/uk.json: ({one:?}, {other:?}) is not a trn! pair anywhere"));
                continue;
            }
            if forms.len() != 4 {
                problems.push(format!("plurals/uk.json: ({one:?}, {other:?}) has {} forms, not 4", forms.len()));
            }
            let mut allowed = placeholders(one);
            allowed.extend(placeholders(other));
            allowed.insert("n".into());
            for form in forms {
                if form.trim().is_empty() {
                    problems.push(format!("plurals/uk.json: ({one:?}, {other:?}) has an empty form"));
                    continue;
                }
                let extra: Vec<_> = placeholders(form).difference(&allowed).cloned().collect();
                if !extra.is_empty() {
                    problems.push(format!("plurals/uk.json: {form:?} uses {extra:?}, which ({one:?}, {other:?}) does not have"));
                }
                if let Some(problem) = marks_problem(one, form) {
                    problems.push(format!("plurals/uk.json: {form:?} {problem} ({one:?})"));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{} problem(s):\n{}", problems.len(), problems.join("\n"));
}

fn locale_files(lang: Lang) -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("locales").join(lang.code());
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("reading {}: {e}", p.display()));
            (name, text)
        })
        .collect()
}

fn check_language(lang: Lang, uses: &[Use]) -> Vec<String> {
    let mut problems = Vec::new();
    let code = lang.code();
    let files = locale_files(lang);
    let mut translations: BTreeMap<String, (String, &str)> = BTreeMap::new();
    for (file, text) in &files {
        let map: serde_json::Map<String, serde_json::Value> = match serde_json::from_str(text) {
            Ok(m) => m,
            Err(e) => {
                problems.push(format!("locales/{code}/{file}: not a JSON object of strings: {e}"));
                continue;
            }
        };
        for (k, v) in map {
            let Some(v) = v.as_str() else {
                problems.push(format!("locales/{code}/{file}: {k:?} is not a string"));
                continue;
            };
            if v.trim().is_empty() {
                problems.push(format!("locales/{code}/{file}: {k:?} has an empty translation"));
                continue;
            }
            if let Some((prev, prev_file)) = translations.get(&k) {
                if prev != v {
                    problems.push(format!("{code} {k:?}: {prev:?} in {prev_file}, {v:?} in {file}"));
                }
                continue;
            }
            translations.insert(k, (v.to_string(), file.as_str()));
        }
    }

    let used: BTreeSet<&str> = uses.iter().map(|u| u.key.as_str()).collect();
    let mut missing: BTreeMap<&str, &Use> = BTreeMap::new();
    for u in uses {
        match translations.get(&u.key) {
            None => {
                missing.entry(&u.key).or_insert(u);
            }
            Some((v, file)) => {
                let mut allowed = placeholders(&u.key);
                if u.plural {
                    allowed.insert("n".into());
                }
                let extra: Vec<_> = placeholders(v).difference(&allowed).cloned().collect();
                if !extra.is_empty() {
                    problems.push(format!("{} ({code}/{file}): {:?} uses {extra:?}, which {:?} does not have", u.at, v, u.key));
                }
                if let Some(problem) = marks_problem(&u.key, v) {
                    problems.push(format!("{} ({code}/{file}): {v:?} {problem} ({:?})", u.at, u.key));
                }
            }
        }
    }
    for (k, (_, file)) in &translations {
        if !used.contains(k.as_str()) {
            problems.push(format!("locales/{code}/{file}: {k:?} is not used anywhere"));
        }
    }
    if env_flag("HERONITE_I18N_MISSING") {
        for (k, u) in &missing {
            println!("  [{code}] {}: \"\",  // {}", serde_json::to_string(k).unwrap(), u.at);
        }
    }
    for (k, u) in &missing {
        problems.push(format!("{}: {k:?} has no {code} translation", u.at));
    }
    problems
}

fn marked_runs(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let (mut runs, mut open, mut start, mut i): (Vec<&str>, Option<&[u8]>, usize, usize) = (Vec::new(), None, 0, 0);
    while i + 1 < bytes.len() {
        let mark = &bytes[i..i + 2];
        if mark != b"**" && mark != b"~~" {
            i += 1;
            continue;
        }
        if open == Some(mark) {
            runs.push(&s[start..i]);
            open = None;
        } else {
            open = Some(mark);
        }
        i += 2;
        start = i;
    }
    runs
}

fn marks_problem(key: &str, translation: &str) -> Option<String> {
    for mark in ["**", "~~"] {
        let (want, got) = (key.matches(mark).count(), translation.matches(mark).count());
        if want != got {
            return Some(format!("has {got} `{mark}` where the key has {want}"));
        }
    }
    let marked = key.contains("**") || key.contains("~~");
    if marked && marked_runs(translation).iter().any(|run| run.is_empty() || run.trim() != *run) {
        return Some("has a `**` or `~~` run that is empty or starts or ends with a space".into());
    }
    None
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0")
}

#[test]
fn marks_must_match_the_key() {
    assert_eq!(marked_runs("**{n}** in ~~{m}~~, **{t}**"), ["{n}", "{m}", "{t}"]);
    assert_eq!(marks_problem("**{n} games** in {m}", "**{n} игр** в {m}"), None);
    assert_eq!(marks_problem("Plain {n}", "Простой {n}"), None);
    assert!(marks_problem("**{n} games**", "** {n} игр").is_some(), "a lost mark");
    assert!(marks_problem("**{game}** · {day}", "** {game} * * {day}").is_some(), "a broken mark");
    assert!(marks_problem("**{day}**: {n}", "** {day} **: {n}").is_some(), "spaces inside");
    assert!(marks_problem("~~{share}%~~ of it", "~~ {share}%~~ из").is_some(), "a space inside an accent");
}
