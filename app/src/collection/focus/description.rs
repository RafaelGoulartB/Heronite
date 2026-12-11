//! The overview text: HTML blocks as styled text and sized images.

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::theme;

/// Line height of the overview's text (15.2 px type at 1.65).
pub(super) const LINE_H: f32 = 15.2 * 1.65;

/// About how wide `text` is on one line: the usual advance of the body font,
/// wide characters (CJK) about twice as wide.
fn advance(text: &str) -> f32 {
    text.chars().map(|c| if u32::from(c) >= 0x2E80 { 15.2 } else { 7.6 }).sum()
}

/// About how many lines a line of `advance` px wraps to in a `width` wide column.
fn wrapped_lines(advance: f32, width: f32) -> f32 {
    (advance / width.max(1.)).ceil().max(1.)
}

/// About how tall the plain overview `text` is in a `column` wide text (each
/// of its lines wraps on its own).
pub(super) fn estimated_text_height(text: &str, column: f32) -> f32 {
    text.split('\n').map(|line| wrapped_lines(advance(line), column)).sum::<f32>() * LINE_H
}

/// About how tall [`render_html`] lays out the text of `blocks` in a `column`
/// wide text, with the blocks' margins (pictures are left out: they never
/// make a text long, and a page of pictures alone is never cut).
pub(super) fn estimated_html_height(blocks: &[crate::collection::html::Block], column: f32) -> f32 {
    blocks.iter().filter(|b| !matches!(b, crate::collection::html::Block::Image { .. })).map(|b| block_size(b, column).0).sum()
}

/// About how tall `block` is, and the part of it that is not its lines
/// (margins, or all of a picture).
fn block_size(block: &crate::collection::html::Block, column: f32) -> (f32, f32) {
    use crate::collection::html::{Block, Span};
    let width = |spans: &[Span]| spans.iter().map(|s| advance(&s.text)).sum::<f32>();
    let (lines, rest) = match block {
        Block::Heading(spans) => (wrapped_lines(width(spans), column), 25.6),
        Block::Para(spans) => (wrapped_lines(width(spans), column), 12.),
        Block::ListItem(spans) => (wrapped_lines(width(spans), column - 22.), 4.),
        Block::Image { width, height, .. } => (0., 31.2 + html_image_size(*width, *height, column).1),
    };
    (lines * LINE_H + rest, rest)
}

/// Display size of a description image: its HTML size, shrunk to the column.
pub fn html_image_size(w: u32, h: u32, column: f32) -> (f32, f32) {
    let (w, h) = if w == 0 || h == 0 { (column, column * 9. / 16.) } else { (w as f32, h as f32) };
    let scale = (column / w).min(1.);
    (w * scale, h * scale)
}

/// `max_h`: show only about that much text: the text blocks that fit, then
/// the first lines of the next one, cut with "…". Pictures wait for the whole
/// text (a page that opens with a banner still shows its words).
pub(super) fn render_html(
    blocks: &[crate::collection::html::Block],
    images: &dyn Fn(&str) -> Option<ImageSource>,
    column: f32,
    max_h: Option<f32>,
) -> Div {
    use crate::collection::html::{Block, Span};
    let text_of = |spans: &[Span]| -> StyledText {
        let mut text = String::new();
        let mut highlights = Vec::new();
        for s in spans {
            let start = text.len();
            text.push_str(&s.text);
            if s.bold || s.italic {
                highlights.push((
                    start..text.len(),
                    HighlightStyle {
                        font_weight: s.bold.then_some(theme::W_BOLD),
                        font_style: s.italic.then_some(FontStyle::Italic),
                        ..Default::default()
                    },
                ));
            }
        }
        StyledText::new(text).with_highlights(highlights)
    };
    let mut out = div().flex().flex_col().text_size(px(15.2)).line_height(px(LINE_H)).text_color(theme::ink_a(0.92));
    let (whole, partial) = max_h.map_or((blocks.len(), None), |h| fit(blocks, column, h));
    let shown = blocks.iter().enumerate().take(whole + usize::from(partial.is_some()));
    for (n, (i, b)) in shown.filter(|(_, b)| max_h.is_none() || !matches!(b, Block::Image { .. })).enumerate() {
        let clamp = partial.filter(|_| i == whole);
        let cut = |d: Div| match clamp {
            Some(lines) => d.line_clamp(lines).text_ellipsis(),
            None => d,
        };
        out = out.child(match b {
            Block::Heading(spans) => div()
                .when(n > 0, |d| d.mt(px(18.4)))
                .mb(px(7.2))
                .font_family(theme::font_heading())
                .text_size(px(16.32))
                .font_weight(theme::W_BOLD)
                .text_color(theme::text_bright())
                .map(cut)
                .child(text_of(spans))
                .into_any_element(),
            Block::Para(spans) => div().mb(px(12.)).map(cut).child(text_of(spans)).into_any_element(),
            Block::ListItem(spans) => div()
                .flex()
                .gap(px(8.))
                .pl(px(6.))
                .mb(px(4.))
                .child(div().flex_none().child("•"))
                .child(div().flex_1().min_w_0().map(cut).child(text_of(spans)))
                .into_any_element(),
            Block::Image { url, width, height } => {
                let (w, h) = html_image_size(*width, *height, column);
                div()
                    .mt(px(13.6))
                    .mb(px(17.6))
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .children(images(url).map(|src| img(src).size_full().rounded(px(6.)).object_fit(ObjectFit::Cover)))
                    .into_any_element()
            }
        });
    }
    out
}

