use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::ui_state::GridArt;
use heronite_package::ui_parts::UiPart;
use heronite_themes::layout::{LayoutTarget, LayoutTree};

use super::grid::DRAWER_INSET;
use super::render_focus::GameWidgets;
use super::resize::Panel;
use super::theme_layout::{collect_with, measure_with, Drawn, Renderer};
use super::vm::FocusVm;
use super::{focus, whole_cover, CollectionView};
use crate::theme;
use crate::ui::controls::{button, close_button, ButtonKind};
use crate::ui::hidden_parts::hidden;
use heronite_i18n::tr;

const PAD: f32 = 22.;
/// The same texture throughout a drag, including at the largest poster size.
const POSTER_W: f32 = 208.;

/// What stays under the art in the panel, for Play and the first of the details.
const BODY_MIN: f32 = 240.;

/// One budget for the banner and the part of the poster below it.
struct DrawerArt {
    cover_w: f32,
    overlap: f32,
    banner: f32,
    max_h: f32,
}

impl DrawerArt {
    fn fit(width: f32, panel: f32, aspect: f32, compact: f32) -> Self {
        // Allow more of the poster to overlap the picture as it grows,
        // leaving at least the title and subtitle below the fade.
        let room = ((panel - BODY_MIN - compact - 72.) / 180.).clamp(0., 1.);
        let extra = ((width - 480.) / 10.).clamp(0., POSTER_W - 112.) * room;
        let cover_w = (112. + extra).round();
        let below = (72. + extra * 0.75).round();
        let overlap = (cover_w * aspect - below).max(0.);
        let max_h = (panel - BODY_MIN - below).max(compact);
        let banner = (width / 3.1).min(panel * 0.42).min(480.).round().max(compact).min(max_h);
        Self { cover_w, overlap, banner, max_h }
    }
}

