use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_images::ImageRef;

use super::kind::icon_of;
use super::{BrowseExtensions, Load, WhatsNewDialog};
use crate::icons::Icon;
use crate::services::update::changelog::{Changelog, Item, Section};
use crate::theme;
use crate::ui::controls::{button_sm, card, card_box, ButtonKind};
use crate::ui::heading::{empty_state, mark_box};
use crate::ui::icon;

/// Narrower than this, the highlights are one column.
const TWO_COLUMNS: f32 = 500.;
const COLUMN_GAP: f32 = 26.;
/// The height of the cover's picture for its width: most of a 16:9 screenshot, with room left for the words under it.
const COVER_SHAPE: f32 = 0.5;

/// The lists that start folded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Fold {
    Improvements,
    Fixes,
    More,
}

impl Fold {
    fn look(self) -> (&'static str, Icon, &'static str) {
        match self {
            Fold::Improvements => ("whatsnew-improvements", Icon::Tune, tr!("Improvements")),
            Fold::Fixes => ("whatsnew-fixes", Icon::Build, tr!("Fixes")),
            Fold::More => ("whatsnew-more", Icon::MoreHoriz, tr!("More")),
        }
    }
}

fn title(text: impl Into<SharedString>, size: f32) -> Div {
    div()
        .font_family(theme::font_heading())
        .text_size(px(size))
        .line_height(px(size * 1.3))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_primary())
        .child(text.into())
}

fn text(content: impl Into<SharedString>) -> Div {
    text_box().child(content.into())
}

fn text_box() -> Div {
    div().text_size(px(13.)).line_height(px(19.)).text_color(theme::text_muted())
}

fn paragraphs(lines: &[String]) -> Div {
    div().flex().flex_col().gap(px(8.)).children(lines.iter().map(|l| text(l.clone())))
}

/// An accent tile with the icon of a highlight.
fn tile(ic: Icon, size: f32) -> Div {
    div().flex().flex_none().items_center().justify_center().size(px(size)).rounded(px(size * 0.29)).bg(theme::accent_tint()).child(icon(
        ic,
        px(size * 0.53),
        theme::accent(),
    ))
}

fn bullets(items: &[Item]) -> Div {
    div().flex().flex_col().gap(px(8.)).children(items.iter().map(|i| {
        let line = if i.title.is_empty() {
            text(i.text.clone())
        } else {
            let bold = HighlightStyle { font_weight: Some(theme::W_BOLD), color: Some(theme::text_primary().into()), ..Default::default() };
            // A list of its own starts under the title.
            let line = format!("{}:{}{}", i.title, if i.text.starts_with('\u{2022}') { '\n' } else { ' ' }, i.text);
            text_box().child(StyledText::new(line).with_highlights([(0..i.title.len() + 1, bold)]))
        };
        div()
            .flex()
            .gap(px(10.))
            .child(div().flex_none().mt(px(8.)).size(px(4.)).rounded_full().bg(theme::text_dim()))
            .child(line.flex_1().min_w_0())
    }))
}

