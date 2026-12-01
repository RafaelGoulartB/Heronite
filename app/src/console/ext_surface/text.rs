//! Text for the console's HUI rows: markdown (`Rich`, and the text of
//! `Text` and `Section`) as captions and wrapped lines, and the bars and
//! sparklines of charts. Pure functions.

use crate::console::list::Row;

/// Characters a line holds before it wraps.
const WRAP: usize = 78;
/// Most lines a block of text may take.
const MAX_LINES: usize = 60;

/// `text` without the markdown marks a console row cannot draw: emphasis,
/// code ticks and the address of a link (its words stay).
pub(super) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '[' {
            if let Some((label, after)) = link(rest) {
                out.push_str(&plain(label));
                rest = after;
                continue;
            }
        }
        let alone = out.chars().last().is_none_or(char::is_whitespace) && rest.chars().nth(1).is_none_or(char::is_whitespace);
        if matches!(c, '*' | '`') && !alone {
            rest = &rest[c.len_utf8()..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// `[label](address)` at the start of `s`: the label and what follows it.
fn link(s: &str) -> Option<(&str, &str)> {
    let close = s.find("](")?;
    let end = s[close..].find(')')? + close;
    Some((&s[1..close], &s[end + 1..]))
}

/// `text` broken at spaces into lines of at most `width` characters.
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Markdown as rows: headings as captions, bullets and paragraphs as wrapped
/// lines (`id` makes their ids).
pub(super) fn markdown_rows(id: &str, markdown: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut n = 0;
    for raw in markdown.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("```") {
            continue;
        }
        if let Some(h) = line.strip_prefix('#') {
            let mut head = Row::header(plain(h.trim_start_matches('#').trim()));
            head.id = format!("{id}:{n}").into();
            n += 1;
            rows.push(head);
            continue;
        }
        let (bullet, body) = match line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        for (i, l) in wrap(&plain(body), WRAP).into_iter().enumerate() {
            let text = if bullet && i == 0 {
                format!("\u{2022} {l}")
            } else if bullet {
                format!("  {l}")
            } else {
                l
            };
            rows.push(Row::info(format!("{id}:{n}"), text, ""));
            n += 1;
        }
        if rows.len() >= MAX_LINES {
            break;
        }
    }
    rows
}

/// A bar of `width` cells for `value` out of `top`.
pub(super) fn bars(value: f64, top: f64, width: usize) -> String {
    let share = if top > 0. { (value / top).clamp(0., 1.) } else { 0. };
    let cells = (share * width as f64).round() as usize;
    let mut s = "\u{2588}".repeat(cells);
    if cells == 0 && value > 0. {
        s.push('\u{258f}');
    }
    s
}

/// One block character per value, tall as the value is among them.
pub(super) fn sparkline(values: &[f64]) -> String {
    const BLOCKS: [char; 8] = ['\u{2581}', '\u{2582}', '\u{2583}', '\u{2584}', '\u{2585}', '\u{2586}', '\u{2587}', '\u{2588}'];
    let (lo, hi) = values.iter().fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    // Long series show their last points.
    let skip = values.len().saturating_sub(40);
    values.iter().skip(skip).map(|v| if hi > lo { BLOCKS[(((v - lo) / (hi - lo)) * 7.).round() as usize] } else { BLOCKS[3] }).collect()
}

/// A chart value as text: whole numbers plain, others to two decimals.
pub(super) fn num_text(v: f64) -> String {
    if v.fract() == 0. && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v:.2}").trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{bars, markdown_rows, num_text, plain, sparkline, wrap};
    use crate::console::list::Value;

    #[test]
    fn marks_go_and_link_words_stay() {
        assert_eq!(plain("**bold** and `code` with [a link](https://x.y) snake_case"), "bold and code with a link snake_case");
        assert_eq!(plain("2 * 3 = 6"), "2 * 3 = 6");
    }

    #[test]
    fn long_text_wraps_at_spaces() {
        let lines = wrap("one two three four five six", 12);
        assert_eq!(lines, ["one two", "three four", "five six"]);
    }

    #[test]
    fn markdown_has_headings_bullets_and_paragraphs() {
        let rows = markdown_rows("r", "# Title\n\nfirst line\n\n- item **one**\n- item two");
        let shown: Vec<_> = rows.iter().map(|r| (r.value == Value::Header, r.label.to_string())).collect();
        assert_eq!(
            shown,
            [
                (true, "Title".into()),
                (false, "first line".into()),
                (false, "\u{2022} item one".into()),
                (false, "\u{2022} item two".into())
            ]
        );
        let ids: std::collections::HashSet<_> = rows.iter().map(|r| r.id.clone()).collect();
        assert_eq!(ids.len(), rows.len());
    }

    #[test]
    fn bars_and_sparklines_follow_the_values() {
        assert_eq!(bars(5., 10., 10).chars().count(), 5);
        assert_eq!(bars(0., 10., 10), "");
        assert_eq!(sparkline(&[0., 1.]), "\u{2581}\u{2588}");
        assert_eq!(num_text(3.0), "3");
        assert_eq!(num_text(2.5), "2.5");
    }
}
