//! The formatting of a description the user wrote: a few marks of Markdown.
//!
//! `**bold**`, `*italic*`, `<u>underline</u>`, `~~strikethrough~~`, `# heading`
//! and `- list`. Unlike Markdown, a line break is a line break, so a text
//! written before there was any formatting reads as it always did. A mark that
//! does not close, or stands between spaces, is just text; `\*` is a `*`.

use std::ops::Range;

pub mod html;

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

    /// The style `mark` (not one of whole lines) puts on.
    fn style(&mut self, mark: Mark) -> &mut bool {
        match mark {
            Mark::Bold => &mut self.bold,
            Mark::Italic => &mut self.italic,
            Mark::Underline => &mut self.underline,
            _ => &mut self.strike,
        }
    }

    fn has(&self, mark: Mark) -> bool {
        *self.clone().style(mark)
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

    /// What goes around the text, the form the buttons write first; `html`:
    /// for a text pasted as HTML, where only tags are read.
    fn forms(self, html: bool) -> &'static [(&'static str, &'static str)] {
        match (self, html) {
            (Self::Bold, false) => &[("**", "**"), ("<b>", "</b>")],
            (Self::Bold, true) => &[("<b>", "</b>"), ("<strong>", "</strong>")],
            (Self::Italic, false) => &[("*", "*"), ("<i>", "</i>")],
            (Self::Italic, true) => &[("<i>", "</i>"), ("<em>", "</em>")],
            (Self::Underline, _) => &[("<u>", "</u>")],
            (Self::Strike, false) => &[("~~", "~~"), ("<s>", "</s>")],
            (Self::Strike, true) => &[("<s>", "</s>"), ("<del>", "</del>")],
            (Self::Heading, false) => &[("# ", "")],
            (Self::Heading, true) => &[("<h3>", "</h3>")],
            (Self::List, false) => &[("- ", "")],
            (Self::List, true) => &[("<li>", "</li>")],
        }
    }

    fn of_line(self) -> bool {
        matches!(self, Self::Heading | Self::List)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Heading,
    Para,
    ListItem,
}

/// A block before its marks are read: its lines without the spaces that do
/// not count, and where each byte of them stands in the source.
struct Section {
    kind: Kind,
    text: String,
    at: Vec<usize>,
}

fn sections(source: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    // Whether the last one takes the line that follows.
    let mut open = false;
    for line in source.lines() {
        let (mut text, mut at) = (String::with_capacity(line.len()), Vec::with_capacity(line.len()));
        for word in line.split_whitespace() {
            let start = word.as_ptr() as usize - source.as_ptr() as usize;
            if !text.is_empty() {
                text.push(' ');
                at.push(start);
            }
            text.push_str(word);
            at.extend(start..start + word.len());
        }
        let (kind, rest) = match (heading(&text), list_item(&text)) {
            (Some(rest), _) => (Kind::Heading, rest),
            (_, Some(rest)) => (Kind::ListItem, rest),
            _ => (Kind::Para, text.as_str()),
        };
        if text.is_empty() {
            open = false;
        } else if let (Kind::Para, true, Some(last)) = (kind, open, out.last_mut()) {
            last.text.push('\n');
            last.at.push(at[0]);
            last.text.push_str(&text);
            last.at.extend(at);
        } else {
            let at = at.split_off(text.len() - rest.len());
            out.push(Section { kind, text: rest.to_owned(), at });
            open = kind == Kind::Para;
        }
    }
    out
}

