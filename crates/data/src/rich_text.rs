//! The formatting of a description the user wrote: a few marks of Markdown.
//!
//! `**bold**`, `*italic*`, `<u>underline</u>`, `~~strikethrough~~`, `# heading`
//! and `- list`. Unlike Markdown, a line break is a line break, so a text
//! written before there was any formatting reads as it always did. A mark that
//! does not close, or stands between spaces, is just text; `\*` is a `*`.

/// Text in one style.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

impl Span {
    pub fn same_style(&self, other: &Span) -> bool {
        (self.bold, self.italic, self.underline, self.strike) == (other.bold, other.italic, other.underline, other.strike)
    }

    pub fn is_plain(&self) -> bool {
        self.same_style(&Span::default())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading(Vec<Span>),
    Para(Vec<Span>),
    ListItem(Vec<Span>),
    /// Only in the HTML of a store.
    Image {
        url: String,
        width: u32,
        height: u32,
    },
}

/// What the buttons of the editor do to the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Bold,
    Italic,
    Underline,
    Strike,
    Heading,
    List,
}

impl Mark {
    pub const ALL: [Mark; 6] = [Self::Bold, Self::Italic, Self::Underline, Self::Strike, Self::Heading, Self::List];

    /// What goes around the text; the marks of a whole line only have the first.
    fn around(self) -> (&'static str, &'static str) {
        match self {
            Self::Bold => ("**", "**"),
            Self::Italic => ("*", "*"),
            Self::Underline => ("<u>", "</u>"),
            Self::Strike => ("~~", "~~"),
            Self::Heading => ("# ", ""),
            Self::List => ("- ", ""),
        }
    }

    fn of_line(self) -> bool {
        matches!(self, Self::Heading | Self::List)
    }
}

/// The blocks of `text`; `None` when nothing in it is formatted.
pub fn parse(text: &str) -> Option<Vec<Block>> {
    let mut blocks = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let flush = |para: &mut Vec<String>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            blocks.push(Block::Para(inline(&para.join("\n"))));
            para.clear();
        }
    };
    for line in text.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            flush(&mut para, &mut blocks);
        } else if let Some(rest) = heading(&line) {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Heading(inline(rest)));
        } else if let Some(rest) = list_item(&line) {
            flush(&mut para, &mut blocks);
            blocks.push(Block::ListItem(inline(rest)));
        } else {
            para.push(line);
        }
    }
    flush(&mut para, &mut blocks);
    let formatted = |b: &Block| match b {
        Block::Para(spans) => spans.iter().any(|s| !s.is_plain()),
        _ => true,
    };
    // An escaped mark alone also has to lose its backslash.
    (blocks.iter().any(formatted) || escapes(text)).then_some(blocks)
}

/// The words of `blocks`, for the places that show one style.
pub fn plain(blocks: &[Block]) -> String {
    let mut out = String::new();
    let mut in_list = false;
    for block in blocks {
        let (spans, item) = match block {
            Block::Heading(s) | Block::Para(s) => (s, false),
            Block::ListItem(s) => (s, true),
            Block::Image { .. } => continue,
        };
        if !out.is_empty() {
            out.push_str(if in_list && item { "\n" } else { "\n\n" });
        }
        if item {
            out.push_str("\u{2022} ");
        }
        out.extend(spans.iter().map(|s| s.text.as_str()));
        in_list = item;
    }
    out
}

/// Whether `text` was pasted as HTML (a store's page, Playnite's description).
pub fn is_html(text: &str) -> bool {
    const TAGS: [&str; 16] = ["p", "br", "div", "ul", "ol", "li", "h1", "h2", "h3", "h4", "h5", "h6", "a", "span", "img", "blockquote"];
    text.match_indices('<').any(|(at, _)| {
        let rest = &text[at + 1..];
        let name: String = rest.trim_start_matches('/').chars().take_while(char::is_ascii_alphanumeric).collect();
        let end = rest.trim_start_matches('/')[name.len()..].chars().next();
        matches!(end, Some('>' | '/' | ' ' | '\n' | '\t')) && rest.contains('>') && TAGS.iter().any(|t| name.eq_ignore_ascii_case(t))
    })
}

