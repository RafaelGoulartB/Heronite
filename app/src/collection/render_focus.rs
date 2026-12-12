//! The focus panel as the Collection view builds it: image resolution and the
//! callbacks into the view.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::Section;
use heronite_images::{ImageRef, Variant};

use heronite_themes::layout::{ImageSourceSpec, LayoutTarget, LayoutTree};

use super::theme_layout::{collect_with, find_tab_for_widget, measure_with, Contents, Drawn, Renderer, Slot};
use super::vm::FocusVm;
use super::{focus, html, CollectionView};
use crate::theme;
use crate::ui::controls::{button, ButtonKind};
use heronite_i18n::tr;

/// The box a theme's `game.logo` fits the logo in, logical px.
const LOGO_W: f32 = 420.;
const LOGO_H: f32 = 120.;
/// Height the theme's hero pictures are requested at (their boxes are
/// 200-320 tall; the picture covers its box).
pub(super) const HERO_H: f32 = 340.;
/// Width the theme's cover pictures are requested at.
const THEME_COVER_W: f32 = 320.;

/// What the game widgets of a theme's Focus or drawer layout are built for.
pub(super) struct GameWidgets<'a> {
    pub vm: &'a FocusVm,
    pub contents: &'a Contents,
    pub slots: &'a HashMap<String, Slot>,
    /// The layout's whole width: the room of a widget not measured.
    pub width: f32,
    pub vw: f32,
    pub vh: f32,
    pub scale: f32,
    /// Height of `drawer.head`'s art.
    pub hero_h: f32,
    /// The game's logo, when the layout shows it.
    pub logo: Option<(ImageSource, f32, f32)>,
}

/// A width in steps of 64 px: a resize does not request every picture again
/// for each pixel.
pub(super) fn stepped(w: f32) -> f32 {
    ((w.max(64.)) / 64.).ceil() * 64.
}

/// `el` as wide as its `slot` gives a widget that fills its place, at most
/// `max` in a row.
fn sized(el: impl IntoElement, slot: Slot, max: f32) -> AnyElement {
    let w = slot.width_or(max);
    div().flex().flex_col().w(px(w)).max_w_full().child(el).into_any_element()
}