/// The blocks of `text`; `None` when nothing in it is formatted.
pub fn parse(text: &str) -> Option<Vec<Block>> {
    let block = |s: Section| match s.kind {
        Kind::Heading => Block::Heading(inline(&s.text)),
        Kind::Para => Block::Para(inline(&s.text)),
        Kind::ListItem => Block::ListItem(inline(&s.text)),
    };
    let blocks: Vec<Block> = sections(text).into_iter().map(block).collect();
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

/// `blocks` as the editor writes them: [`parse`] gives them back (a picture
/// has no mark and is left out).
pub fn to_text(blocks: &[Block]) -> String {
    let mut out = String::new();
    let mut in_list = false;
    for block in blocks {
        let (spans, mark, item) = match block {
            Block::Heading(s) => (s, "# ", false),
            Block::Para(s) => (s, "", false),
            Block::ListItem(s) => (s, "- ", true),
            Block::Image { .. } => continue,
        };
        if !out.is_empty() {
            out.push_str(if in_list && item { "\n" } else { "\n\n" });
        }
        out.push_str(mark);
        for (i, span) in spans.iter().enumerate() {
            let before = i.checked_sub(1).and_then(|i| spans[i].text.chars().next_back());
            let after = spans.get(i + 1).and_then(|s| s.text.chars().next());
            out.push_str(&marked_text(span, before, after));
        }
        in_list = item;
    }
    out
}

/// `span` with its marks; `before` and `after` are the characters it stands between.
fn marked_text(span: &Span, before: Option<char>, after: Option<char>) -> String {
    let words = span.text.trim();
    let plain = if parse(&span.text).is_none() {
        words.to_owned()
    } else {
        words.chars().flat_map(|c| ESCAPABLE.contains(c).then_some('\\').into_iter().chain([c])).collect()
    };
    if words.is_empty() {
        return span.text.clone();
    }
    let lead = &span.text[..span.text.len() - span.text.trim_start().len()];
    let trail = &span.text[lead.len() + words.len()..];
    // Between other letters or marks only the tags are not misread.
    let clear = |edge: &str, c: Option<char>| !edge.is_empty() || c.is_none_or(char::is_whitespace);
    let marks = clear(lead, before) && clear(trail, after) && !words.starts_with(['*', '~']) && !words.ends_with(['*', '~', '\\']);
    let mut text = plain;
    for (on, mark, tag) in [(span.italic, "*", "i"), (span.bold, "**", "b"), (span.strike, "~~", "s"), (span.underline, "", "u")] {
        if on {
            text = if marks && !mark.is_empty() { format!("{mark}{text}{mark}") } else { format!("<{tag}>{text}</{tag}>") };
        }
    }
    format!("{lead}{text}{trail}")
}

/// Whether `text` was pasted as HTML (a store's page, Playnite's description).
pub fn is_html(text: &str) -> bool {
    const TAGS: [&str; 16] = ["p", "br", "div", "ul", "ol", "li", "h1", "h2", "h3", "h4", "h5", "h6", "a", "span", "img", "blockquote"];
    text.match_indices('<').any(|(at, _)| {
        let rest = &text[at + 1..];
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        let end = rest.bytes().take(12).take_while(u8::is_ascii_alphanumeric).count();
        rest[end..].starts_with(|c: char| c == '>' || c == '/' || c.is_ascii_whitespace())
            && TAGS.iter().any(|t| rest[..end].eq_ignore_ascii_case(t))
            && ends(&rest[end..])
            && !text[..at].ends_with('\\')
    })
}

/// Whether the tag that `rest` is the attributes of has its own `>`: in
/// "<A or <b>B</b>" the first one never ends. A quoted value may hold either.
/// No tag has more attributes than are read: a text full of quotes that never
/// close is not read to its end for each tag.
fn ends(mut rest: &str) -> bool {
    for _ in 0..32 {
        let Some(i) = rest.find(['<', '>', '=']) else { return false };
        if !rest[i..].starts_with('=') {
            return rest[i..].starts_with('>');
        }
        rest = rest[i + 1..].trim_start();
        if let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            let Some(close) = rest[1..].find(quote) else { return false };
            rest = &rest[close + 2..];
        }
    }
    false
}

fn heading(line: &str) -> Option<&str> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let rest = line[level..].strip_prefix(' ')?;
    (1..=6).contains(&level).then_some(rest)
}

fn list_item(line: &str) -> Option<&str> {
    ["- ", "* ", "+ ", "\u{2022} "].into_iter().find_map(|mark| line.strip_prefix(mark))
}

const ESCAPABLE: &str = "\\*_~<#-+\u{2022}";

fn escapes(text: &str) -> bool {
    text.match_indices('\\').any(|(at, _)| text[at + 1..].starts_with(|c| ESCAPABLE.contains(c)))
}

fn inline(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    pieces(text, &mut |at, style| push(&mut out, &text[at], style));
    out
}

fn push(out: &mut Vec<Span>, text: &str, style: &Span) {
    match out.last_mut() {
        _ if text.is_empty() => {}
        Some(last) if last.same_style(style) => last.text.push_str(text),
        _ => out.push(Span { text: text.to_owned(), ..style.clone() }),
    }
}

/// Gives `out` what `text` shows, piece by piece, each with its style.
fn pieces(text: &str, out: &mut dyn FnMut(Range<usize>, &Span)) {
    // Its bytes stand where the ones of `text` do.
    pieces_in(text, &text.to_ascii_lowercase(), 0, &Span::default(), out);
}

