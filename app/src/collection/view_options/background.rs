//! The "Background" tab: the picture behind the Collection and how it shows.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::BackgroundSource;
use heronite_i18n::tr;
use heronite_images::{ImageRef, Variant};

use super::sliders::LookField;
use super::widgets::option_row;
use crate::collection::CollectionView;
use crate::icons::Icon;
use crate::pages::settings::appearance::{pick_picture_into, picture_items};
use crate::theme;
use crate::ui::controls::{button_sm, toggle, ButtonKind};
use crate::ui::icon;

/// Size the pictures of the menu are loaded at.
const THUMB: (f32, f32) = (190., 116.);

impl CollectionView {
    pub(super) fn background_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let a = theme::appearance();
        let on = self.stage_enabled;
        let mut out = vec![self.background_pictures(window.scale_factor(), cx)];
        // Off: nothing else applies, so nothing else shows.
        if !on {
            return out;
        }
        match a.background {
            BackgroundSource::Screenshot => {
                let slides = a.background_slideshow;
                let row = option_row(tr!("Change the screenshot by itself"), toggle("view-slides-sw", slides, false))
                    .id("view-slides")
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_look(|a| a.background_slideshow = !slides, cx)));
                out.push(self.look_row("slides", None, row));
            }
            BackgroundSource::Custom => {
                let pick = button_sm("view-own-pick", ButtonKind::Glass, tr!("Choose a picture…"))
                    .on_click(cx.listener(|this, _, _, cx| this.pick_background(cx)));
                out.push(self.look_row("own", None, option_row(tr!("Your picture"), pick)));
            }
            BackgroundSource::Solid => out.extend(self.tint_row("bg-tint", cx)),
            _ => {}
        }
        // The light theme fades the art where the dark one darkens it.
        let dimming = if theme::theme_is_light() { tr!("Fading") } else { tr!("Darkening") };
        let picture = a.background != BackgroundSource::Solid;
        for (field, label, applies) in [
            (LookField::Opacity, tr!("Opacity"), picture),
            (LookField::Dimming, dimming, true),
            (LookField::Blur, tr!("Blur"), picture),
            (LookField::Saturation, tr!("Colour intensity"), picture),
            (LookField::Scrim, tr!("Edge shading"), true),
        ] {
            if applies {
                out.push(self.slider_row(field, label, window, cx));
            }
        }
        out
    }

    /// Each source as the picture it gives now, "None" first.
    fn background_pictures(&mut self, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let current = self.stage_enabled.then(|| theme::appearance().background);
        // The desktop theme's picture: only while it has one, or is in use.
        let themed = theme::pack::active().is_some_and(|t| t.background.image_path.is_some());
        let sources = [
            (BackgroundSource::GameArt, tr!("Artwork"), Icon::Image),
            (BackgroundSource::Screenshot, tr!("Screenshot"), Icon::PhotoCamera),
            (BackgroundSource::Cover, tr!("Cover"), Icon::ViewCovers),
            (BackgroundSource::Solid, tr!("Colour"), Icon::Palette),
            (BackgroundSource::Custom, tr!("Yours"), Icon::Add),
            (BackgroundSource::Theme, tr!("Theme"), Icon::AutoAwesome),
        ];
        let none = div().size_full().flex().items_center().justify_center().bg(theme::page_bg()).child(icon(
            Icon::VisibilityOff,
            px(15.),
            theme::text_dim(),
        ));
        let mut row = div().flex().gap(px(7.)).child(
            picture_choice("view-bg-none", tr!("None"), none, current.is_none())
                .tooltip(crate::ui::tooltip(tr!("No picture behind the Collection")))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.stage_enabled = false;
                    this.save_background(cx);
                    cx.notify();
                })),
        );
        for (source, label, glyph) in sources {
            if source == BackgroundSource::Theme && !themed && current != Some(source) {
                continue;
            }
            let shown = match self.background_thumb(source, scale) {
                Some(src) => div()
                    .relative()
                    .size_full()
                    .child(img(src).absolute().inset_0().size_full().rounded(px(6.)).object_fit(ObjectFit::Cover)),
                None => {
                    let (r, g, b) = theme::panel_rgb();
                    let fill = if source == BackgroundSource::Solid { theme::rgb_a(r, g, b, 1.).into() } else { theme::ink_a(0.06) };
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .bg(fill)
                        .when(source != BackgroundSource::Solid, |d| d.child(icon(glyph, px(16.), theme::text_muted())))
                }
            };
            let name = picture_items().into_iter().find(|(s, _)| *s == source).map_or("", |(_, name)| name);
            row = row.child(
                picture_choice(("view-bg", source as usize), label, shown, current == Some(source))
                    .tooltip(crate::ui::tooltip(name))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_background_source(source, cx))),
            );
        }
        self.look_row("pictures", None, row)
    }

    fn set_background_source(&mut self, source: BackgroundSource, cx: &mut Context<Self>) {
        // A picture of your own is chosen first.
        if source == BackgroundSource::Custom && !self.app_paths.custom_background().exists() {
            self.pick_background(cx);
            return;
        }
        if !self.stage_enabled {
            self.stage_enabled = true;
            self.save_background(cx);
        }
        self.set_look(|a| a.background = source, cx);
    }

    fn pick_background(&mut self, cx: &mut Context<Self>) {
        pick_picture_into(self.app_paths.custom_background(), cx, |this, copied, cx| match copied {
            Ok(()) => {
                theme::bump_custom_background();
                if !this.stage_enabled {
                    this.stage_enabled = true;
                    this.save_background(cx);
                }
                this.set_look(|a| a.background = BackgroundSource::Custom, cx);
            }
            Err(err) => this.show_toast(tr!("Could not copy the picture: {err}", err = err), true, cx),
        });
    }

    fn background_thumb(&mut self, source: BackgroundSource, scale: f32) -> Option<ImageSource> {
        let key = self.selected.clone();
        let (name, chain, variant) = match source {
            BackgroundSource::GameArt => {
                let key = key?;
                (format!("art:{key}"), self.art.stage(&key), Variant::Cover)
            }
            BackgroundSource::Cover => {
                let key = key?;
                (format!("cover:{key}"), self.art.cover(&key), Variant::Stage { blur_px: 6. * scale, saturation: 1. })
            }
            BackgroundSource::Screenshot => {
                let key = key?;
                let shot = self.shots.items.first().filter(|_| self.shots.game.as_ref() == Some(&key))?;
                (format!("shot:{}", shot.path.display()), vec![ImageRef::File(shot.path.clone())], Variant::Cover)
            }
            BackgroundSource::Custom => (
                format!("own:{}", theme::custom_background_epoch()),
                vec![ImageRef::File(self.app_paths.custom_background())],
                Variant::Cover,
            ),
            BackgroundSource::Theme => {
                let (sha, path) = theme::pack::active().and_then(|t| Some((t.sha256.clone(), t.background.image_path.clone()?)))?;
                (format!("theme:{sha}"), vec![ImageRef::File(path)], Variant::Cover)
            }
            BackgroundSource::Solid => return None,
        };
        let (w, h) = ((THUMB.0 * scale) as u32, (THUMB.1 * scale) as u32);
        self.images.get_or_request(&format!("lt:{name}").into(), || chain, w, h, variant, 150).map(ImageSource::Render)
    }

    /// The selected game's art as the menu's small pictures show it.
    pub(super) fn art_thumb(&mut self, scale: f32) -> Option<ImageSource> {
        self.background_thumb(BackgroundSource::GameArt, scale)
    }
}

/// A picture with its name under it, ringed while `on`.
fn picture_choice(id: impl Into<ElementId>, label: &'static str, picture: Div, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(4.))
        .cursor_pointer()
        .text_size(px(11.5))
        .text_color(if on { theme::text_bright() } else { theme::text_muted().into() })
        .hover(|s| s.text_color(theme::text_bright()))
        .child(
            div()
                .w_full()
                .h(px(42.))
                .p(px(1.))
                .rounded(px(9.))
                .border_2()
                .border_color(if on { theme::accent().into() } else { theme::ink_a(0.1) })
                .child(picture.rounded(px(6.)).overflow_hidden()),
        )
        .child(div().max_w_full().truncate().child(label))
}