impl CollectionView {
    /// Widget ids that have content to render for `vm` right now, so themed
    /// `<tabs>` hide empty tabs automatically.
    pub(super) fn available_game_widgets(&mut self, vm: &FocusVm, cx: &mut App) -> HashSet<String> {
        let look = theme::appearance().sections;
        let mut avail: HashSet<String> = [
            "game.hero_banner",
            "game.logo",
            "game.title",
            "game.meta_line",
            "game.cover",
            "game.play_button",
            "game.status_picker",
            "game.action_buttons",
            "game.rating",
            "game.quick_facts",
            "game.left_column",
            "drawer.head",
            "game.open_page_button",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        if look.shown(Section::Overview) {
            avail.insert("game.overview".into());
        }
        if look.shown(Section::Details) {
            avail.insert("game.details".into());
        }
        if vm.hltb.is_some() || vm.hltb_checked {
            avail.insert("game.hltb".into());
        }
        if look.shown(Section::Related) && !vm.related.is_empty() {
            avail.insert("game.related".into());
        }
        if focus::theme_section_shown("game.screenshots") && !self.shots.items.is_empty() {
            avail.insert("game.screenshots".into());
        }
        if focus::theme_section_shown("game.media") && self.media.has_ready() {
            avail.insert("game.media".into());
        }
        if focus::theme_section_shown("game.achievements") && self.has_achievements(&vm.key, cx) {
            avail.insert("game.achievements".into());
        }
        if focus::theme_section_shown("game.timeline")
            && (self.journal.is_for(&vm.key) || self.timeline_days(&vm.key).is_some_and(|d| !d.is_empty()))
        {
            avail.insert("game.timeline".into());
        }
        if focus::theme_section_shown("game.links") {
            avail.insert("game.links".into());
        }
        if self.lib.as_ref().is_some_and(|l| l.copies.get(&vm.key).is_some() || !l.copies.suggested(&vm.key).is_empty()) {
            avail.insert("game.copies".into());
        }
        if self.journal.is_for(&vm.key) && self.journal.data.as_ref().is_some_and(|d| d.left_off.is_some()) {
            avail.insert("game.left_off".into());
        }
        avail
    }

    /// Switches the active Focus or Drawer `<tabs>` to whichever tab hosts
    /// `widget_id` (e.g. clicking "Where I left off" opens the Timeline tab in
    /// Frosted Glass's Focus view or its Grid drawer).
    pub(super) fn focus_tab_for_widget(&mut self, widget_id: &str) {
        let target = if self.ui.grid_view { LayoutTarget::Drawer } else { LayoutTarget::Focus };
        let Some((_, tree)) = super::theme_layout::layout_of(target) else { return };
        if let Some((key, tab)) = find_tab_for_widget(&tree.root, target, widget_id) {
            self.theme_tabs.insert(key, tab);
        }
    }

    /// The Focus page for the active theme's `layouts/focus.xml`, `panel_w`
    /// wide; the app's own while no game is selected.
    pub(super) fn render_theme_focus(
        &mut self,
        drawn: &Drawn,
        tree: &LayoutTree,
        panel_w: f32,
        vw: f32,
        vh: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(vm) = self.focus.clone() else { return no_game_selected() };
        let vm = self.with_folder_rows(vm);
        // The extensions' values of this game for `ext.*`, `$ext.*` and `{ext.*}`.
        let drawn = &drawn.clone().for_game(&vm.key);
        let logo = if tree.uses_logo() { self.theme_logo(drawn, &vm.key, LOGO_W, LOGO_H, scale) } else { None };
        let mut ctx = drawn.eval_ctx();
        ctx.window_width = vw;
        ctx.is_grid = self.ui.grid_view;
        ctx.game_selected = true;
        ctx.game_installed = vm.installed;
        ctx.game_playing = vm.playing;
        ctx.game_favourite = vm.favourite;
        ctx.game_has_logo = logo.is_some();
        ctx.game_has_hero = self.theme_has_hero(&vm.key, stepped(panel_w), HERO_H, scale);
        let mut root = tree.evaluate(&ctx);
        let prefs = crate::ui::hui::slots::prefs();
        let injected = super::theme_layout::inject_ext_widgets_for(&mut root, LayoutTarget::Focus, &drawn.theme, Some(&prefs));
        let mut avail = self.available_game_widgets(&vm, cx);
        avail.extend(injected);
        let ext_widgets = self.build_ext_widgets(heronite_ext::manifest::WidgetTarget::Focus, &vm.key, cx);
        for id in ext_widgets.keys() {
            avail.insert(id.clone());
        }
        let contents = collect_with(&root, LayoutTarget::Focus, &self.theme_tabs, Some(&avail));
        let slots = measure_with(&root, panel_w, LayoutTarget::Focus, &self.theme_tabs, Some(&avail));
        let images = self.theme_game_images(drawn, &vm, &contents, panel_w, vh, scale);
        let widgets = self.theme_game_widgets(
            GameWidgets { vm: &vm, contents: &contents, slots: &slots, width: panel_w, vw, vh, scale, hero_h: HERO_H, logo },
            cx,
        );
        let on_tab = self.theme_tab_picker(cx);
        let on_scroll = self.notify_fn(cx);
        let scroll = self.focus_scroll.clone();
        let mut r = Renderer::new(drawn, LayoutTarget::Focus, &self.theme_tabs);
        r.on_tab = Some(on_tab);
        r.scroll = Some((scroll.clone(), on_scroll.clone()));
        r.widgets = widgets;
        r.ext_widgets = ext_widgets;
        r.images = images;
        r.cover_aspect = self.cover_aspect;
        r.id_prefix = "focus".into();
        r.available_widgets = Some(avail);
        let el = r.render(&root);
        div().id("theme-focus").relative().flex().flex_col().size_full().min_w_0().min_h_0().child(el).into_any_element()
    }

    /// Something that redraws the view.
    pub(super) fn notify_fn(&self, cx: &mut Context<Self>) -> Rc<dyn Fn(&mut Window, &mut App)> {
        let weak = cx.entity().downgrade();
        Rc::new(move |_, cx| {
            weak.update(cx, |_, cx| cx.notify()).ok();
        })
    }

    /// The pictures a theme's Focus or drawer layout shows of `vm`.
    pub(super) fn theme_game_images(
        &mut self,
        drawn: &Drawn,
        vm: &FocusVm,
        contents: &Contents,
        width: f32,
        vh: f32,
        scale: f32,
    ) -> HashMap<ImageSourceSpec, ImageSource> {
        let mut out = HashMap::new();
        for spec in &contents.images {
            let src = match spec {
                ImageSourceSpec::GameHero => self.drawer_art(&vm.key, stepped(width), HERO_H, scale),
                ImageSourceSpec::GameCover => {
                    self.tall_cover(&vm.cover_key, THEME_COVER_W, THEME_COVER_W * self.cover_aspect, scale, 200, false)
                }
                ImageSourceSpec::GameLogo => self.theme_logo(drawn, &vm.key, LOGO_W, LOGO_H, scale).map(|l| l.0),
                ImageSourceSpec::Theme(rel) => self.theme_picture(drawn, rel, stepped(width), vh.max(200.), scale),
            };
            if let Some(src) = src {
                out.insert(spec.clone(), src);
            }
        }
        out
    }

    /// The game widgets (`game.*`, `drawer.head`) a theme's Focus or drawer
    /// layout places, each built once and only when placed. A widget with
    /// nothing to show (no achievements, nothing written in the journal...)
    /// is left out.
    pub(super) fn theme_game_widgets<'a>(&mut self, p: GameWidgets<'a>, cx: &mut Context<Self>) -> HashMap<&'a str, AnyElement> {
        let vm = p.vm;
        let slot = |id: &str| {
            p.slots.get(id).copied().unwrap_or(Slot { w: p.width, inline: false, placed: false, styled_box: false, in_glass: false })
        };
        let mut out: HashMap<&'a str, AnyElement> = HashMap::with_capacity(p.contents.widgets.len());
        for id in &p.contents.widgets {
            let s = slot(id);
            let shown = focus::theme_section_shown(id);
            let el: Option<AnyElement> = match id.as_str() {
                "game.hero_banner" => {
                    // The texture `game.hero` pictures use too.
                    let hero = self.drawer_art(&vm.key, stepped(p.width), HERO_H, p.scale);
                    Some(
                        div()
                            .size_full()
                            .min_h(px(120.))
                            .bg(theme::ink_a(0.04))
                            .children(hero.map(|src| img(src).size_full().object_fit(ObjectFit::Cover)))
                            .into_any_element(),
                    )
                }
                "game.logo" => p.logo.clone().map(|(src, w, h)| {
                    let k = (s.w / w).min(1.);
                    img(src).flex_none().w(px(w * k)).h(px(h * k)).object_fit(ObjectFit::Contain).into_any_element()
                }),
                "game.title" => {
                    let size = (p.vw * 0.022).clamp(24.8, 32.);
                    Some(
                        div()
                            .min_w_0()
                            .font_family(theme::font_heading())
                            .text_size(px(size))
                            .line_height(px(size * 1.15))
                            .font_weight(theme::W_BOLD)
                            .text_color(theme::text_bright())
                            .line_clamp(3)
                            .child(vm.title.clone())
                            .into_any_element(),
                    )
                }
                "game.meta_line" => (!vm.meta_line.is_empty()).then(|| {
                    div().min_w_0().text_size(px(13.)).text_color(theme::ink_a(0.8)).child(vm.meta_line.clone()).into_any_element()
                }),
                "game.cover" => {
                    let w = s.width_or(THEME_COVER_W);
                    let h = w * self.cover_aspect;
                    let cover = self.tall_cover(&vm.cover_key, THEME_COVER_W, THEME_COVER_W * self.cover_aspect, p.scale, 200, false);
                    let r = theme::r_tile();
                    Some(
                        div()
                            .flex_none()
                            .when(s.inline, |d| d.w(px(w)))
                            .when(!s.inline, |d| d.w_full())
                            .h(px(h))
                            .rounded(px(r))
                            .bg(theme::ink_a(0.06))
                            .children(cover.map(|src| img(src).size_full().rounded(px(r)).object_fit(ObjectFit::Cover)))
                            .into_any_element(),
                    )
                }
                "game.play_button" => {
                    let epic = self.epic_focus(&self.acting_key(&vm.key), vm.installed, cx);
                    Some(sized(self.play_area(vm, epic, cx), s, 260.))
                }
                "game.status_picker" => Some(sized(div().flex().child(self.status_picker(vm, p.vh, cx)), s, 200.)),
                "game.action_buttons" => Some(self.action_buttons(vm, cx).into_any_element()),
                "game.rating" => Some(self.rating_row(&vm.key, cx).when(!s.inline, |d| d.w_full()).into_any_element()),
                "game.quick_facts" => Some(focus::with_bare_panels(s.styled_box, || self.facts_card(vm, cx).w_full().into_any_element())),
                "game.left_column" => {
                    let epic = self.epic_focus(&self.acting_key(&vm.key), vm.installed, cx);
                    let narrow = s.w < 200.;
                    let left_w = if narrow { 0. } else { s.w.min(320.) };
                    let lay = focus::Layout { narrow, left_w, stacked: true, main_w: s.w, side_w: s.w, offset: 0. };
                    Some(self.focus_left(vm, &lay, epic, p.scale, p.vh, cx))
                }
                "game.left_off" => self.left_off_card(&vm.key, cx),
                "game.copies" => focus::with_bare_panels(s.styled_box, || self.copies_card(&vm.key, cx).map(IntoElement::into_any_element)),
                "game.screenshots" if shown => focus::with_bare_panels(s.styled_box, || self.screenshots_section(cx)),
                "game.timeline" if shown => focus::with_bare_panels(s.styled_box, || self.timeline_section(&vm.key, s.w, p.scale, cx)),
                "game.achievements" if shown => {
                    focus::with_bare_panels(s.styled_box, || self.focus_extras(&vm.key, p.scale, cx).achievements)
                }
                "game.media" if shown => focus::with_bare_panels(s.styled_box, || self.store_media_section(s.w, p.scale, cx)),
                "game.links" if shown => focus::with_bare_panels(s.styled_box, || self.links_section(&vm.key, cx)),
                "drawer.head" => Some(self.drawer_head(vm, s.w, p.hero_h, p.scale, cx).into_any_element()),
                "game.open_page_button" => Some(
                    div()
                        .flex()
                        .justify_center()
                        .child(
                            button("theme-open-page", ButtonKind::Glass, tr!("Open game page"))
                                .on_click(cx.listener(|this, _, _, cx| this.set_grid_view(false, cx))),
                        )
                        .into_any_element(),
                ),
                // Built together below.
                _ => None,
            };
            if let Some(el) = el {
                out.insert(id.as_str(), el);
            }
        }
        let wanted = |id: &str| p.contents.has(id);
        if ["game.overview", "game.details", "game.hltb", "game.related"].iter().any(|id| wanted(id)) {
            let overview_w = slot("game.overview").w;
            let covers = if wanted("game.related") { self.focus_covers(vm, p.scale) } else { HashMap::new() };
            let html_images = if wanted("game.overview") { self.focus_html_images(vm, overview_w, p.scale) } else { HashMap::new() };
            let parts = focus::theme_parts(
                focus::PartsProps {
                    vm,
                    cover_for: Rc::new(move |k| covers.get(k).cloned()),
                    html_images: Rc::new(move |u| html_images.get(u).cloned()),
                    overview_w,
                    details_w: slot("game.details").w,
                    active_facets: self.active_facets(),
                    related_ui: self.facts.related.clone(),
                    details_ui: self.details_ui(cx),
                },
                self.focus_actions(cx),
                wanted,
                |id| slot(id).styled_box,
            );
            for (id, el) in [
                ("game.overview", parts.overview),
                ("game.details", parts.details),
                ("game.hltb", parts.hltb),
                ("game.related", parts.related),
            ] {
                if let Some(el) = el {
                    out.insert(id, el);
                }
            }
        }
        // A widget that fills its place in a column gets that width in px.
        // Left to stretch, the layout engine measures everything in it
        // (wrapped chips, text, nested rows) again and again to find its
        // width: a page of sections took 100 to 450 ms a frame that way, and
        // takes a few with the width given.
        for (id, el) in out.iter_mut() {
            let Some(s) = p.slots.get(*id).copied().filter(|s| !s.inline && !s.placed && s.w > 0.) else { continue };
            let placed = std::mem::replace(el, div().into_any_element());
            *el = div().flex().flex_col().min_w_0().w(px(s.w)).child(placed).into_any_element();
        }
        out
    }

    pub(super) fn render_focus_panel(&mut self, vw: f32, vh: f32, list_w: f32, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let active_facets = self.active_facets();
        let Some(vm) = self.focus.clone() else { return no_game_selected() };
        let vm = self.with_folder_rows(vm);
        let covers = self.focus_covers(&vm, scale);
        let html_images = self.focus_html_images(&vm, focus::main_column_width(vw - list_w), scale);
        let lay = focus::layout(vw - list_w);
        // The store's progress and Update of the copy Play acts on (`vm.installed` is its).
        let epic_focus = self.epic_focus(&self.acting_key(&vm.key), vm.installed, cx);
        let left = self.focus_left(&vm, &lay, epic_focus, scale, vh, cx);
        let screenshots = self.screenshots_section(cx);
        let timeline = self.timeline_section(&vm.key, lay.main_w, scale, cx);
        let mut focus_extras = self.focus_extras(&vm.key, scale, cx);
        focus_extras.media = self.store_media_section(lay.main_w, scale, cx);
        let links = self.links_section(&vm.key, cx);
        // The extensions' widgets: sections of their own, placed among the
        // page's (not tied to "Links", off by default). By id, as Settings
        // lists those never placed.
        let mut ext_sections: Vec<_> = self
            .build_ext_widgets(heronite_ext::manifest::WidgetTarget::Focus, &vm.key, cx)
            .into_iter()
            .map(|(id, part)| (id, focus::ext_section(part)))
            .collect();
        ext_sections.sort_by(|a, b| a.0.cmp(&b.0));
        focus_extras.links = links;
        focus_extras.ext_sections = ext_sections;
        focus::focus_panel(
            focus::FocusProps {
                vm,
                cover_for: Rc::new(move |k| covers.get(k).cloned()),
                html_images: Rc::new(move |u| html_images.get(u).cloned()),
                scroll: self.focus_scroll.clone(),
                viewport_w: vw,
                panel_w: vw - list_w,
                active_facets,
                left,
                screenshots,
                timeline,
                extras: focus_extras,
                related_ui: self.facts.related.clone(),
                details_ui: self.details_ui(cx),
            },
            self.focus_actions(cx),
        )
    }

    /// The rows of Details opened with "+N" and how wide a chip's text is
    /// (from the font's advances; chips are short, one line, no shaping).
    pub(super) fn details_ui(&self, cx: &mut Context<Self>) -> focus::DetailsUi {
        let text = cx.text_system().clone();
        let font_id = text.resolve_font(&font(theme::font_body()));
        let measure: focus::MeasureChip = Rc::new(move |s| {
            let w: f32 = s.chars().map(|c| text.advance(font_id, px(12.), c).map_or(7., |a| a.width / px(1.))).sum();
            // Rounding of the laid-out text.
            w + 1.
        });
        focus::DetailsUi {
            open: self.facts.details_open.clone(),
            measure,
            titles: self.facts.titles,
            hidden: self.ui.detail_rows_hidden.clone(),
            overview_open: self.facts.overview_open,
        }
    }

    /// The filters set by facet, for the Details chips.
    pub(super) fn active_facets(&self) -> Vec<(&'static str, SharedString)> {
        heronite_data::collection::FACET_KINDS
            .iter()
            .flat_map(|k| self.ui.facet_filters.get(*k).iter().map(|v| (k.as_str(), SharedString::from(v.clone()))))
            .collect()
    }

    /// The section titles that are menus, into the view.
    pub(super) fn on_title(&self, cx: &mut Context<Self>) -> focus::OnTitle {
        let weak = cx.entity().downgrade();
        Rc::new(move |action, _, cx| {
            weak.update(cx, |this, cx| this.on_title_action(action, cx)).ok();
        })
    }

    /// Callbacks of the details into the view (focus panel and grid drawer).
    pub(super) fn focus_actions(&self, cx: &mut Context<Self>) -> focus::FocusActions {
        let weak = cx.entity().downgrade();
        let (w1, w2, w3, w4, w5, w6) = (weak.clone(), weak.clone(), weak.clone(), weak.clone(), weak.clone(), weak);
        focus::FocusActions {
            on_scroll: Box::new(cx.listener(|_, _: &(), _, cx| cx.notify()).into_fn()),
            on_facet: Rc::new(move |f, v, _, cx| {
                w1.update(cx, |this, cx| {
                    this.toggle_facet(f, &v);
                    cx.notify();
                })
                .ok();
            }),
            on_select: Rc::new(move |k, _, cx| {
                w2.update(cx, |this, cx| {
                    this.select(k, true);
                    this.reveal_selected();
                    cx.notify();
                })
                .ok();
            }),
            on_open_folder: Rc::new(move |path, _, cx| {
                w3.update(cx, |this, cx| this.open_folder(path.to_string().into(), cx)).ok();
            }),
            on_expand_detail: Rc::new(move |label, _, cx| {
                w5.update(cx, |this, cx| {
                    this.facts.details_open.push(label);
                    cx.notify();
                })
                .ok();
            }),
            on_overview: {
                let weak = cx.entity().downgrade();
                Rc::new(move |open, _, cx| {
                    weak.update(cx, |this, cx| {
                        this.facts.overview_open = open;
                        cx.notify();
                    })
                    .ok();
                })
            },
            on_related: Rc::new(move |related, _, cx| {
                w4.update(cx, |this, cx| {
                    this.facts.related = related;
                    cx.notify();
                })
                .ok();
            }),
            on_hltb: Rc::new(move |action, window, cx| {
                w6.update(cx, |this, cx| this.on_hltb_action(action, window, cx)).ok();
            }),
            on_title: self.on_title(cx),
        }
    }

    /// Details with the folders found on disk (install, or emulator + ROM)
    /// after "Playtime".
    pub(super) fn with_folder_rows(&self, mut vm: super::vm::FocusVm) -> super::vm::FocusVm {
        let measured = |kind: super::open_links::FolderKind| {
            self.facts.folder_size.as_ref().filter(|(k, _)| *k == kind).map(|(_, size)| SharedString::from(size.clone()))
        };
        let rows = self.facts.folders.iter().enumerate().map(|(i, (kind, path))| super::vm::DetailRow {
            field: super::vm::DetailField::Folders,
            label: kind.label().into(),
            value: super::vm::DetailValue::Folder {
                path: path.to_string_lossy().into_owned().into(),
                size: match kind {
                    super::open_links::FolderKind::Install => vm.install_size.clone().or_else(|| measured(*kind)),
                    _ => measured(*kind),
                },
            },
            split: i == 0,
        });
        let at = vm.details.iter().position(|r| r.label.as_ref() == tr!("Playtime")).map_or(vm.details.len(), |i| i + 1);
        vm.details.splice(at..at, rows.collect::<Vec<_>>());
        vm
    }

    /// Covers of the related games (the game's own is in the left column).
    pub(super) fn focus_covers(&mut self, vm: &super::vm::FocusVm, scale: f32) -> HashMap<SharedString, ImageSource> {
        let mut covers: HashMap<SharedString, ImageSource> = HashMap::new();
        let whole = super::whole_cover::on();
        for g in &vm.related {
            for c in &g.games {
                if let Some(src) = self.tall_cover(&c.cover_key, focus::RELATED_COVER_W, focus::RELATED_COVER_H, scale, 50, whole) {
                    covers.insert(c.cover_key.clone(), src);
                }
            }
        }
        covers
    }

    /// Images inside the overview HTML, by URL, sized for a `column` wide text.
    pub(super) fn focus_html_images(&mut self, vm: &super::vm::FocusVm, column: f32, scale: f32) -> HashMap<String, ImageSource> {
        let mut html_images: HashMap<String, ImageSource> = HashMap::new();
        let Some(blocks) = vm.overview_html.as_ref() else { return html_images };
        for b in blocks.iter() {
            if let html::Block::Image { url, width, height } = b {
                let (w, h) = focus::html_image_size(*width, *height, column);
                let (pw, ph) = ((w * scale).round() as u32, (h * scale).round() as u32);
                let id: SharedString = format!("h:{url}:{pw}x{ph}").into();
                let chain = vec![ImageRef::Url(url.clone())];
                if let Some(img) = self.images.get_or_request(&id, || chain, pw, ph, Variant::Cover, 20) {
                    html_images.insert(url.clone(), ImageSource::Render(img));
                }
            }
        }
        html_images
    }
}

/// The Focus page with no game selected.
fn no_game_selected() -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(15.2))
        .text_color(theme::ink_a(0.52))
        .child(tr!("No game selected"))
        .into_any_element()
}

/// The draggable scrollbar of a page that scrolls with `scroll`.
pub(super) fn page_scrollbar(
    id: &'static str,
    scroll: &ScrollHandle,
    on_scroll: Rc<dyn Fn(&mut Window, &mut App)>,
) -> Option<Stateful<Div>> {
    crate::ui::scrollbar_draggable(
        id,
        scroll.offset().y,
        scroll.max_offset().y,
        scroll.bounds().size.height,
        {
            let scroll = scroll.clone();
            move |distance, window, cx| {
                scroll.set_offset(point(px(0.), px(-distance)));
                on_scroll(window, cx);
            }
        },
        None,
    )
}

trait IntoFn {
    fn into_fn(self) -> Box<dyn Fn(&mut Window, &mut App)>;
}

impl<F: Fn(&(), &mut Window, &mut App) + 'static> IntoFn for F {
    fn into_fn(self) -> Box<dyn Fn(&mut Window, &mut App)> {
        Box::new(move |w, cx| self(&(), w, cx))
    }
}
