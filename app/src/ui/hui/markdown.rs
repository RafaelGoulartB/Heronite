//! The markdown a HUI `Rich` node may hold, read into blocks and spans:
//! headings, bullet and numbered lists, code blocks, and inside a line bold,
//! italic, inline code and links (only `https` ones are links). Pure: the
//! renderer draws what this returns.

use heronite_package::id::https_url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpanKind {
    Plain,
    Bold,
    Italic,
    Code,
    /// A link to an `https` address.
    Link(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub kind: SpanKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    Bullet(Vec<Span>),
    /// The number as written (`3.`), then the item.
    Numbered(u32, Vec<Span>),
    Code(String),
}

fn span(text: &str, kind: SpanKind) -> Span {
    Span { text: text.to_owned(), kind }
}

/// The index of `needle` in `s` at or after `from`.
fn find_from(s: &str, needle: &str, from: usize) -> Option<usize> {
    s.get(from..)?.find(needle).map(|i| i + from)
}

/// Reads the inline marks of one line.
pub fn parse_inline(line: &str) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut plain = String::new();
    let flush = |plain: &mut String, out: &mut Vec<Span>| {
        if !plain.is_empty() {
            out.push(Span { text: std::mem::take(plain), kind: SpanKind::Plain });
        }
    };
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];
        let c = bytes[i];
        // `**bold**` and `__bold__`.
        if rest.starts_with("**") || rest.starts_with("__") {
            let mark = &rest[..2];
            let boundary_ok = mark == "**" || i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if let Some(end) = find_from(line, mark, i + 2).filter(|e| *e > i + 2 && boundary_ok) {
                flush(&mut plain, &mut out);
                out.push(span(&line[i + 2..end], SpanKind::Bold));
                i = end + 2;
                continue;
            }
        }
        if c == b'`' {
            if let Some(end) = find_from(line, "`", i + 1).filter(|e| *e > i + 1) {
                flush(&mut plain, &mut out);
                out.push(span(&line[i + 1..end], SpanKind::Code));
                i = end + 1;
                continue;
            }
        }
        // `*italic*` and `_italic_` (an underscore inside a word is not one).
        if (c == b'*' || c == b'_') && !rest[1..].starts_with(c as char) {
            let boundary_ok = c == b'*' || i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let mark = &rest[..1];
            if let Some(end) = find_from(line, mark, i + 1).filter(|e| {
                *e > i + 1
                    && !line[i + 1..*e].starts_with(' ')
                    && !line[i + 1..*e].ends_with(' ')
                    && (c == b'*' || !is_word_byte(bytes.get(e + 1)))
            }) {
                if boundary_ok {
                    flush(&mut plain, &mut out);
                    out.push(span(&line[i + 1..end], SpanKind::Italic));
                    i = end + 1;
                    continue;
                }
            }
        }
        // `[label](https://...)`.
        if c == b'[' {
            if let Some(mid) = find_from(line, "](", i + 1) {
                if let Some(end) = find_from(line, ")", mid + 2) {
                    let (label, url) = (&line[i + 1..mid], line[mid + 2..end].trim());
                    if !label.is_empty() && !label.contains('[') {
                        flush(&mut plain, &mut out);
                        if https_url(url) {
                            out.push(span(label, SpanKind::Link(url.to_owned())));
                        } else {
                            out.push(span(label, SpanKind::Plain));
                        }
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        let ch = rest.chars().next().unwrap_or(' ');
        plain.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut plain, &mut out);
    // Plain text next to plain text is one span.
    let mut merged: Vec<Span> = Vec::with_capacity(out.len());
    for s in out {
        match merged.last_mut() {
            Some(last) if last.kind == SpanKind::Plain && s.kind == SpanKind::Plain => last.text.push_str(&s.text),
            _ => merged.push(s),
        }
    }
    merged
}

fn is_word_byte(b: Option<&u8>) -> bool {
    b.is_some_and(|b| b.is_ascii_alphanumeric())
}

/// `3. text` or `3) text`: the number and the text.
fn numbered(line: &str) -> Option<(u32, &str)> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 6 {
        return None;
    }
    let rest = &line[digits..];
    let text = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))?;
    Some((line[..digits].parse().ok()?, text))
}