impl WhatsNewDialog {
    /// The notes of the version picked, in `w` px.
    pub(super) fn body(&self, w: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(shown) = &self.shown else {
            return match self.load {
                Load::Reading => empty_state(Icon::AutoAwesome, "", tr!("Loading\u{2026}")).into_any_element(),
                Load::Done => empty_state(Icon::AutoAwesome, "", tr!("This release has no notes.")).into_any_element(),
                Load::Failed => {
                    let retry = cx.listener(|this, _, _, cx| this.retry(cx));
                    empty_state(Icon::WifiOff, "", tr!("The release notes could not be loaded. Check your connection and try again."))
                        .child(button_sm("whatsnew-retry-all", ButtonKind::Glass, tr!("Try again")).mt(px(8.)).on_click(retry))
                        .into_any_element()
                }
            };
        };
        let log = &shown.log;
        if log.is_empty() {
            return empty_state(Icon::AutoAwesome, "", tr!("This release has no notes.")).into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .when(!log.headline.is_empty() || !log.intro.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .when(!log.headline.is_empty(), |d| d.child(title(log.headline.clone(), 21.)))
                        .child(paragraphs(&log.intro)),
                )
            })
            .when(!log.highlights.is_empty(), |d| d.child(self.highlights(log, w, cx)))
            .children(self.extensions(log, cx))
            .children(self.folds(log, cx))
            .when(!log.thanks.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .px(px(4.))
                        .child(div().mt(px(1.)).child(icon(Icon::Favorite, px(16.), theme::accent())))
                        .child(paragraphs(&log.thanks).flex_1().min_w_0()),
                )
            })
            .into_any_element()
    }

    fn highlights(&self, log: &Changelog, w: f32, cx: &mut Context<Self>) -> Div {
        let col = div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .when(!log.highlights_title.is_empty(), |d| d.child(title(log.highlights_title.clone(), 15.)));
        if !log.named() {
            return col.child(bullets(&log.highlights));
        }
        let cover = log.cover();
        let two = w >= TWO_COLUMNS;
        let cell = if two { ((w - COLUMN_GAP) / 2.).floor() } else { w };
        let others = log.highlights.iter().enumerate().filter(|(i, _)| Some(*i) != cover).map(|(_, i)| {
            let name = (!i.title.is_empty()).then(|| {
                div()
                    .text_size(px(14.))
                    .line_height(px(19.))
                    .font_weight(theme::W_BOLD)
                    .text_color(theme::text_primary())
                    .child(i.title.clone())
            });
            div()
                .flex()
                .w(px(cell))
                .gap(px(12.))
                .child(tile(icon_of(i), 34.))
                .child(div().flex().flex_col().flex_1().min_w_0().gap(px(1.)).children(name).child(text(i.text.clone())))
        });
        col.children(cover.map(|i| self.cover(&log.highlights[i], w, cx)))
            .child(div().flex().flex_wrap().gap_x(px(COLUMN_GAP)).gap_y(px(18.)).children(others))
    }

    /// The highlight that opens the notes: its picture over it, or its icon beside it while there is none to show.
    fn cover(&self, item: &Item, w: f32, cx: &mut Context<Self>) -> Div {
        let words = |size: f32| {
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .min_w_0()
                .child(title(item.title.clone(), size))
                .child(text(item.text.clone()).text_size(px(14.)).line_height(px(21.)))
        };
        let shot = item.image.as_ref().filter(|_| self.online).and_then(|url| {
            // A few sizes only, so that resizing the window does not make a texture for each pixel.
            let tw = (w / 80.).ceil() * 80.;
            let th = tw * COVER_SHAPE;
            self.images.update(cx, |images, _| {
                let src = images.get(url, vec![ImageRef::Url(url.clone())], tw, th);
                (src.is_some() || !images.failed(url, tw, th)).then_some(src)
            })
        });
        match shot {
            Some(src) => div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    div()
                        .w_full()
                        .h(px(w * COVER_SHAPE))
                        .rounded(px(theme::r_card()))
                        .bg(theme::recess_a(0.28))
                        .border_1()
                        .border_color(theme::card_border())
                        .children(src.map(|src| img(src).size_full().rounded(px(theme::r_card())).object_fit(ObjectFit::Cover))),
                )
                .child(words(21.)),
            None => div()
                .flex()
                .gap(px(16.))
                .p(px(20.))
                .rounded(px(theme::r_card()))
                .bg(theme::accent_wash())
                .border_1()
                .border_color(theme::accent_wash_border())
                .child(tile(icon_of(item), 46.))
                .child(words(19.).flex_1()),
        }
    }

    fn extensions(&self, log: &Changelog, cx: &mut Context<Self>) -> Vec<Div> {
        let parts = [(tr!("New official extensions"), &log.official), (tr!("New community extensions"), &log.community)];
        let mut out = Vec::new();
        for (name, items) in parts.into_iter().filter(|(_, items)| !items.is_empty()) {
            // One button serves both lists.
            let browse = out.is_empty().then(|| {
                button_sm("whatsnew-extensions", ButtonKind::Glass, tr!("Browse extensions"))
                    .flex_none()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(BrowseExtensions)))
            });
            let rows = items.iter().map(|item| {
                let author = (!item.author.is_empty()).then(|| {
                    div()
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .text_color(theme::text_dim())
                        .child(tr!("by {author}", author = item.author))
                });
                let name = (!item.title.is_empty()).then(|| {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(7.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(19.))
                                .font_weight(theme::W_BOLD)
                                .text_color(theme::text_primary())
                                .child(item.title.clone()),
                        )
                        .children(author)
                });
                div()
                    .flex()
                    .gap(px(12.))
                    .py(px(12.))
                    .child(mark_box(Icon::Extension, theme::accent()))
                    .child(div().flex().flex_col().flex_1().min_w_0().gap(px(1.)).children(name).child(text(item.text.clone())))
                    .into_any_element()
            });
            out.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_h(px(theme::BUTTON_H_SM))
                            .px(px(4.))
                            .child(title(name, 15.).flex_1().min_w_0())
                            .children(browse),
                    )
                    .child(card(rows)),
            );
        }
        out
    }

    fn folds(&self, log: &Changelog, cx: &mut Context<Self>) -> Option<Div> {
        let more: usize = log.more.iter().map(|s| s.items.len().max(1)).sum();
        let all = [(Fold::Improvements, log.improvements.len()), (Fold::Fixes, log.fixes.len()), (Fold::More, more)];
        let mut there: Vec<_> = all.into_iter().filter(|(_, n)| *n > 0).collect();
        if there.is_empty() {
            return None;
        }
        // With nothing above them, they are what the release is about: open, with the rest still folded.
        let mut lead = Vec::new();
        if log.only_folds() {
            lead = there.iter().map(|(f, _)| *f).filter(|f| *f != Fold::More).collect();
            if lead.is_empty() {
                lead.push(Fold::More);
            }
            there.retain(|(f, _)| !lead.contains(f));
        }
        let content = |f: Fold| match f {
            Fold::Improvements => bullets(&log.improvements),
            Fold::Fixes => bullets(&log.fixes),
            Fold::More => div().flex().flex_col().gap(px(16.)).children(log.more.iter().map(|s: &Section| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(theme::W_BOLD)
                            .text_color(theme::text_primary())
                            .child(s.title.clone()),
                    )
                    .when(!s.text.is_empty(), |d| d.child(paragraphs(&s.text)))
                    .when(!s.items.is_empty(), |d| d.child(bullets(&s.items)))
            })),
        };
        let lead =
            lead.into_iter().map(|f| div().flex().flex_col().gap(px(10.)).pb(px(12.)).child(title(f.look().2, 15.)).child(content(f)));
        let folds = there.into_iter().map(|(f, n)| {
            let (id, ic, name) = f.look();
            let open = self.open.contains(&f);
            card_box()
                .p_0()
                .child(
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .px(px(16.))
                        .py(px(12.))
                        .rounded(px(theme::r_card()))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::ink_a(0.04)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.open.remove(&f) {
                                this.open.insert(f);
                            }
                            cx.notify();
                        }))
                        .child(icon(ic, px(17.), theme::accent()))
                        .child(title(name, 14.))
                        .child(div().flex_1().text_size(px(13.)).text_color(theme::text_dim()).child(n.to_string()))
                        .child(icon(if open { Icon::ExpandLess } else { Icon::ExpandMore }, px(20.), theme::text_muted())),
                )
                .when(open, |d| d.child(content(f).px(px(16.)).pt(px(2.)).pb(px(16.))))
        });
        Some(div().flex().flex_col().gap(px(8.)).children(lead).children(folds))
    }
}
