use std::collections::HashMap;
use std::sync::{Arc, Weak};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::status::display_status;
use heronite_data::table::{Column, TableGame};
use heronite_data::text::DateLocale;
use heronite_data::CollectionGame;
use heronite_i18n::tr;

use super::super::vm::CardVm;
use super::{layout::COVER_SAMPLE, CollectionView, Slot, TICK_W};
use crate::icons::Icon;
use crate::theme;
use crate::ui::{controls::tick, icon, tooltip};

/// Parsing a long, formatted description on every frame makes scrolling
/// laggy. Keep a small set of previews, invalidated when a game is replaced.
#[derive(Default)]
pub(super) struct Descriptions(HashMap<String, (Weak<CollectionGame>, Option<String>)>);

impl Descriptions {
    fn get(&mut self, game: &Arc<CollectionGame>) -> Option<String> {
        let source = Arc::downgrade(game);
        if let Some((old, text)) = self.0.get(&game.key) {
            if old.ptr_eq(&source) {
                return text.clone();
            }
        }
        if self.0.len() >= 128 {
            self.0.clear();
        }
        let text = compact(game.details().description);
        let text = (!text.is_empty()).then_some(text);
        self.0.insert(game.key.clone(), (source, text.clone()));
        text
    }
}

impl CollectionView {
    /// Finding Steam can query the registry. Do it once, only for a visible icon column.
    pub(super) fn prepare_icon_sources(&mut self, cx: &mut Context<Self>) {
        if self.table.steam_caches.is_some() || self.table.finding_caches.is_some() {
            return;
        }
        self.table.finding_caches = Some(cx.spawn(async move |this, cx| {
            let caches = cx
                .background_spawn(async {
                    dirs::home_dir()
                        .into_iter()
                        .flat_map(|home| heronite_data::steam_roots::platform_roots(&home))
                        .map(|root| root.join("appcache/librarycache"))
                        .filter(|dir| dir.is_dir())
                        .collect()
                })
                .await;
            this.update(cx, |this, cx| {
                this.table.steam_caches = Some(caches);
                cx.notify();
            })
            .ok();
        }));
    }

    fn list_icon(&mut self, card: &CardVm, scale: f32) -> Option<ImageSource> {
        let caches = self.table.steam_caches.as_ref()?;
        let side = (32. * scale).round() as u32;
        let id: SharedString = format!("q:{}:icon:{side}", card.cover_key).into();
        let chain = || self.art.list_icon(&card.cover_key, caches);
        self.images.get_or_request(&id, chain, side, side, heronite_images::Variant::Fit { ink: None }, 100).map(ImageSource::Render)
    }

    pub(in crate::collection) fn table_row(&mut self, card: &CardVm, scale: f32) -> Div {
        let height = self.list_row_height();
        let icons = self.ui.list_icons;
        let size = self.table.layout.cover_size(height, icons);
        let cover = size.and_then(|_| {
            if icons {
                self.list_icon(card, scale)
            } else {
                self.cover(&card.cover_key, COVER_SAMPLE.0, COVER_SAMPLE.1, scale, 100)
            }
        });
        let pick = self.sel.active().then(|| self.sel.contains(&card.key));
        let selected = pick.unwrap_or(self.selected.as_ref() == Some(&card.key));
        let row = div()
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(px(height))
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(theme::text_primary())
            .when(selected, |d| d.bg(theme::accent_tint()))
            .when(!selected, |d| d.hover(|s| s.bg(theme::ink_a(0.055))))
            .when_some(pick, |d, on| d.child(div().flex_none().w(px(TICK_W)).pl(px(8.)).child(tick(on))));
        let Some(lib) = &self.lib else { return row };
        let Some(game) = lib.get(&card.key) else { return row };
        let description = self.table.layout.shows(&Column::Description).then(|| self.table.descriptions.get(game)).flatten();
        let organize = self.organize();
        let values = TableGame { game, lib, organize: &organize, wiki: &self.wiki };
        let cells = self.table.layout.strip(|slot| {
            if slot.field == Column::Cover {
                let grey = (self.grey_uninstalled && !card.installed) || card.hidden;
                return div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .map(|d| match cover.clone().zip(size) {
                        Some((src, (w, h))) => {
                            let fit = if icons { ObjectFit::Contain } else { ObjectFit::Cover };
                            d.child(img(src).w(px(w)).h(px(h)).rounded(px(3.)).object_fit(fit).grayscale(grey))
                        }
                        None if icons => {
                            let side = size.map_or(0., |(w, _)| w);
                            let letter = card.title.chars().find(|c| c.is_alphanumeric()).unwrap_or('•');
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(side))
                                    .rounded(px(5.))
                                    .bg(theme::ink_a(0.08))
                                    .text_color(theme::text_muted())
                                    .child(letter.to_string()),
                            )
                        }
                        None => d.text_color(theme::text_dim()).child("—"),
                    })
                    .into_any_element();
            }
            cell(&values, slot, card, self.date_locale, description.as_deref())
        });
        row.child(cells)
            .when(selected, |d| d.child(div().absolute().top(px(4.)).bottom(px(4.)).left_0().w(px(3.)).rounded_full().bg(theme::accent())))
            .child(div().absolute().bottom(px(-1.)).left(px(10.)).right(px(10.)).h(px(1.)).bg(theme::ink_a(0.05)))
    }
}