impl CollectionView {
    /// The grid across the body, with the drawer over its right side.
    pub(super) fn render_grid_body(&mut self, grid_w: f32, vw: f32, vh: f32, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let bar_mode = self.drawer_is_bar();
        if !bar_mode || !self.drawer_open() {
            self.grid.bar_expanded = false;
        }
        if bar_mode {
            self.grid.bar_size.resize(px(vh));
        }
        let list = if self.ui.mode == super::CollectionMode::List {
            self.render_table(grid_w, cx)
        } else {
            self.render_list_column(grid_w, super::list_view::ListSurface::Default, cx)
        };
        if bar_mode {
            // Keep the compact bar's row even while its panel is absolute.
            // The sides of the footer and the grid's clip never change.
            let bar = if self.drawer_open() { self.render_grid_bar(vw, vh, scale, cx) } else { None };
            let size = self.grid.bar_size.clone();
            let expanded = self.grid.bar_expanded;
            let measure = canvas(
                move |bounds, window, _| {
                    // A theme can change the header height at a breakpoint.
                    if size.body.replace(bounds.size.height) != bounds.size.height && expanded {
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            );
            return div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().flex().child(list))
                .when(expanded, |d| d.child(div().flex_none().h(self.grid.bar_size.footer.get())))
                .child(measure.absolute().inset_0())
                .children(bar)
                .into_any_element();
        }
        let (drawer, edge) = if self.drawer_open() {
            let drawer = self.render_grid_drawer(self.panel_width(Panel::Drawer, vw), vw, vh, scale, cx);
            (drawer, Some(self.resize_handle(Panel::Drawer, vw, cx)))
        } else {
            (None, None)
        };
        div().relative().size_full().flex().child(list).children(drawer).children(edge).into_any_element()
    }

    /// `vw`: the window's width (the layout's `window.width`).
    fn render_grid_drawer(&mut self, width: f32, vw: f32, vh: f32, scale: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let content = self.grid_drawer_content(width, vw, vh, scale, cx)?;
        // Floating over the cards (`DrawerMode::Overlay`), a shadow sets it apart from them.
        let overlay = self.drawer_overlays();
        let panel = crate::ui::glass::glass_panel(theme::R_DRAWER)
            .id("grid-drawer")
            .occlude()
            .when(overlay, |d| d.shadow_lg())
            .absolute()
            .top_0()
            .right(px(DRAWER_INSET))
            .bottom(px(DRAWER_INSET))
            .w(px(width))
            .flex()
            .flex_col()
            .text_color(theme::text_primary())
            .children(content);
        Some(if theme::animations() {
            panel
                .with_animation(
                    "grid-drawer-in",
                    Animation::new(std::time::Duration::from_millis(220)).with_easing(ease_in_out),
                    |el, t| el.opacity(t).right(px(DRAWER_INSET - 28. * (1. - t))),
                )
                .into_any_element()
        } else {
            panel.into_any_element()
        })
    }

    /// Shared by the side drawer and the expanded bottom bar, including themed layouts.
    pub(super) fn grid_drawer_content(
        &mut self,
        width: f32,
        vw: f32,
        vh: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        let layout = super::theme_layout::layout_of(LayoutTarget::Drawer);
        let vm = self.with_late_rows(self.focus.clone()?, layout.as_ref().is_none_or(|(_, tree)| tree.has_widget("game.dlc")));
        Some(match layout {
            Some((drawn, tree)) => vec![self.render_theme_drawer(&drawn, &tree, &vm, (width, vw), vh, scale, cx)],
            None => self.drawer_content(vm, width, vh, scale, cx),
        })
    }

    /// The lowest art, on short windows, so the controls stay in sight.
    fn compact_banner_h(&self, vh: f32) -> f32 {
        (vh * 0.22).clamp(if self.grid.bar_expanded { 124. } else { 150. }, 220.)
    }

    fn drawer_art_size(&self, width: f32, vh: f32) -> DrawerArt {
        let panel = if self.grid.bar_expanded {
            super::grid_bar::expanded_h(self.grid.bar_size.body.get().into())
        } else {
            vh - f32::from(theme::HEADER_H)
        } - DRAWER_INSET;
        DrawerArt::fit(width, panel, self.cover_aspect, self.compact_banner_h(vh))
    }

    #[allow(clippy::too_many_arguments, reason = "the drawer's sizes, as `render_grid_drawer` has them")]
    fn render_theme_drawer(
        &mut self,
        drawn: &Drawn,
        tree: &LayoutTree,
        vm: &FocusVm,
        (width, vw): (f32, f32),
        vh: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drawn = &drawn.clone().for_game(&vm.key);
        // Both the drawer and the expanded bar put the layout inside a glass panel.
        let width = crate::ui::glass::panel_inner_width(width);
        let values = self.theme_values(tree, Some(vm));
        let mut ctx = drawn.eval_ctx((vw, vh), width);
        ctx.is_grid = true;
        ctx.values = Some(&values);
        ctx.game_selected = true;
        ctx.game_installed = vm.installed;
        ctx.game_playing = vm.playing;
        ctx.game_favourite = vm.favourite;
        ctx.game_has_hero = self.theme_has_hero(&vm.key, width, scale);
        ctx.game_has_cover = self.theme_has_cover(tree, vm, scale);
        let mut root = tree.evaluate(&ctx);
        let prefs = crate::ui::hui::slots::prefs();
        let injected = super::theme_layout::inject_ext_widgets_for(&mut root, LayoutTarget::Drawer, &drawn.theme, Some(&prefs));
        let health = tree.has_widget("game.install_health").then(|| self.install_health_card(&vm.key, cx)).flatten();
        let mut avail = self.available_game_widgets(vm, health.is_some(), cx);
        avail.extend(injected);
        let ext_widgets =
            self.build_ext_widgets(heronite_ext::manifest::WidgetTarget::Drawer, vm, Some((&root, drawn.theme.extensions.auto_place)), cx);
        avail.extend(ext_widgets.available_ids());
        let contents = collect_with(&root, LayoutTarget::Drawer, &self.theme_tabs, Some(&avail));
        let slots = measure_with(&root, width, LayoutTarget::Drawer, &self.theme_tabs, Some(&avail));
        let images = self.theme_game_images(drawn, vm, &contents, width, vh, scale);
        let widgets =
            self.theme_game_widgets(GameWidgets { vm, contents: &contents, slots: &slots, width, vw, vh, scale, logo: None, health }, cx);
        let on_tab = self.theme_tab_picker(cx);
        let on_scroll = self.notify_fn(cx);
        let scroll = self.focus_scroll.clone();
        let mut r = Renderer::new(drawn, LayoutTarget::Drawer, &self.theme_tabs);
        r.on_tab = Some(on_tab);
        r.on_action = Some(self.theme_button_handler(cx));
        r.values = Some(&values);
        r.scroll = Some((scroll.clone(), on_scroll.clone()));
        r.widgets = widgets;
        r.ext_widgets = ext_widgets.apply_to_theme(&contents, &slots, &mut r.widgets);
        r.images = images;
        r.game_art(self.cover_aspect, width, ctx.game_has_hero);
        r.id_prefix = "drawer".into();
        r.available_widgets = Some(avail);
        let el = r.render(&root);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            // Without the art header, leave space for the bar controls above the theme's widgets.
            .when(self.grid.bar_expanded && !contents.has("drawer.head"), |d| d.pt(px(52.)))
            .child(el)
            .into_any_element()
    }

    fn drawer_content(&mut self, vm: FocusVm, width: f32, vh: f32, scale: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let inner_w = width - 2. * PAD;
        let head = self.drawer_head(&vm, (width, vh), scale, cx);

        // The store's progress and Update of the copy Play acts on (`vm.installed` is its).
        let epic = self.epic_focus(&self.acting_key(&vm.key), vm.installed, cx);
        let play = self.play_area(&vm, epic, cx);
        let health = self.install_health_card(&vm.key, cx);
        let status = self.focus_status_row(&vm, vh, cx);
        let left_off = self.left_off_card(&vm.key, cx);
        let numbers = self.play_stats(&vm);
        let rating = (!hidden(UiPart::Rating)).then(|| self.rating_row(&vm.key, cx));
        let facts = (!hidden(UiPart::QuickFacts)).then(|| self.facts_card(&vm, cx));
        let copies = self.copies_card(&vm.key, cx);

        let covers = self.focus_covers(&vm, scale);
        let html_images = self.focus_html_images(&vm, inner_w, scale);
        let screenshots = self.screenshots_section(cx);
        let timeline = self.timeline_section(&vm.key, inner_w, scale, cx);
        let mut extras = self.focus_extras(&vm.key, scale, cx);
        extras.media = self.store_media_section(inner_w, scale, cx);
        extras.links = self.links_section(&vm.key, cx);
        extras.dlc = self.dlc_section(scale, cx);
        // The extensions' sections, among the details' as Settings orders them.
        self.build_ext_widgets(heronite_ext::manifest::WidgetTarget::Drawer, &vm, None, cx).apply(&mut extras);
        extras.arrangement = self.arrangement();
        let details = focus::stacked_details(
            focus::StackedProps {
                vm,
                cover_for: Rc::new(move |k| covers.get(k).cloned()),
                html_images: Rc::new(move |u| html_images.get(u).cloned()),
                width: inner_w,
                active_facets: self.active_facets(),
                screenshots,
                timeline,
                extras,
                related_ui: self.facts.related.clone(),
                details_ui: self.details_ui(cx),
            },
            self.focus_actions(cx),
        );
        let open_page = button("grid-open-page", ButtonKind::Glass, tr!("Open game page"))
            .on_click(cx.listener(|this, _, _, cx| this.set_mode(super::CollectionMode::Focus, cx)));

        let scroll = self.focus_scroll.clone();
        let scrollbar = crate::ui::scrollbar_draggable(
            "grid-drawer-scrollbar",
            scroll.offset().y,
            scroll.max_offset().y,
            scroll.bounds().size.height,
            {
                let (scroll, weak) = (scroll.clone(), cx.entity().downgrade());
                move |distance, _, cx| {
                    scroll.set_offset(point(px(0.), px(-distance)));
                    weak.update(cx, |_, cx| cx.notify()).ok();
                }
            },
            None,
        );
        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("grid-drawer-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
                    .px(px(PAD))
                    .pt(px(18.))
                    .pb(px(24.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(play)
                            .children(health)
                            .children(status)
                            .children(left_off)
                            .child(numbers)
                            .children(rating)
                            .children(facts)
                            .children(copies)
                            .child(div().mt(px(14.)).child(details))
                            .child(div().mt(px(10.)).flex().justify_center().child(open_page)),
                    ),
            )
            .children(scrollbar);
        vec![head.into_any_element(), body.into_any_element()]
    }

    pub(super) fn drawer_head(&mut self, vm: &FocusVm, (width, vh): (f32, f32), scale: f32, cx: &mut Context<Self>) -> Div {
        let r = px(theme::r_drawer());
        // A theme can put drawer.head in just one column of the panel.
        let size = self.drawer_art_size(width, vh);
        // Sample the whole scene in width steps. Only its on-screen crop follows the drag.
        let (hero_id, mut hero) = self.theme_hero(&vm.key, width, scale);
        let has_art = hero.is_some() || !self.images.is_failed(&hero_id);
        if hero.is_some() {
            self.grid.last_hero = Some((vm.key.clone(), hero_id));
        } else if !has_art {
            self.grid.last_hero = None;
        } else if let Some((key, previous)) = &self.grid.last_hero {
            if key == &vm.key && previous != &hero_id {
                hero = self.images.loaded(previous).map(ImageSource::Render);
            }
        }
        let hero_h = match self.ui.grid_art {
            GridArt::Auto => size.banner,
            GridArt::Whole => whole_cover::size_of(hero.as_ref())
                .map_or(size.banner, |(w, h)| (width * h as f32 / w as f32).clamp((size.overlap + 16.).min(size.max_h), size.max_h)),
            shape => shape.aspect().map_or(size.banner, |a| width / a).min(size.max_h),
        };
        let fit = if self.ui.grid_art == GridArt::Whole { ObjectFit::Contain } else { ObjectFit::Cover };
        // The fade is as long on tall art as on the banner: the rest of the picture stays clear.
        let clear = 1. - (1. - 0.35) * (self.compact_banner_h(vh) / hero_h).min(1.);
        let DrawerArt { cover_w, overlap, .. } = size;
        let cover_h = cover_w * self.cover_aspect;
        let whole = whole_cover::on();
        let cover = self.tall_cover(&vm.cover_key, POSTER_W, POSTER_W * self.cover_aspect, scale, 200, whole);
        // A whole cover sits on the bottom of its place, by the title.
        let (box_w, box_h) = if whole { whole_cover::whole_box(cover.as_ref(), cover_w, cover_h) } else { (cover_w, cover_h) };
        let cover_id = super::list_view::cover_id(&vm.cover_key, POSTER_W, POSTER_W * self.cover_aspect, scale, whole);
        let has_cover = cover.is_some() || !self.images.is_failed(&cover_id);
        let cover_r = px(theme::r_item());
        // Anchor the title to the bottom of the poster. With no art, keep just
        // the button strip above it. With no poster the title gets the full row.
        let top = match (has_art, has_cover) {
            (true, true) => (hero_h - overlap).max(16.),
            (true, false) => hero_h - 36.,
            (false, _) => 52.,
        };
        let fade = theme::drawer_fade(0.96);
        div()
            .relative()
            .flex_none()
            .w_full()
            .rounded_t(r)
            .when(!has_art, |d| {
                d.bg(linear_gradient(120., linear_color_stop(theme::accent_tint(), 0.), linear_color_stop(theme::ink_a(0.), 1.)))
            })
            .when(has_art, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(hero_h))
                        .rounded_t(r)
                        .bg(theme::ink_a(0.04))
                        // With no shape given, an image is as tall as its file asks for.
                        .children(hero.map(|src| img(src).size_full().aspect_ratio(width / hero_h).rounded_t(r).object_fit(fit)))
                        .child(div().absolute().inset_0().rounded_t(r).bg(linear_gradient(
                            180.,
                            linear_color_stop(theme::drawer_fade(0.), clear),
                            linear_color_stop(fade, 1.),
                        ))),
                )
            })
            // The expanded bar puts its own pair of controls above even a headless layout.
            .when(!self.grid.bar_expanded, |d| {
                d.child(
                    close_button("grid-drawer-close")
                        .absolute()
                        .top(px(12.))
                        .right(px(12.))
                        .bg(theme::art_button_fill())
                        .tooltip(crate::ui::tooltip(tr!("Close")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.grid.drawer_closed = true;
                            cx.notify();
                        })),
                )
            })
            .child(
                div()
                    .relative()
                    .pt(px(top.max(0.)))
                    .px(px(PAD))
                    .when(!has_art || !has_cover, |d| d.pb(px(14.)))
                    .flex()
                    .items_end()
                    .gap(px(16.))
                    .when(has_cover, |d| {
                        d.child(
                            div().flex_none().flex().items_end().justify_center().w(px(cover_w)).h(px(cover_h)).child(
                                div()
                                    .flex_none()
                                    .w(px(box_w))
                                    .h(px(box_h))
                                    .rounded(cover_r)
                                    .bg(theme::ink_a(0.06))
                                    .shadow(vec![BoxShadow {
                                        color: theme::shadow_a(0.55),
                                        offset: point(px(0.), px(14.)),
                                        blur_radius: px(30.),
                                        spread_radius: px(0.),
                                        inset: false,
                                    }])
                                    .children(cover.map(|src| img(src).size_full().rounded(cover_r).object_fit(ObjectFit::Cover))),
                            ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .pb(px(2.))
                            .gap(px(6.))
                            .child(
                                div()
                                    .font_family(theme::font_heading())
                                    .font_weight(theme::W_BOLD)
                                    .text_size(px(22.))
                                    .line_height(px(26.))
                                    .line_clamp(3)
                                    .text_color(theme::text_bright())
                                    .child(vm.title.clone()),
                            )
                            .when(!vm.meta_line.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(12.5))
                                        .line_height(px(17.))
                                        .line_clamp(2)
                                        .text_color(theme::ink_a(0.7))
                                        .child(vm.meta_line.clone()),
                                )
                            }),
                    ),
            )
    }

    pub(super) fn drawer_sessions(&mut self, key: &SharedString) -> SharedString {
        let sessions = self.timeline_days(key).map(|days| days.iter().map(|d| d.sessions).sum::<usize>()).filter(|n| *n > 0);
        sessions.map_or_else(|| "—".into(), |n| SharedString::from(n.to_string()))
    }

    /// Played, last played and sessions, as three tiles.
    pub(super) fn play_stats(&mut self, vm: &FocusVm) -> Div {
        let sessions = self.drawer_sessions(&vm.key);
        let last = vm.last_played.clone().unwrap_or_else(|| tr!("Never").into());
        div()
            .flex()
            .gap(px(8.))
            .child(number_tile(tr!("Played"), vm.playtime.clone()))
            .child(number_tile(tr!("Last played"), last).flex_grow(1.24))
            .child(number_tile(tr!("Sessions"), sessions).flex_grow(0.92))
    }
}

