#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    Heading(String),
    Bullet(String),
    Text(String),
}

pub fn parse(markdown: &str) -> Vec<Note> {
    let mut out = Vec::new();
    for line in strip_comments(markdown).lines() {
        // Pictures are for "What's new".
        let (line, _) = take_image(line);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            let text = heading(line);
            if !text.is_empty() {
                out.push(Note::Heading(text));
            }
        } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            out.push(Note::Bullet(inline(item)));
        } else {
            out.push(Note::Text(inline(line)));
        }
    }
    out
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The text of a heading, without the emoji of the group names: they are not in the app's fonts.
pub(super) fn heading(line: &str) -> String {
    inline(line.trim_start_matches('#')).trim_start_matches(|c: char| !c.is_alphanumeric()).to_string()
}

/// The first picture of `line` (`![alt](url)`, or the `<img src="url">` GitHub writes for one it resized) and the line without it. Its address is only given when it is `https://`.
pub(super) fn take_image(line: &str) -> (String, Option<String>) {
    let markdown = || {
        let start = line.find("![")?;
        let open = start + line[start..].find("](")? + 2;
        let end = open + line[open..].find(')')?;
        // `(url "title")`
        Some((start, end + 1, line[open..end].split_whitespace().next()?))
    };
    let html = || {
        let start = line.find("<img ")?;
        let end = start + line[start..].find('>')? + 1;
        let src = start + line[start..end].find("src=\"")? + 5;
        Some((start, end, &line[src..src + line[src..end].find('"')?]))
    };
    match markdown().or_else(html) {
        Some((start, end, url)) => {
            (format!("{}{}", &line[..start], &line[end..]), Some(url).filter(|u| u.starts_with("https://")).map(str::to_owned))
        }
        None => (line.to_owned(), None),
    }
}

/// Links become their text, emphasis and code marks go, and a trailing commit reference (`(abc1234)`) is dropped.
pub(super) fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find("](").map(|i| open + i) else { break };
        let Some(end) = rest[close..].find(')').map(|i| close + i) else { break };
        out.push_str(&rest[..open]);
        out.push_str(&rest[open + 1..close]);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    let mut out = out.replace("**", "").replace('`', "");
    let trimmed = out.trim_end();
    if let Some(start) = trimmed.rfind(" (") {
        let inner = &trimmed[start + 2..];
        if let Some(hash) = inner.strip_suffix(')') {
            if (7..=40).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                out.truncate(start);
            }
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_leaves_its_line() {
        let image = |l: &str| take_image(l).1;
        assert_eq!(take_image("  ![A cover](https://x/a.png \"t\") after"), ("   after".into(), Some("https://x/a.png".into())));
        assert_eq!(image("<img width=\"900\" alt=\"a\" src=\"https://x/b.png\" />").as_deref(), Some("https://x/b.png"));
        assert_eq!(take_image("![x](file:///etc/passwd)"), (String::new(), None));
        assert_eq!(take_image("a ![broken](https://x"), ("a ![broken](https://x".into(), None));
        assert_eq!(parse("- One\n  ![One](https://x/1.png)\n- Two"), [Note::Bullet("One".into()), Note::Bullet("Two".into())]);
    }
}