/// What of `blocks` fits about `max_h` of text (pictures are left out): how
/// many blocks whole, then the lines shown of the next one.
fn fit(blocks: &[crate::collection::html::Block], column: f32, max_h: f32) -> (usize, Option<usize>) {
    let mut left = max_h;
    for (i, b) in blocks.iter().enumerate() {
        if matches!(b, crate::collection::html::Block::Image { .. }) {
            continue;
        }
        let (height, rest) = block_size(b, column);
        if height <= left {
            left -= height;
            continue;
        }
        let lines = ((left - rest) / LINE_H).floor();
        return (i, (lines >= 1.).then_some(lines as usize));
    }
    (blocks.len(), None)
}

#[cfg(test)]
mod tests {
    use super::{estimated_html_height, estimated_text_height, fit, LINE_H};
    use crate::collection::html::{Block, Span};

    fn para(text: &str) -> Block {
        Block::Para(vec![Span { text: text.into(), bold: false, italic: false }])
    }

    #[test]
    fn the_overview_height_is_estimated_from_its_lines_and_pictures() {
        // 100 Latin characters fill two lines of 400 px; CJK ones are twice as wide.
        assert_eq!(estimated_text_height(&"a".repeat(100), 400.), 2. * LINE_H);
        assert_eq!(estimated_text_height(&"字".repeat(100), 400.), 4. * LINE_H);
        assert_eq!(estimated_text_height("", 400.), LINE_H);
        assert_eq!(estimated_text_height("a\nb\n\nc", 400.), 4. * LINE_H, "each line break starts a line");
        // Only the text counts: a page of pictures alone is never cut.
        let picture = Block::Image { url: "u".into(), width: 800, height: 450 };
        let blocks = [para(&"a".repeat(100)), picture.clone()];
        assert!((estimated_html_height(&blocks, 400.) - (12. + 2. * LINE_H)).abs() < 0.01);
        assert_eq!(estimated_html_height(&[picture.clone(), picture], 400.), 0.);
    }

    #[test]
    fn a_cut_overview_shows_the_blocks_that_fit_then_whole_lines() {
        let blocks = [para(&"a".repeat(100)), para(&"b".repeat(500)), para("c")];
        // The first (2 lines + 12) fits 200 px; 8 more lines would not, 5 do.
        assert_eq!(fit(&blocks, 400., 200.), (1, Some(5)));
        assert_eq!(fit(&blocks, 400., 10_000.), (3, None), "everything fits");
        // Pictures are left out of the cut text: a page that opens with a
        // banner (no size: a 16:9 box of the column) still shows its words.
        let banner = Block::Image { url: "u".into(), width: 0, height: 0 };
        let picture = [banner.clone(), para(&"a".repeat(100)), banner, para(&"b".repeat(500))];
        assert_eq!(fit(&picture, 400., 200.), (3, Some(5)));
        // Less than a line left ends it.
        assert_eq!(fit(&blocks, 400., 70.), (1, None));
    }
}