fn heading(line: &str) -> Option<&str> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let rest = line[level..].strip_prefix(' ')?;
    (1..=6).contains(&level).then_some(rest)
}

fn list_item(line: &str) -> Option<&str> {
    ["- ", "* ", "+ ", "\u{2022} "].into_iter().find_map(|mark| line.strip_prefix(mark))
}

const ESCAPABLE: &str = "\\*_~<#-+";

fn escapes(text: &str) -> bool {
    text.match_indices('\\').any(|(at, _)| text[at + 1..].starts_with(|c| ESCAPABLE.contains(c)))
}

fn inline(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    // Its bytes stand where the ones of `text` do.
    inline_into(text, &text.to_ascii_lowercase(), &Span::default(), &mut out);
    out
}

fn push(out: &mut Vec<Span>, text: &str, style: &Span) {
    match out.last_mut() {
        _ if text.is_empty() => {}
        Some(last) if last.same_style(style) => last.text.push_str(text),
        _ => out.push(Span { text: text.to_owned(), ..style.clone() }),
    }
}

fn inline_into(text: &str, lower: &str, style: &Span, out: &mut Vec<Span>) {
    let mut from = 0;
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        if c == '\\' && text[at + 1..].starts_with(|c| ESCAPABLE.contains(c)) {
            push(out, &text[from..at], style);
            from = at + 1;
            // Every escapable character is one byte.
            at += 2;
            continue;
        }
        let Some((inner, next, styled)) = marked(text, lower, at, style) else {
            at += c.len_utf8();
            continue;
        };
        push(out, &text[from..at], style);
        inline_into(&text[inner.clone()], &lower[inner], &styled, out);
        (from, at) = (next, next);
    }
    push(out, &text[from..], style);
}

/// The marked text that opens at `at`: where it is, where what follows it starts, and its style.
fn marked(text: &str, lower: &str, at: usize, style: &Span) -> Option<(std::ops::Range<usize>, usize, Span)> {
    let bold = || Span { bold: true, ..style.clone() };
    let italic = || Span { italic: true, ..style.clone() };
    let underline = || Span { underline: true, ..style.clone() };
    let strike = || Span { strike: true, ..style.clone() };
    match text.as_bytes()[at] {
        b'<' => {
            let (name, _) = lower[at + 1..].split_once('>')?;
            let styled = match name {
                "b" | "strong" => bold(),
                "i" | "em" => italic(),
                "u" | "ins" => underline(),
                "s" | "del" => strike(),
                _ => return None,
            };
            let start = at + name.len() + 2;
            let close = format!("</{name}>");
            let end = start + lower[start..].find(&close)?;
            Some((start..end, end + close.len(), styled))
        }
        b'*' if text[at..].starts_with("**") => between(text, at, "**").map(|(r, n)| (r, n, bold())),
        b'~' if text[at..].starts_with("~~") => between(text, at, "~~").map(|(r, n)| (r, n, strike())),
        b'*' => between(text, at, "*").map(|(r, n)| (r, n, italic())),
        b'_' => between(text, at, "_").map(|(r, n)| (r, n, italic())),
        _ => None,
    }
}