/// The marks of `text`, those inside others included: a mark whose style is on
/// already is text, so they nest four deep at most. `base`: where `text`
/// starts in the whole.
fn pieces_in(text: &str, lower: &str, base: usize, style: &Span, out: &mut dyn FnMut(Range<usize>, &Span)) {
    let mut unclosed = Unclosed::default();
    let mut from = 0;
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        if c == '\\' && text[at + 1..].starts_with(|c| ESCAPABLE.contains(c)) {
            out(base + from..base + at, style);
            from = at + 1;
            at += 1 + text[at + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        let Some((inner, next, styled)) = marked(text, lower, at, style, &mut unclosed) else {
            at += c.len_utf8();
            continue;
        };
        out(base + from..base + at, style);
        pieces_in(&text[inner.clone()], &lower[inner.clone()], base + inner.start, &styled, out);
        (from, at) = (next, next);
    }
    out(base + from..base + text.len(), style);
}

/// The marks and tags nothing closes from some point on: nothing closes a
/// later one either, so a text full of them is read once and not once for each.
#[derive(Default)]
struct Unclosed(Vec<&'static str>);

impl Unclosed {
    fn find<T>(&mut self, mark: &'static str, search: impl FnOnce() -> Search<T>) -> Option<T> {
        if self.0.contains(&mark) {
            return None;
        }
        match search() {
            Search::Closed(found) => Some(found),
            Search::NotAMark => None,
            Search::Unclosed => {
                self.0.push(mark);
                None
            }
        }
    }
}

enum Search<T> {
    Closed(T),
    /// What stands there opens nothing.
    NotAMark,
    Unclosed,
}

type Marked = (Range<usize>, usize);

/// `style` with `mark` on; `None` when it is already.
fn with(style: &Span, mark: Mark) -> Option<Span> {
    let mut next = style.clone();
    (!std::mem::replace(next.style(mark), true)).then_some(next)
}

/// The marked text that opens at `at`: where it is, where what follows it starts, and its style.
fn marked(text: &str, lower: &str, at: usize, style: &Span, unclosed: &mut Unclosed) -> Option<(Range<usize>, usize, Span)> {
    const TAGS: [(&str, &str, Mark); 8] = [
        ("<b>", "</b>", Mark::Bold),
        ("<strong>", "</strong>", Mark::Bold),
        ("<i>", "</i>", Mark::Italic),
        ("<em>", "</em>", Mark::Italic),
        ("<u>", "</u>", Mark::Underline),
        ("<ins>", "</ins>", Mark::Underline),
        ("<s>", "</s>", Mark::Strike),
        ("<del>", "</del>", Mark::Strike),
    ];
    let rest = &text[at..];
    if rest.starts_with('<') {
        let (open, close, mark) = TAGS.into_iter().find(|(open, ..)| lower[at..].starts_with(open))?;
        let styled = with(style, mark)?;
        let start = at + open.len();
        let end = unclosed.find(open, || lower[start..].find(close).map_or(Search::Unclosed, |i| Search::Closed(start + i)))?;
        return Some((start..end, end + close.len(), styled));
    }
    let (sign, mark) = [("**", Mark::Bold), ("~~", Mark::Strike), ("*", Mark::Italic), ("_", Mark::Italic)]
        .into_iter()
        .find(|(sign, _)| rest.starts_with(sign))?;
    let styled = with(style, mark)?;
    let (inner, next) = unclosed.find(sign, || between(text, at, sign))?;
    Some((inner, next, styled))
}

/// The text between the `mark` at `at` and the one that closes it. The marks
/// touch the text they hold, and a single one is not inside a word
/// (`2*3*4`, `snake_case_name`).
fn between(text: &str, at: usize, mark: &'static str) -> Search<Marked> {
    let single = mark.len() == 1;
    let c = char::from(mark.as_bytes()[0]);
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let start = at + mark.len();
    let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
    if space(text[start..].chars().next()) || (single && word(text[..at].chars().next_back())) {
        return Search::NotAMark;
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
            return Search::Closed((start..end, end + mark.len()));
        }
        i += run;
    }
    Search::Unclosed
}

/// `words` without `form` around them, when what opens them is closed by what
/// ends them: `**a** and **b**` is two marked words.
fn unmarked<'a>(words: &'a str, (open, close): (&'static str, &'static str)) -> Option<&'a str> {
    let inner = words.strip_prefix(open)?.strip_suffix(close).filter(|inner| !inner.is_empty())?;
    if open == "*" && words.starts_with("**") && !words.starts_with("***") {
        // Its first `*` is half of a bold.
        return None;
    }
    let one = if open.starts_with('<') {
        !inner.to_ascii_lowercase().contains(close)
    } else {
        matches!(between(words, 0, open), Search::Closed((_, next)) if next == words.len())
    };
    one.then_some(inner)
}