/// The texture id of a game's hero art at a physical size.
pub(super) fn drawer_art_id(key: &SharedString, pw: u32, ph: u32) -> SharedString {
    format!("d:{key}:{pw}x{ph}").into()
}

fn number_tile(label: &'static str, value: SharedString) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(3.))
        .px(px(9.))
        .py(px(9.))
        .rounded(px(theme::radius(12.)))
        .bg(theme::ink_a(0.05))
        .border_1()
        .border_color(theme::ink_a(0.08))
        .child(div().truncate().text_size(px(11.5)).text_color(theme::ink_a(0.66)).child(label))
        .child(
            div()
                .truncate()
                .font_family(theme::font_heading())
                .font_weight(theme::W_BOLD)
                .text_size(px(15.))
                .text_color(theme::text_bright())
                .child(value),
        )
}

#[cfg(test)]
mod tests {
    use super::{DrawerArt, BODY_MIN};

    #[test]
    fn art_grows_with_the_drawer_but_leaves_room_to_play() {
        let narrow = DrawerArt::fit(480., 1028., 1.5, 220.);
        assert_eq!((narrow.cover_w, narrow.banner, narrow.overlap), (112., 220., 96.));
        let wide = DrawerArt::fit(1520., 1028., 1.5, 220.);
        assert!(wide.cover_w >= 200. && wide.banner > 400.);
        for panel in [510., 600., 720., 1028., 1350.] {
            let art = DrawerArt::fit(1920., panel, 1.5, (panel * 0.22_f32).clamp(150., 220.));
            assert!(art.banner <= art.max_h + 0.5);
            assert!(art.max_h + art.cover_w * 1.5 - art.overlap + BODY_MIN <= panel);
        }
        let square = DrawerArt::fit(1520., 1028., 1., 220.);
        assert_eq!(square.cover_w - square.overlap, wide.cover_w * 1.5 - wide.overlap);
        let short = DrawerArt::fit(1440., 380., 1.5, 150.);
        assert_eq!((short.cover_w, short.banner), (112., 150.));
    }
}
