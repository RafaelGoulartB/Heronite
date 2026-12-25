//! The "Covers" tab: the covers' shape and what sits on them, in both views.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{Corners, CoverFit, CoverHover};
use heronite_data::settings::{self, CoverAspect};
use heronite_i18n::tr;

use super::widgets::{option_row, segments, select_button, switch_chip, tile, Pick};
use super::Dropdown;
use crate::collection::list_view::card_aspect;
use crate::collection::CollectionView;
use crate::icons::Icon;
use crate::pages::settings::appearance::category_style_items;
use crate::theme;
use crate::ui::controls::toggle;
use crate::ui::icon;

const SHAPES: [(CoverAspect, &str); 6] = [
    (CoverAspect::Steam, "2:3"),
    (CoverAspect::Igdb, "3:4"),
    (CoverAspect::Gog, "11:15"),
    (CoverAspect::Square, "1:1"),
    (CoverAspect::Dvd, "5:7"),
    (CoverAspect::Banner, "16:9"),
];

/// Room for the cover of a shape.
const SAMPLE: (f32, f32) = (48., 57.);

/// The names Settings → Appearance → "Cover aspect" gives the shapes.
fn shape_name(shape: CoverAspect) -> &'static str {
    match shape {
        CoverAspect::Steam => "Steam (2:3)",
        CoverAspect::Igdb => "IGDB (3:4)",
        CoverAspect::Gog => "GOG (11:15)",
        CoverAspect::Square => tr!("Square (1:1)"),
        CoverAspect::Dvd => tr!("DVD case (5:7)"),
        CoverAspect::Banner => tr!("Banner (16:9)"),
    }
}