/// The text between the `mark` at `at` and the one that closes it. The marks
/// touch the text they hold, and a single one is not inside a word
/// (`2*3*4`, `snake_case_name`).
fn between(text: &str, at: usize, mark: &str) -> Option<(std::ops::Range<usize>, usize)> {
    let single = mark.len() == 1;
    let c = mark.chars().next()?;
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let start = at + mark.len();
    let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
    if space(text[start..].chars().next()) || (single && word(text[..at].chars().next_back())) {
        return None;
    }
    let mut i = start;
    while let Some(next) = text[i..].chars().next() {
        if next == '\\' {
            i += 1 + text[i + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if next != c {
            i += next.len_utf8();
            continue;
        }
        let run = text[i..].chars().take_while(|x| *x == c).count();
        let closes = i > start && !space(text[..i].chars().next_back()) && if single { run != 2 } else { run >= mark.len() };
        // `***both***`: the outer mark is the last of the run.
        let end = i + run - mark.len().min(run);
        if closes && !(single && word(text[end + mark.len()..].chars().next())) {
            return Some((start..end, end + mark.len()));
        }
        i += run;
    }
    None
}

/// `text` with `mark` put on `selected` (byte offsets) or, when it is there
/// already, taken off, and what is selected afterwards. Each line gets marks of its own.
pub fn toggle(text: &str, selected: std::ops::Range<usize>, mark: Mark) -> (String, std::ops::Range<usize>) {
    let (open, close) = mark.around();
    if !mark.of_line() && selected.is_empty() {
        // Nothing selected: the marks, with the cursor between them.
        let at = selected.start;
        let next = format!("{}{open}{close}{}", &text[..at], &text[at..]);
        return (next, at + open.len()..at + open.len());
    }
    if !mark.of_line() {
        // The marks may be selected, or right outside what is.
        let (before, after) = (&text[..selected.start], &text[selected.end..]);
        let own = before.ends_with(open) && after.starts_with(close);
        // `*` next to `**` is the bold's.
        let bolds = mark == Mark::Italic && before.ends_with("**") && !before.ends_with("***");
        if own && !bolds {
            let start = selected.start - open.len();
            let next = format!("{}{}{}", &text[..start], &text[selected.clone()], &after[close.len()..]);
            return (next, start..start + selected.len());
        }
    }
    let range = if mark.of_line() {
        let start = text[..selected.start].rfind('\n').map_or(0, |i| i + 1);
        let end = text[selected.end..].find('\n').map_or(text.len(), |i| selected.end + i);
        start..end
    } else {
        selected.clone()
    };
    let lines: Vec<&str> = text[range.clone()].split('\n').collect();
    let has = |line: &str| {
        let words = line.trim();
        let bolds = mark == Mark::Italic && words.starts_with("**") && !words.starts_with("***");
        words.len() >= open.len() + close.len() && words.starts_with(open) && words.ends_with(close) && !bolds
    };
    let filled = |line: &&str| !line.trim().is_empty();
    // A line mark also goes on an empty line, to type after it.
    let blank = lines.iter().all(|l| !filled(l));
    let on = !blank && lines.iter().filter(|l| filled(l)).all(|l| has(l));
    let changed: Vec<String> = lines
        .iter()
        .map(|line| {
            if !filled(line) && !(blank && mark.of_line()) {
                return (*line).to_owned();
            }
            let words = line.trim();
            let lead = &line[..line.len() - line.trim_start().len()];
            let trail = &line[lead.len() + words.len()..];
            if on {
                return format!("{lead}{}{trail}", &words[open.len()..words.len() - close.len()]);
            }
            if has(line) {
                return (*line).to_owned();
            }
            // The mark of the line stays before the ones of its text.
            let prefix = words.len() - heading(words).or_else(|| list_item(words)).unwrap_or(words).len();
            if mark.of_line() {
                return format!("{open}{}", &words[prefix..]);
            }
            format!("{lead}{}{open}{}{close}{trail}", &words[..prefix], &words[prefix..])
        })
        .collect();
    let changed = changed.join("\n");
    let next = format!("{}{changed}{}", &text[..range.start], &text[range.end..]);
    let end = range.start + changed.len();
    let selection = if mark.of_line() && selected.is_empty() { end..end } else { range.start..end };
    (next, selection)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spans as HTML, to read them at a glance.
    fn show(blocks: &[Block]) -> String {
        let spans = |s: &[Span]| -> String {
            s.iter()
                .map(|s| {
                    let mut t = s.text.clone();
                    for (on, tag) in [(s.strike, "s"), (s.underline, "u"), (s.italic, "i"), (s.bold, "b")] {
                        if on {
                            t = format!("<{tag}>{t}</{tag}>");
                        }
                    }
                    t
                })
                .collect()
        };
        blocks
            .iter()
            .map(|b| match b {
                Block::Heading(s) => format!("[h {}]", spans(s)),
                Block::Para(s) => format!("[p {}]", spans(s)),
                Block::ListItem(s) => format!("[li {}]", spans(s)),
                Block::Image { url, .. } => format!("[img {url}]"),
            })
            .collect()
    }

    fn shown(text: &str) -> String {
        parse(text).map_or("plain".into(), |b| show(&b))
    }

    #[test]
    fn marks_become_styles() {
        assert_eq!(shown("A **bold** and *italic* and _too_"), "[p A <b>bold</b> and <i>italic</i> and <i>too</i>]");
        assert_eq!(shown("<u>under</u> ~~gone~~ <B>x</B>"), "[p <u>under</u> <s>gone</s> <b>x</b>]");
        assert_eq!(shown("**bold *both* bold**"), "[p <b>bold </b><b><i>both</i></b><b> bold</b>]");
        assert_eq!(shown("***both***"), "[p <b><i>both</i></b>]");
        assert_eq!(shown("**<u>é ü</u>**, fim"), "[p <b><u>é ü</u></b>, fim]");
        assert_eq!(shown("*a **b** c*"), "[p <i>a </i><b><i>b</i></b><i> c</i>]");
    }

    #[test]
    fn lines_become_blocks_and_breaks_stay() {
        assert_eq!(shown("# Story\nOne\nTwo\n\nThree\n- a\n* **b**\n• c"), "[h Story][p One\nTwo][p Three][li a][li <b>b</b>][li c]");
        assert_eq!(plain(&parse("# Story\nOne\nTwo\n- a\n- *b*\nEnd").unwrap()), "Story\n\nOne\nTwo\n\n\u{2022} a\n\u{2022} b\n\nEnd");
    }

    #[test]
    fn a_text_without_formatting_is_left_alone() {
        for text in
            ["", "Plain.\n\nTwo lines", "2*3*4 = 24", "5 * 3 * 2", "a snake_case_name", "**open", "#1 in sales", "-5 degrees", "a < b > c"]
        {
            assert_eq!(shown(text), "plain", "{text:?}");
        }
        assert_eq!(shown(r"\*not italic\* and \- C:\dir"), r"[p *not italic* and - C:\dir]");
    }

    #[test]
    fn odd_marks_never_panic() {
        for text in [
            "*", "**", "***", "****", "\\", "*\\", "<", "<>", "</b>", "<b>", "~~~~", "_é_", "*é", "é*é*é", "**a*", "*a**", "** a **", "#",
            "- ",
        ] {
            let _ = parse(text);
            let _ = is_html(text);
        }
    }

    #[test]
    fn html_is_told_from_our_tags() {
        assert!(is_html("<p>Hi</p>") && is_html("One<br>Two") && is_html("a <a href=\"x\">b</a>") && is_html("<BR/>"));
        assert!(!is_html("<u>x</u> and <b>y</b>") && !is_html("a < p and p > b") && !is_html("<3 it"));
    }

    #[test]
    fn a_button_marks_and_unmarks_the_selection() {
        let t = "Play this game";
        let (s, r) = toggle(t, 5..9, Mark::Bold);
        assert_eq!((s.as_str(), &s[r.clone()]), ("Play **this** game", "**this**"));
        assert_eq!(toggle(&s, r, Mark::Bold), (t.into(), 5..9));
        assert_eq!(toggle(&s, 7..11, Mark::Bold), (t.into(), 5..9), "the marks around it");
        assert_eq!(toggle(&s, 7..11, Mark::Italic).0, "Play ***this*** game");
        assert_eq!(toggle(t, 4..10, Mark::Underline).0, "Play <u>this</u> game", "the spaces stay out");
        assert_eq!(toggle("ab", 1..1, Mark::Bold), ("a****b".into(), 3..3));
    }

    #[test]
    fn a_button_works_line_by_line() {
        let (s, r) = toggle("- one\n\ntwo", 0..10, Mark::Bold);
        assert_eq!((s.as_str(), r), ("- **one**\n\n**two**", 0..18));
        let (s, r) = toggle("one\ntwo\nthree", 1..5, Mark::List);
        assert_eq!((s.as_str(), r.clone()), ("- one\n- two\nthree", 0..11));
        assert_eq!(toggle(&s, r, Mark::List).0, "one\ntwo\nthree");
        assert_eq!(toggle("- one", 3..3, Mark::Heading), ("# one".into(), 5..5), "a line is one thing");
        assert_eq!(toggle("a\n", 2..2, Mark::List), ("a\n- ".into(), 4..4));
    }
}
