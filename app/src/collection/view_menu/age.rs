use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::age_rating::AgeFilter;
use heronite_data::collection::filter_games_organized;
use heronite_i18n::tr;

use super::super::CollectionView;
use super::render::{count_label, menu_line};
use super::Pick;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{seg_item, seg_track, tick};

impl CollectionView {
    pub(super) fn vm_age(&self, cx: &mut Context<Self>) -> Div {
        let d = self.vm_density();
        let age = self.ui.age;
        let counts = self.age_counts();
        let steps = std::iter::once(None).chain(AgeFilter::STEPS.into_iter().map(Some));
        let segments = steps.enumerate().map(|(i, max)| {
            let on = age.max == max;
            let pick = Pick::Age(AgeFilter { max, ..age });
            let label = match max {
                None => tr!("Any").to_string(),
                Some(a) => a.to_string(),
            };
            seg_item(("vm-age", i), on)
                .px(px(4.))
                .text_size(px(d.text))
                .child(label)
                .children(
                    counts
                        .get(i)
                        .filter(|_| max.is_some())
                        .map(|n| div().text_size(px(12.)).text_color(theme::text_muted()).child(n.to_string())),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.apply_pick(&pick, cx)))
        });
        // Which board's ratings it goes by first.
        let board = self.lib.as_deref().and_then(|l| l.age_order.first()).map(|b| SharedString::from(tr!("by {board}", board = b.name())));
        let unrated = age.max.map(|_| {
            let pick = Pick::Age(AgeFilter { unrated: !age.unrated, ..age });
            div()
                .id("vm-age-unrated")
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(6.))
                .py(px(4.))
                .rounded(px(9.))
                .cursor_pointer()
                .hover(|s| s.bg(theme::menu_item_hover()))
                .text_size(px(d.text))
                .text_color(theme::text_primary())
                .child(tick(age.unrated))
                .child(div().flex_1().min_w_0().child(tr!("Also show games with no rating")))
                .child(count_label(self.unrated_count()))
                .on_click(cx.listener(move |this, _, _, cx| this.apply_pick(&pick, cx)))
        });
        let control = div().flex().flex_col().gap(px(d.head_gap)).child(seg_track("vm-age", d.row_h).children(segments)).children(unrated);
        menu_line(d, Icon::AccountCircle, tr!("Ages up to"), board, control)
    }

    fn age_counts(&self) -> Vec<usize> {
        let Some(lib) = self.lib.as_deref() else { return Vec::new() };
        let base = super::super::data::view_query(&self.ui, &self.search);
        std::iter::once(None)
            .chain(AgeFilter::STEPS.into_iter().map(Some))
            .map(|max| {
                let query = heronite_data::ViewQuery { age: AgeFilter { max, ..self.ui.age }, ..base.clone() };
                filter_games_organized(&lib.games, &query, &|g| self.keeps_game(g, &lib.statuses), &self.organize()).len()
            })
            .collect()
    }

    fn unrated_count(&self) -> usize {
        let Some(lib) = self.lib.as_deref() else { return 0 };
        lib.games.iter().filter(|g| g.age_rating.as_ref().and_then(|r| r.min_age()).is_none()).count()
    }
}
