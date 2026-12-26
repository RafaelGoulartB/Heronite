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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_get_finds_nested_values_and_skips_comments_and_blank_lines() {
        let text = "\
# leading comment
backup:
  # indented comment
  path: /mnt/backups

  other: x
runtime:
  threads: 12
";
        assert_eq!(yaml_get(text, &["backup", "path"]).as_deref(), Some("/mnt/backups"));
        assert_eq!(yaml_get(text, &["runtime", "threads"]).as_deref(), Some("12"));
        assert_eq!(yaml_get("backup: value\n", &["backup"]).as_deref(), Some("value"));
        assert_eq!(yaml_get(text, &["backup"]), None, "a key with no inline value is not itself a scalar");
        assert_eq!(yaml_get(text, &["missing", "path"]), None);
        assert_eq!(yaml_get(text, &["backup", "missing"]), None);
        assert_eq!(yaml_get("backup:\npath: x\n", &["backup", "path"]), None, "the nested key needs its indentation");

        // Quoted values lose their outer quotes and backslash escapes.
        let quoted = "backup:\n  path: \"C:\\\\saves \\\"x\\\"\"\n  single: 'a b'\n";
        assert_eq!(yaml_get(quoted, &["backup", "path"]).as_deref(), Some("C:\\saves \"x\""));
        assert_eq!(yaml_get(quoted, &["backup", "single"]).as_deref(), Some("a b"));

        // Block scalars and empty values are not one-line scalars.
        assert_eq!(yaml_get("backup:\n  path: |\n    a\n", &["backup", "path"]), None);
        assert_eq!(yaml_get("backup:\n  path: >\n    a\n", &["backup", "path"]), None);
        assert_eq!(yaml_get("backup:\n  path:\n", &["backup", "path"]), None);
        assert_eq!(yaml_get("", &["backup", "path"]), None);
        assert_eq!(yaml_get("backup: value\n", &["backup", "path"]), None);
    }

    #[test]
    fn unescape_double_quoted_handles_only_backslash_quote_slash_escapes() {
        assert_eq!(unescape_double_quoted(r#"a\"b\\c\/d"#), "a\"b\\c/d");
        assert_eq!(unescape_double_quoted(r"line\nnext"), r"line\nnext");
        assert_eq!(unescape_double_quoted(r"trailing\\"), r"trailing\");
        assert_eq!(unescape_double_quoted("plain"), "plain");
    }

    #[test]
    fn expand_home_only_touches_a_leading_tilde() {
        assert_eq!(expand_home("~/saves", "/home/u"), "/home/u/saves");
        assert_eq!(expand_home("  ~/saves  ", "/home/u/"), "/home/u/saves");
        assert_eq!(expand_home("~", "/home/u"), "/home/u");
        assert_eq!(expand_home("~other/saves", "/home/u"), "~other/saves");
        assert_eq!(expand_home("/abs/path", "/home/u"), "/abs/path");
        assert_eq!(expand_home("  rel/path ", "/home/u"), "rel/path");
        assert_eq!(expand_home("", "/home/u"), "");
    }

    #[test]
    fn scalar_unquotes_single_and_double_quotes_but_not_unclosed_ones() {
        assert_eq!(scalar("  plain  "), "plain");
        assert_eq!(scalar("'it''s'"), "it's");
        assert_eq!(scalar("\"a\\\"b\""), "a\"b");
        assert_eq!(scalar("'unclosed"), "'unclosed");
        assert_eq!(scalar("\"a\" extra"), "\"a\" extra");
        assert_eq!(scalar("'"), "'");
        assert_eq!(scalar("''"), "");
    }
}