/// Adds `text` to `out` without the marks of `mark` in it, for one around all of it.
fn without(text: &str, lower: &str, style: &Span, mark: Mark, html: bool, out: &mut String) {
    let mut unclosed = Unclosed::default();
    let (mut from, mut at) = (0, 0);
    while let Some(c) = text[at..].chars().next() {
        if !html && c == '\\' && text[at + 1..].starts_with(|c| ESCAPABLE.contains(c)) {
            at += 1 + text[at + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        let found = if html && c != '<' { None } else { marked(text, lower, at, style, &mut unclosed) };
        let Some((inner, next, styled)) = found else {
            at += c.len_utf8();
            continue;
        };
        let own = with(style, mark).is_some_and(|own| own.same_style(&styled));
        out.push_str(&text[from..if own { at } else { inner.start }]);
        without(&text[inner.clone()], &lower[inner.clone()], &styled, mark, html, out);
        if !own {
            out.push_str(&text[inner.end..next]);
        }
        (from, at) = (next, next);
    }
    out.push_str(&text[from..]);
}

/// A character a block shows (never a space): where it stands in the source, and its style.
#[derive(Clone)]
struct Glyph {
    at: usize,
    c: char,
    style: Span,
}

/// What `source` shows, block by block.
fn glyphs(source: &str) -> Vec<(Section, Vec<Glyph>)> {
    let of = |section: Section| {
        let mut out = Vec::new();
        pieces(&section.text, &mut |range, style| {
            let shown = section.text[range.clone()].char_indices().filter(|(_, c)| !c.is_whitespace());
            out.extend(shown.map(|(i, c)| Glyph { at: section.at[range.start + i], c, style: style.clone() }));
        });
        (section, out)
    };
    sections(source).into_iter().map(of).collect()
}

/// Whether `text` shows what `wanted` does, in the same styles.
fn shows(text: &str, wanted: &[(Section, Vec<Glyph>)]) -> bool {
    let same = |a: &[Glyph], b: &[Glyph]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.c == b.c && a.style.same_style(&b.style));
    if is_html(text) {
        return false;
    }
    let shown = glyphs(text);
    shown.len() == wanted.len() && shown.iter().zip(wanted).all(|((a, x), (b, y))| a.kind == b.kind && same(x, y))
}

/// `source` with the blocks that have something in `selected` marked anew, in
/// the styles of `wanted`, and what is selected then. `tags`: `<b>` rather than
/// `**`; `escape`: a `\*` for every `*` that is just text.
fn rewritten(source: &str, selected: &Range<usize>, wanted: &[(Section, Vec<Glyph>)], tags: bool, escape: bool) -> (String, Range<usize>) {
    const MARKS: [Mark; 4] = [Mark::Underline, Mark::Strike, Mark::Bold, Mark::Italic];
    let form = |mark: Mark| mark.forms(false)[if tags { mark.forms(false).len() - 1 } else { 0 }];
    let mut out = String::with_capacity(source.len() + 16);
    let mut copied = 0;
    let mut now: Option<Range<usize>> = None;
    for (section, glyphs) in wanted.iter().filter(|(_, g)| g.iter().any(|g| selected.contains(&g.at))) {
        let (Some(start), Some(end)) = (section.at.first(), section.at.last().map(|at| at + 1)) else { continue };
        out.push_str(&source[copied..*start]);
        copied = end;
        let mut open: Vec<Mark> = Vec::new();
        let (mut spaces, mut escaped, mut next) = (String::new(), false, 0);
        for (i, c) in source[*start..end].char_indices() {
            let Some(glyph) = glyphs.get(next).filter(|g| g.at == start + i) else {
                // A space, or a mark, which is left out.
                escaped = c == '\\';
                if c.is_whitespace() {
                    spaces.push(c);
                }
                continue;
            };
            let keep = open.iter().take_while(|m| glyph.style.has(**m)).count();
            open.drain(keep..).rev().for_each(|m| out.push_str(form(m).1));
            let first = next == 0 || spaces.contains('\n');
            out.push_str(&std::mem::take(&mut spaces));
            // The one that goes on for longer holds the others.
            let mut opens: Vec<(usize, Mark)> = MARKS
                .into_iter()
                .filter(|m| glyph.style.has(*m) && !open.contains(m))
                .map(|m| (glyphs[next..].iter().take_while(|g| g.style.has(m)).count(), m))
                .collect();
            opens.sort_by_key(|(runs, _)| std::cmp::Reverse(*runs));
            for (_, mark) in opens {
                out.push_str(form(mark).0);
                open.push(mark);
            }
            if std::mem::take(&mut escaped) || (escape && ("\\*_~<".contains(c) || first && "-+#\u{2022}".contains(c))) {
                out.push('\\');
            }
            if selected.contains(&glyph.at) {
                let to = out.len() + c.len_utf8();
                now = Some(now.map_or(out.len(), |r| r.start)..to);
            }
            out.push(c);
            next += 1;
        }
        open.drain(..).rev().for_each(|m| out.push_str(form(m).1));
    }
    out.push_str(&source[copied..]);
    (out, now.unwrap_or(selected.clone()))
}

/// `text` with `mark` put on `selected` (byte offsets) or, when all of it has
/// it already, taken off, and what is selected afterwards. Whatever else is
/// marked stays as it reads: the first way of writing it that does is taken.
pub fn toggle(text: &str, selected: Range<usize>, mark: Mark) -> (String, Range<usize>) {
    if mark.of_line() {
        return toggle_lines(text, selected, mark);
    }
    if selected.is_empty() || is_html(text) {
        return toggle_marks(text, selected, mark, false);
    }
    let mut wanted = glyphs(text);
    let mut chosen: Vec<&mut Glyph> = wanted.iter_mut().flat_map(|(_, g)| g).filter(|g| selected.contains(&g.at)).collect();
    if chosen.is_empty() {
        return (text.to_owned(), selected);
    }
    let on = !chosen.iter().all(|g| g.style.has(mark));
    chosen.iter_mut().for_each(|g| *g.style.style(mark) = on);
    // The marks as a person would write them, then with a tag, then all anew.
    let ways: [&dyn Fn() -> (String, Range<usize>); 5] = [
        &|| toggle_marks(text, selected.clone(), mark, false),
        &|| toggle_marks(text, selected.clone(), mark, true),
        &|| rewritten(text, &selected, &wanted, false, false),
        &|| rewritten(text, &selected, &wanted, true, false),
        &|| rewritten(text, &selected, &wanted, true, true),
    ];
    ways.iter().map(|way| way()).find(|(next, _)| shows(next, &wanted)).unwrap_or((text.to_owned(), selected.clone()))
}

/// [`toggle`] by the marks around the selection and on its lines, each of
/// which gets its own. `tag`: a tag even where a shorter mark would do.
fn toggle_marks(text: &str, mut selected: Range<usize>, mark: Mark, tag: bool) -> (String, Range<usize>) {
    let html = is_html(text);
    let forms = mark.forms(html);
    let (before, after) = (&text[..selected.start], &text[selected.end..]);
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    // Inside a word a single `*` is not read as a mark: its tag is.
    let inside = mark == Mark::Italic && (word(before.chars().next_back()) || word(after.chars().next()));
    let (open, close) = if !html && (tag || inside) { forms[forms.len() - 1] } else { forms[0] };
    if selected.is_empty() {
        // Nothing selected: the marks, with the cursor between them.
        let at = selected.start + open.len();
        return (format!("{before}{open}{close}{after}"), at..at);
    }
    // The marks may be right outside what is selected.
    let half = |open: &str| open == "*" && before.ends_with("**") && !before.ends_with("***");
    let outside = |(open, close): &(&str, &str)| before.ends_with(open) && after.starts_with(close) && !half(open);
    if let Some(&(open, close)) = forms.iter().find(|form| outside(form)) {
        let around = selected.start - open.len()..selected.end + close.len();
        if unmarked(&text[around.clone()], (open, close)).is_some() {
            let next = format!("{}{}{}", &text[..around.start], &text[selected.clone()], &text[around.end..]);
            return (next, around.start..around.start + selected.len());
        }
        // Of two marked runs: both are in what is marked now.
        selected = around;
    }
    let (before, after) = (&text[..selected.start], &text[selected.end..]);
    // A line in its parts: the spaces and the mark of the line before its
    // words, the words, and the spaces after them.
    let parts = |line: &str| {
        let words = line.trim_start();
        let words = if html { words } else { heading(words).or_else(|| list_item(words)).unwrap_or(words) }.trim_start();
        let start = line.len() - words.len();
        (start, start + words.trim_end().len())
    };
    let lines: Vec<&str> = text[selected.clone()].split('\n').collect();
    let off = |line: &str| {
        let (start, end) = parts(line);
        let inner = forms.iter().find_map(|form| unmarked(&line[start..end], *form))?;
        Some(format!("{}{inner}{}", &line[..start], &line[end..]))
    };
    let filled = |line: &str| {
        let (start, end) = parts(line);
        start < end
    };
    let all = lines.iter().any(|l| filled(l)) && lines.iter().filter(|l| filled(l)).all(|l| off(l).is_some());
    let changed: Vec<String> = lines
        .iter()
        .map(|line| match (filled(line), off(line)) {
            (true, Some(plain)) if all => plain,
            (true, None) => {
                let (start, end) = parts(line);
                let (words, mut inner) = (&line[start..end], String::new());
                without(words, &words.to_ascii_lowercase(), &Span::default(), mark, html, &mut inner);
                format!("{}{open}{inner}{close}{}", &line[..start], &line[end..])
            }
            _ => (*line).to_owned(),
        })
        .collect();
    let changed = changed.join("\n");
    (format!("{before}{changed}{after}"), selected.start..selected.start + changed.len())
}

/// [`toggle`] of a mark of whole lines: a heading, a list.
fn toggle_lines(text: &str, selected: Range<usize>, mark: Mark) -> (String, Range<usize>) {
    let html = is_html(text);
    let (open, close) = mark.forms(html)[0];
    let start = text[..selected.start].rfind('\n').map_or(0, |i| i + 1);
    // What ends with the line break does not have the line after it.
    let last = selected.end - usize::from(!selected.is_empty() && text[..selected.end].ends_with('\n'));
    let end = text[last..].find('\n').map_or(text.len(), |i| last + i);
    let lines: Vec<&str> = text[start..end].split('\n').collect();
    let off = |line: &str| {
        let line = line.trim();
        match (html, mark) {
            (true, _) => unmarked(line, (open, close)),
            (false, Mark::Heading) => heading(line),
            (false, _) => list_item(line),
        }
        .map(str::to_owned)
    };
    // The mark also goes on an empty line, to type after it.
    let blank = lines.iter().all(|l| l.trim().is_empty());
    let all = !blank && lines.iter().filter(|l| !l.trim().is_empty()).all(|l| off(l).is_some());
    let changed: Vec<String> = lines
        .iter()
        .map(|line| match off(line) {
            _ if line.trim().is_empty() && !blank => (*line).to_owned(),
            Some(plain) if all => plain,
            Some(_) => (*line).to_owned(),
            None => {
                let words = line.trim();
                // A line is one thing: a heading, or an item of a list.
                let words = if html { words } else { heading(words).or_else(|| list_item(words)).unwrap_or(words) };
                format!("{open}{words}{close}")
            }
        })
        .collect();
    let changed = changed.join("\n");
    let next = format!("{}{changed}{}", &text[..start], &text[end..]);
    let end = start + changed.len();
    let caret = end - if blank { close.len() } else { 0 };
    (next, if selected.is_empty() { caret..caret } else { start..end })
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
    fn blocks_written_out_read_back_the_same() {
        for text in [
            "# Story\n\nOne **bold *both* bold** and <u>under</u>\nnext line\n\n- a\n- ~~b~~ *c*\n\nEnd",
            "in<b>side</b>r and ***all*** **<u>x</u>**",
            r"\*not italic\* **\*\*2** and \# no",
        ] {
            let blocks = parse(text).unwrap();
            let written = to_text(&blocks);
            let read = parse(&written).unwrap();
            // Only a space between two styles may change its own.
            assert_eq!((plain(&read), to_text(&read)), (plain(&blocks), written));
        }
        assert_eq!(to_text(&parse("A **bold** word").unwrap()), "A **bold** word");
    }

    #[test]
    fn a_text_full_of_marks_is_read_in_a_moment() {
        // Long enough for a cubic reader to take minutes in a test build.
        let (stars, many) = ("*".repeat(4_000), 1_500);
        let started = std::time::Instant::now();
        for text in [
            format!("{stars}a{stars}"),
            format!("{stars}a** b **c{stars}"),
            "*x ".repeat(many),
            "**x ".repeat(many),
            "_x ~~y ".repeat(many),
            "<b>".repeat(many),
            "<u><i>".repeat(many),
            "<".repeat(many),
            "<p ".repeat(many),
            "<p a=\"".repeat(many),
            "<p a=".repeat(many),
            "<img alt=\"It's\" src='cover.jpg\">".repeat(many),
            "\\*".repeat(many),
            "*a* **b** ".repeat(many),
        ] {
            let _ = (parse(&text), is_html(&text), crate::text::to_plain_paragraphs(&text));
            let _ = (toggle(&text, 0..text.len(), Mark::Bold), toggle(&text, 0..text.len(), Mark::Italic));
            let middle = text.len() / 2 - 4..text.len() / 2 + 5;
            let _ = (toggle(&text, middle.clone(), Mark::Bold), toggle(&text, middle, Mark::Italic));
        }
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        assert_eq!(shown("****a****"), "[p <b>**a**</b>]");
    }

    #[test]
    fn html_is_told_from_our_tags() {
        assert!(is_html("<p>Hi</p>") && is_html("One<br>Two") && is_html("a <a href=\"x\">b</a>") && is_html("<BR/>"));
        assert!(
            is_html(r#"<img src="x.jpg" alt="I <3 > Games">"#)
                && is_html("<a href = 'a<b'>b</a>")
                && is_html("<img\r\n src=\"x\" alt=\"I <3\">")
                && !is_html("<p a=\"b <p")
        );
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
        let (s, r) = toggle("Hero", 1..3, Mark::Italic);
        assert_eq!((s.as_str(), shown(&s).as_str()), ("H<i>er</i>o", "[p H<i>er</i>o]"), "inside a word only the tag is read");
        assert_eq!(toggle(&s, r, Mark::Italic).0, "Hero");
    }

    #[test]
    fn a_button_works_line_by_line() {
        let (s, r) = toggle("- one\n\ntwo", 0..10, Mark::Bold);
        assert_eq!((s.as_str(), r.clone()), ("- **one**\n\n**two**", 0..18));
        assert_eq!(toggle(&s, r, Mark::Bold).0, "- one\n\ntwo");
        let (s, r) = toggle("one\ntwo\nthree", 1..5, Mark::List);
        assert_eq!((s.as_str(), r.clone()), ("- one\n- two\nthree", 0..11));
        assert_eq!(toggle(&s, r, Mark::List).0, "one\ntwo\nthree");
        assert_eq!(toggle("- one", 3..3, Mark::Heading), ("# one".into(), 5..5), "a line is one thing");
        assert_eq!(toggle("a\n", 2..2, Mark::List), ("a\n- ".into(), 4..4));
        assert_eq!(toggle("## one", 0..6, Mark::Heading).0, "one");
        assert_eq!(toggle("one\ntwo", 0..4, Mark::List).0, "- one\ntwo", "the line break is not of the next line");
    }

    #[test]
    fn a_button_joins_the_marked_words_of_a_selection() {
        let t = "**one** and **two**";
        let (s, r) = toggle(t, 0..t.len(), Mark::Bold);
        assert_eq!(s, "**one and two**");
        assert_eq!(toggle(&s, r, Mark::Bold).0, "one and two");
        assert_eq!(toggle("a *b* <b>c</b> d", 0..16, Mark::Bold).0, "**a *b* c d**");
        assert_eq!(toggle("*a* and *b*", 0..11, Mark::Italic).0, "*a and b*");
        let html = "<p><b>a</b> and <b>b</b></p>";
        assert_eq!(toggle(html, 3..24, Mark::Bold).0, "<p><b>a and b</b></p>");
    }

    #[test]
    fn a_button_leaves_every_other_mark_as_it_reads() {
        let on = |t: &str, r, mark| {
            let (s, r) = toggle(t, r, mark);
            (shown(&s), toggle(&s, r, mark).0, s)
        };
        let (read, back, s) = on("**one** and *two*", 0..17, Mark::Italic);
        assert_eq!((read.as_str(), s.as_str()), ("[p <b><i>one</i></b><i> and two</i>]", "<i>**one** and two</i>"));
        assert_eq!(back, "**one** and two");
        let t = "**one** and **two**";
        assert_eq!(toggle(t, 2..17, Mark::Bold).0, "**one and two**", "from inside one run to inside another");
        assert_eq!(toggle("**one two**", 2..5, Mark::Bold).0, "one **two**", "a part of what is marked");
        assert_eq!(toggle("**one two three**", 6..9, Mark::Bold).0, "**one** two **three**");
        assert_eq!(on("*one two*", 1..4, Mark::Bold).0, "[p <b><i>one</i></b><i> two</i>]");
        assert_eq!(toggle("**a** b", 0..3, Mark::Bold), ("a b".into(), 0..1), "a selection that cuts a mark");
        assert_eq!(toggle("**a\nb** c", 2..3, Mark::Bold).0, "a\n**b** c", "marks over two lines");
        assert_eq!(toggle(r"**\*a b**", 2..5, Mark::Bold).0, r"\*a **b**");
        assert_eq!(toggle("**a**", 0..2, Mark::Italic), ("**a**".into(), 0..2), "only marks selected");
    }

    #[test]
    fn a_button_never_makes_a_text_html_or_a_list() {
        let t = "Rank <A unlocks **one** and *two*";
        let (s, _) = toggle(t, 16..33, Mark::Italic);
        assert_eq!(s, "Rank <A unlocks <i>**one** and two</i>");
        assert!(!is_html(&s) && !is_html(r"\<p> and so on") && is_html("a < b<br>c"));
        assert_eq!(toggle("<p <b>x</b> >", 6..7, Mark::Bold).0, r"\<p x >");
        assert_eq!(toggle("**- New Game**", 0..14, Mark::Bold).0, r"\- New Game");
        assert_eq!(toggle("**• New Game**", 0..16, Mark::Bold).0, r"\• New Game");
        assert_eq!(shown(r"\• New Game"), "[p • New Game]");
        let t = "C:\\Games\\Steam\n\nNotes\n<u></u>\n\nMore";
        assert_eq!(toggle(t, 3..8, Mark::Bold).0, t.replacen("\\Games\\", "\\\\<b>Games</b>\\\\", 1), "the other blocks stay");
        assert!(shows(&toggle("C:\\Games\n\n<u></u>", 3..8, Mark::Bold).0, &glyphs("C:\\\\**Games**\n\n<u></u>")));
        assert_eq!(toggle("a\n**# b**", 4..7, Mark::Bold).0, "a\n\\# b");
    }

    /// Every selection of these texts, with every mark, there and back.
    #[test]
    fn a_button_never_changes_the_words() {
        for t in [
            "**a** *b c* d",
            "***a** b* ~~c~~",
            "a*b* _c_ **d",
            "# *a* b\n- **c d**\n\ne **f\ng**",
            r"\*a <b>b</b> <u>c *d*</u>",
            "é **ü ñ**ç",
            "**- a** <A *b*\n**# c**",
        ] {
            let read = |t: &str| glyphs(t).into_iter().flat_map(|(_, g)| g).collect::<Vec<_>>();
            let words = |t: &str| read(t).iter().map(|g| g.c).collect::<String>();
            let edges: Vec<usize> = t.char_indices().map(|(i, _)| i).chain([t.len()]).collect();
            for (n, &from) in edges.iter().enumerate() {
                for &to in &edges[n + 1..] {
                    for mark in [Mark::Bold, Mark::Italic, Mark::Underline, Mark::Strike] {
                        let chosen: Vec<bool> = read(t).iter().map(|g| (from..to).contains(&g.at)).collect();
                        let had = read(t).iter().zip(&chosen).all(|(g, c)| !c || g.style.has(mark));
                        let (s, r) = toggle(t, from..to, mark);
                        assert!(!is_html(&s));
                        assert_eq!(words(&s), words(t), "{t:?} {from}..{to} {mark:?} -> {s:?}");
                        assert!(s.get(r).is_some());
                        for ((g, c), old) in read(&s).iter().zip(&chosen).zip(read(t)) {
                            let wanted = if *c { !had } else { old.style.has(mark) };
                            assert_eq!(g.style.has(mark), wanted, "{t:?} {from}..{to} {mark:?} -> {s:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_button_writes_tags_in_a_text_pasted_as_html() {
        let t = "<p>Hero</p>";
        let (s, r) = toggle(t, 3..7, Mark::Bold);
        assert_eq!((s.as_str(), &s[r.clone()]), ("<p><b>Hero</b></p>", "<b>Hero</b>"));
        assert_eq!(toggle(&s, r, Mark::Bold).0, t);
        assert_eq!(toggle("<p><em>Hero</em></p>", 7..11, Mark::Italic).0, t);
        let (s, r) = toggle(t, 4..5, Mark::Heading);
        assert_eq!(s, "<h3><p>Hero</p></h3>");
        assert_eq!(toggle(&s, r, Mark::Heading).0, t);
    }
}
