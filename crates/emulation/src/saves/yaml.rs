//! The small indentation-only YAML reads the old formats need.

/// A scalar at a nested key path (keys indented by two spaces under each
/// other), like the old Ludusavi config and `mapping.yaml`.
pub fn yaml_get(text: &str, keys: &[&str]) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut from = 0usize;
    let mut indent = 0usize;
    for (depth, key) in keys.iter().enumerate() {
        let needle = format!("{key}:");
        let mut next: Option<(usize, usize)> = None;
        let mut i = from;
        while i < lines.len() {
            let raw = lines[i];
            let trimmed = raw.trim_start();
            if raw.trim().is_empty() || trimmed.starts_with('#') {
                i += 1;
                continue;
            }
            let current = raw.chars().take_while(|c| *c == ' ').count();
            if i != from && current < indent {
                return None;
            }
            if current != indent || !trimmed.starts_with(&needle) {
                i += 1;
                continue;
            }
            let rest = trimmed[needle.len()..].trim();
            if depth == keys.len() - 1 {
                if rest.is_empty() || rest == "|" || rest == ">" {
                    return None;
                }
                let rest = rest.strip_prefix(['\'', '"']).unwrap_or(rest);
                let rest = rest.strip_suffix(['\'', '"']).unwrap_or(rest);
                return Some(unescape_double_quoted(rest));
            }
            next = Some((i + 1, current + 2));
            break;
        }
        let (f, ind) = next?;
        from = f;
        indent = ind;
    }
    None
}

pub fn unescape_double_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some(&next @ ('\\' | '"' | '/'))) => {
                out.push(next);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/// Turns `~/x` into `<home>/x`; other paths stay as they are.
pub fn expand_home(value: &str, home: &str) -> String {
    let v = value.trim();
    if v == "~" {
        home.to_string()
    } else if let Some(rest) = v.strip_prefix("~/") {
        let home = home.trim_end_matches(['/', '\\']);
        format!("{home}/{rest}")
    } else {
        v.to_string()
    }
}

/// Unquotes a one-line YAML scalar (`'it''s'` or `"x"` or bare).
pub fn scalar(text: &str) -> String {
    let t = text.trim();
    if t.len() >= 2 && t.starts_with('\'') && t.ends_with('\'') {
        return t[1..t.len() - 1].replace("''", "'");
    }
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        return unescape_double_quoted(&t[1..t.len() - 1]);
    }
    t.to_string()
}