/// Reads a whole `Rich` text into blocks.
pub fn parse(markdown: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut code: Option<Vec<String>> = None;
    let mut paragraph: Vec<String> = Vec::new();
    let flush_paragraph = |paragraph: &mut Vec<String>, blocks: &mut Vec<Block>| {
        if !paragraph.is_empty() {
            blocks.push(Block::Paragraph(parse_inline(&paragraph.join(" "))));
            paragraph.clear();
        }
    };
    for line in markdown.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim_start().starts_with("```") {
            flush_paragraph(&mut paragraph, &mut blocks);
            match code.take() {
                Some(lines) => blocks.push(Block::Code(lines.join("\n"))),
                None => code = Some(Vec::new()),
            }
            continue;
        }
        if let Some(lines) = code.as_mut() {
            lines.push(trimmed.to_owned());
            continue;
        }
        let t = trimmed.trim_start();
        if t.is_empty() {
            flush_paragraph(&mut paragraph, &mut blocks);
        } else if let Some(h) = t.strip_prefix("### ") {
            flush_paragraph(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading(3, parse_inline(h)));
        } else if let Some(h) = t.strip_prefix("## ") {
            flush_paragraph(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading(2, parse_inline(h)));
        } else if let Some(h) = t.strip_prefix("# ") {
            flush_paragraph(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading(1, parse_inline(h)));
        } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ ")) {
            flush_paragraph(&mut paragraph, &mut blocks);
            blocks.push(Block::Bullet(parse_inline(b)));
        } else if let Some((n, text)) = numbered(t) {
            flush_paragraph(&mut paragraph, &mut blocks);
            blocks.push(Block::Numbered(n, parse_inline(text)));
        } else {
            paragraph.push(t.to_owned());
        }
    }
    flush_paragraph(&mut paragraph, &mut blocks);
    // A fence left open still shows what was in it.
    if let Some(lines) = code {
        blocks.push(Block::Code(lines.join("\n")));
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::{parse, parse_inline, Block, Span, SpanKind};

    fn plain(t: &str) -> Span {
        Span { text: t.into(), kind: SpanKind::Plain }
    }

    #[test]
    fn marks_inside_a_line() {
        let spans = parse_inline("a **bold** and *it* and `code` end");
        let kinds: Vec<_> = spans.iter().map(|s| (s.text.as_str(), s.kind.clone())).collect();
        assert_eq!(
            kinds,
            [
                ("a ", SpanKind::Plain),
                ("bold", SpanKind::Bold),
                (" and ", SpanKind::Plain),
                ("it", SpanKind::Italic),
                (" and ", SpanKind::Plain),
                ("code", SpanKind::Code),
                (" end", SpanKind::Plain),
            ]
        );
    }

    #[test]
    fn only_https_links_are_links() {
        let spans = parse_inline("see [docs](https://example.com/a) and [bad](javascript:alert(1)) and [http](http://x.io)");
        assert_eq!(spans[1], Span { text: "docs".into(), kind: SpanKind::Link("https://example.com/a".into()) });
        assert!(spans.iter().all(|s| !matches!(&s.kind, SpanKind::Link(u) if !u.starts_with("https://"))));
        assert!(spans.iter().any(|s| s.text.contains("bad")));
    }

    #[test]
    fn snake_case_and_stray_marks_stay_text() {
        assert_eq!(parse_inline("my_var_name and 2 * 3 * 4"), [plain("my_var_name and 2 * 3 * 4")]);
        assert_eq!(parse_inline("5 ** nothing"), [plain("5 ** nothing")]);
        assert_eq!(parse_inline("unclosed `code"), [plain("unclosed `code")]);
    }

    #[test]
    fn text_with_multibyte_characters_is_kept() {
        let spans = parse_inline("a\u{e9}\u{4e2d} **\u{3b1}** \u{1f600}");
        assert_eq!(spans[1].kind, SpanKind::Bold);
        assert_eq!(spans[1].text, "\u{3b1}");
        assert_eq!(spans[2].text, " \u{1f600}");
    }

    #[test]
    fn blocks_headings_lists_and_code() {
        let blocks = parse("# T\n\nfirst line\nsecond line\n\n- one\n* two\n1. a\n2) b\n```\nlet x = 1;\n```\nafter");
        assert_eq!(blocks[0], Block::Heading(1, vec![plain("T")]));
        assert_eq!(blocks[1], Block::Paragraph(vec![plain("first line second line")]));
        assert_eq!(blocks[2], Block::Bullet(vec![plain("one")]));
        assert_eq!(blocks[3], Block::Bullet(vec![plain("two")]));
        assert_eq!(blocks[4], Block::Numbered(1, vec![plain("a")]));
        assert_eq!(blocks[5], Block::Numbered(2, vec![plain("b")]));
        assert_eq!(blocks[6], Block::Code("let x = 1;".into()));
        assert_eq!(blocks[7], Block::Paragraph(vec![plain("after")]));
    }

    #[test]
    fn an_open_fence_still_shows_its_text() {
        assert_eq!(parse("```\nabc"), [Block::Code("abc".into())]);
    }
}