/// Keep a row to one line, even for pasted descriptions or notes.
fn compact(value: String) -> String {
    const LIMIT: usize = 300;
    if value.len() <= LIMIT && !value.contains(['\r', '\n', '\t']) {
        return value;
    }
    let mut chars = value.split_whitespace().enumerate().flat_map(|(i, word)| (i > 0).then_some(' ').into_iter().chain(word.chars()));
    let mut text: String = chars.by_ref().take(LIMIT).collect();
    if chars.next().is_some() {
        if text.ends_with(' ') {
            text.pop();
        }
        text.push('…');
    }
    text
}

fn cell(values: &TableGame, slot: &Slot, card: &CardVm, locale: DateLocale, description: Option<&str>) -> AnyElement {
    let game = values.game;
    let o = values.organize;
    let field = &slot.field;
    let mut row = div().size_full().flex().items_center().gap(px(7.)).px(px(10.)).overflow_hidden();
    if let Some(missing) = values.missing(field) {
        let (text, color) = if missing { (tr!("Yes"), theme::warning()) } else { (tr!("No"), theme::text_muted()) };
        return row.text_color(color).child(div().min_w_0().truncate().child(text)).into_any_element();
    }
    let text = match field {
        Column::InstallSize => o.size(game).filter(|_| game.installed).map(|n| heronite_epic::util::file_size_local(n as f64)),
        Column::Description => description.map(str::to_owned),
        _ => values.text(field, locale),
    };
    let Some(value) = text else { return row.text_color(theme::text_dim()).child("—").into_any_element() };
    match field {
        Column::Title => {
            row = row
                .font_weight(theme::W_500)
                .text_size(px(13.5))
                .text_color(theme::text_bright())
                .when(card.playing, |d| d.child(icon(Icon::PlayArrow, px(15.), theme::accent())))
                .when(card.hidden, |d| d.child(icon(Icon::VisibilityOff, px(14.), theme::text_muted())))
                .when(card.copies > 1, |d| d.child(icon(Icon::ContentCopy, px(13.), theme::text_muted())));
        }
        Column::Status => {
            if let Some(status) = display_status(game.status_raw.as_deref(), &values.lib.statuses) {
                row = row.child(div().size(px(7.)).flex_none().rounded_full().bg(theme::status_color_of(status)));
            }
        }
        Column::Rating => {
            if heronite_data::ratings::scale() == heronite_data::ratings::Scale::Stars {
                row = row.child(icon(Icon::Star, px(14.), theme::readable(rgb(super::super::focus_left::STAR))));
            } else if let Some(rating) = o.rating(game) {
                return row.child(super::super::rating::score_chip(f64::from(rating), value)).into_any_element();
            }
        }
        Column::ProtonDb => {
            if let Some(tier) = o.protondb(game) {
                row = row.child(div().size(px(7.)).flex_none().rounded_full().bg(super::super::data::parse_hex(tier.color_hex())));
            }
        }
        Column::Store => {
            let first = game.facets.get(heronite_data::FacetKind::Store).first();
            if let Some(glyph) = first.and_then(|v| super::super::store_badges::store_icon(&v.value)) {
                row = row.child(icon(glyph, px(15.), theme::text_muted()));
            }
        }
        _ => {}
    }
    let text = SharedString::from(compact(value));
    let long = text.chars().count() as f32 * 7.5 > slot.width - 42.;
    row.id(("table-value", slot.index))
        .when(long, |d| d.tooltip(tooltip(text.clone())))
        .child(div().min_w_0().truncate().child(text))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::compact;

    #[test]
    fn previews_are_single_line_and_never_split_a_unicode_character() {
        assert_eq!(compact("First\n   second\tthird".into()), "First second third");
        assert_eq!(compact("遊".repeat(300)), "遊".repeat(300));
        assert_eq!(compact("遊".repeat(350)), format!("{}…", "遊".repeat(300)));
        assert_eq!(compact(format!("{} next", "a".repeat(299))), format!("{}…", "a".repeat(299)));
    }
}