impl CollectionView {
    pub(super) fn covers_tab(&mut self, scale: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let a = theme::appearance();
        let fit = [(CoverFit::Crop, tr!("Crop")), (CoverFit::Whole, tr!("Whole cover"))];
        let corners = [(Corners::Square, tr!("Square")), (Corners::Soft, tr!("Soft")), (Corners::Round, tr!("Round"))];
        let hover = [(CoverHover::Nothing, tr!("Nothing")), (CoverHover::Lift, tr!("Lift")), (CoverHover::Glow, tr!("Glow"))];
        let mut out = vec![self.shape_tiles(scale, cx)];
        if let Some(notice) = crate::dialogs::metadata_update::family_notice::notice("view-notice", cx) {
            out.push(self.look_row("shape-notice", None, notice));
        }
        let fit = segments("cover-fit", &fit, a.cover_fit, false, cx, |this, v, cx| this.set_look(|a| a.cover_fit = v, cx));
        out.push(self.look_row("fit", None, option_row(tr!("Cover fit"), fit)));
        let corners =
            segments("cover-corners", &corners, a.cover_corners, false, cx, |this, v, cx| this.set_look(|a| a.cover_corners = v, cx));
        out.push(self.look_row("corners", None, option_row(tr!("Corners"), corners)));
        let hover = segments("cover-hover", &hover, a.cover_hover, false, cx, |this, v, cx| this.set_look(|a| a.cover_hover = v, cx));
        out.push(self.look_row("hover", None, option_row(tr!("Under the pointer"), hover)));
        out.push(self.badge_row(cx));
        if a.cover_categories {
            out.push(self.category_style_row(cx));
        }
        let grey = self.settings_now().is_some_and(|s| s.grey_uninstalled_games);
        let row = option_row(tr!("Show uninstalled games in grey"), toggle("cover-grey-sw", grey, false))
            .id("cover-grey")
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.save_grey(!grey);
                cx.notify();
            }));
        out.push(self.look_row("grey", None, row));
        out
    }

    /// The shapes, each cut out of the selected game's cover.
    fn shape_tiles(&mut self, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let current = self.card_shape;
        let cover = self.selected.clone().and_then(|key| self.cover(&key, SAMPLE.0, SAMPLE.0 * 1.5, scale, 150));
        let mut row = div().flex().gap(px(6.));
        for (i, (shape, ratio)) in SHAPES.into_iter().enumerate() {
            let on = shape == current;
            let aspect = card_aspect(shape);
            let h = SAMPLE.1.min(SAMPLE.0 * aspect);
            let (w, h) = (px(h / aspect), px(h));
            let sample = div().flex_none().w(w).h(h).rounded(px(3.)).overflow_hidden().bg(if on {
                Hsla { a: 0.8, ..theme::accent().into() }
            } else {
                theme::ink_a(0.3)
            });
            // With no shape given, an image is as tall as its file asks for.
            let sample = sample.children(
                cover.clone().map(|src| img(src).size_full().aspect_ratio(1. / aspect).rounded(px(3.)).object_fit(ObjectFit::Cover)),
            );
            row = row.child(
                tile(("view-shape", i), on)
                    .px(px(2.))
                    .tooltip(crate::ui::tooltip(shape_name(shape)))
                    .child(div().h(px(SAMPLE.1)).flex().items_end().justify_center().child(sample))
                    .child(ratio)
                    .on_click(cx.listener(move |this, _, _, cx| this.save_card_shape(shape, cx))),
            );
        }
        self.look_row("shapes", None, row)
    }

    fn badge_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let a = theme::appearance();
        let badge = |id: &'static str, glyph: Icon, label: &'static str, on: bool| {
            let ink: Hsla = if on { theme::text_bright() } else { theme::text_muted().into() };
            switch_chip(on).id(id).cursor_pointer().child(icon(glyph, px(13.), ink)).child(label)
        };
        let chips = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(px(5.))
            .child(
                badge("cover-badges", Icon::Star, tr!("Favourite"), a.cover_badges)
                    .on_click(cx.listener(|this, _, _, cx| this.set_look(|a| a.cover_badges = !a.cover_badges, cx))),
            )
            .child(
                badge("cover-stores", Icon::Storefront, tr!("Store"), a.cover_stores)
                    .on_click(cx.listener(|this, _, _, cx| this.set_look(|a| a.cover_stores = !a.cover_stores, cx))),
            )
            .child(
                badge("cover-categories", Icon::Label, tr!("Categories"), a.cover_categories)
                    .on_click(cx.listener(|this, _, _, cx| this.set_look(|a| a.cover_categories = !a.cover_categories, cx))),
            );
        self.look_row("badges", None, option_row(tr!("On the covers"), chips))
    }

    fn category_style_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let current = theme::appearance().category_style;
        let items = category_style_items();
        let name = items.iter().find(|(s, _)| *s == current).map_or("", |(_, name)| *name);
        let choices = items
            .into_iter()
            .map(|(style, name)| {
                let pick: Pick = Rc::new(move |this, _, cx| this.set_look(|a| a.category_style = style, cx));
                (SharedString::from(name), style == current, pick)
            })
            .collect();
        let control = self.look_select(Dropdown::CategoryStyle, select_button("category-style", name), choices, cx);
        self.look_row("category-style", None, option_row(tr!("Category style"), control))
    }

    pub(super) fn save_grey(&mut self, on: bool) {
        let saved = settings::save_grey_uninstalled(&self.data_paths, on);
        self.settings_saved(saved);
        self.show_grey(on);
    }

    pub(super) fn show_grey(&mut self, on: bool) {
        self.grey_uninstalled = on && !self.settings_now().is_some_and(|s| s.all_tiles_in_color);
    }

    /// Settings → Appearance → "Cover aspect" (`settings.json`), saved at once.
    pub(super) fn save_card_shape(&mut self, shape: CoverAspect, cx: &mut Context<Self>) {
        if self.card_shape == shape {
            return;
        }
        if cx.has_global::<crate::dialogs::metadata_update::hub::HubGlobal>() {
            let before = self.card_shape;
            crate::dialogs::metadata_update::hub::hub(cx).update(cx, |h, cx| h.aspect_picked(before, shape, cx));
        }
        crate::dialogs::metadata_update::families::aspect_changed(self.card_shape, shape);
        self.set_card_shape(shape);
        if let Some(mut patch) = self.settings_now().map(|s| s.metadata.clone()) {
            patch.cover_aspect = shape.as_str().to_owned();
            let saved = settings::save_metadata(&self.data_paths, &patch);
            self.settings_saved(saved);
        }
        self.relayout_cards(cx);
    }
}
