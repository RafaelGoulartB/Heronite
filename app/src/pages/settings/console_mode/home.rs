//! The section's first view: the themes as cards with their pictures (the
//! built-in ones, the installed ones others made, the user's, and "Create a
//! new theme"), the theme in use with a few quick changes next to its live
//! picture, and the startup options of this PC (not part of a theme).

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{presets, store, BackgroundSource, ConsoleTheme, GamePage, Layout};
use heronite_i18n::{tr, trn};

use super::preview::{self, Art};
use super::{card_rows, column_width, form, SettingsPage, Shown, View};
use crate::console::theme_rows::{self, Arg, Card, Command, StoreOp, PACKAGE};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, caption, card, card_box, icon_button, icon_button_sm, ButtonKind};
use crate::ui::fields::meta_text;
use crate::ui::icon;

/// The options the "Quick changes" list offers, in its order: the ones that
/// change the look most and need no knowledge of the layouts, and the
/// navigation sounds (their volume only while they are on).
const QUICK: [&str; 12] = [
    "interface.accent",
    "tiles.shape",
    "tiles.size",
    "tiles.corners",
    "background.source",
    "background.dim",
    "background.blur",
    "interface.font",
    "controls.hints",
    "interface.scale",
    "controls.sounds",
    "controls.sound_volume",
];

/// The sections of Spotlight's game page, offered in "Quick changes" while
/// the theme has a Spotlight tab or the Showcase game page.
const QUICK_SPOTLIGHT: [&str; 7] = [
    "layouts.spotlight_sections.media",
    "layouts.spotlight_sections.screenshots",
    "layouts.spotlight_sections.about",
    "layouts.spotlight_sections.achievements",
    "layouts.spotlight_sections.details",
    "layouts.spotlight_sections.related",
    "layouts.spotlight_cards",
];

/// "Spotlight: media" → "Media": the heading above says Spotlight already
/// (`:` or the French ` :` ends the prefix in every language).
fn without_layout_prefix(label: &str) -> String {
    let rest = label.split_once(':').map_or(label, |(_, r)| r).trim();
    let mut c = rest.chars();
    match c.next() {
        Some(first) => first.to_uppercase().chain(c).collect(),
        None => label.to_string(),
    }
}

const GAP: f32 = 14.;
/// Between the cards of the gallery.
const TILE_GAP: f32 = 12.;
/// Corner radius of the pictures.
pub(super) const PIC_R: f32 = 10.;

/// What the views need to know about the theme in use.
pub(super) struct Status {
    pub theme: ConsoleTheme,
    pub based_on: String,
    pub edited: bool,
    /// The saved theme it is based on.
    pub own: Option<ConsoleTheme>,
    /// The name of the theme it started from (`None` once that was deleted).
    pub base_name: Option<String>,
    /// It started from an installed theme (a package).
    pub installed: bool,
    pub saved: Vec<ConsoleTheme>,
}

impl Status {
    pub fn of(d: &SettingsPage) -> Option<Self> {
        let s = d.console_mode.as_ref()?;
        let (p, saved) = (&s.theme.prefs, &s.theme.data.saved);
        let base = theme_rows::base_theme(p, &s.theme.data);
        Some(Self {
            theme: p.theme.clone(),
            based_on: p.based_on.clone(),
            edited: theme_rows::is_edited(p, &s.theme.data),
            own: theme_rows::based_on_saved(p, saved).cloned(),
            installed: p.based_on.starts_with(PACKAGE) && base.is_some(),
            base_name: base.map(|b| shown_name(&b)),
            saved: saved.clone(),
        })
    }

    /// The name to show for the theme in use.
    pub fn name(&self) -> String {
        self.base_name.clone().unwrap_or_else(|| tr!("Customised").into())
    }

    /// Its changes are kept nowhere else: picking another theme loses them.
    pub fn unsaved(&self) -> bool {
        self.edited
    }
}

/// A theme's name as shown (the built-in names are translated).
pub(super) fn shown_name(t: &ConsoleTheme) -> String {
    if presets::by_id(&t.id).is_some() {
        tr(&t.name).to_string()
    } else {
        t.name.clone()
    }
}

fn description(t: &ConsoleTheme) -> String {
    if presets::by_id(&t.id).is_some() {
        tr(&t.description).to_string()
    } else {
        t.description.clone()
    }
}

/// "2 tabs · Shelves, Grid": what the theme's screens are.
pub(super) fn tabs_line(t: &ConsoleTheme) -> String {
    let mut layouts: Vec<&str> = Vec::new();
    for tab in &t.tabs {
        let name = tr(theme_rows::layout_name(tab.layout));
        if !layouts.contains(&name) {
            layouts.push(name);
        }
    }
    let n = t.tabs.len();
    tr!("{tabs} · {layouts}", tabs = trn!(n, "{n} tab", "{n} tabs", n = n), layouts = layouts.join(", "))
}

/// The picture of `t`, `w` px wide.
pub(super) fn picture(d: &mut SettingsPage, t: &ConsoleTheme, w: f32, window: &Window) -> Div {
    let scale = window.scale_factor();
    let Some(s) = d.console_mode.as_mut() else { return div() };
    let mut art = Art { samples: &s.samples, covers: s.covers.as_mut(), scale };
    preview::picture(t, w, PIC_R, &mut art)
}

/// The picture of one screen of `t`, `w` px wide.
pub(super) fn draw(d: &mut SettingsPage, t: &ConsoleTheme, shown: Shown, w: f32, window: &Window) -> Div {
    let scale = window.scale_factor();
    let Some(s) = d.console_mode.as_mut() else { return div() };
    let mut art = Art { samples: &s.samples, covers: s.covers.as_mut(), scale };
    let screen = match shown {
        Shown::Tab(i) => preview::Screen::Tab(i),
        Shown::GamePage => preview::Screen::GamePage,
        Shown::Menu => preview::Screen::Menu,
    };
    preview::screen(t, screen, w, PIC_R, &mut art)
}

/// A small picture of the image file (or web address) `path`.
pub(super) fn file_thumb(d: &mut SettingsPage, path: &str, w: f32, h: f32, window: &Window) -> Div {
    let scale = window.scale_factor();
    let src = d
        .console_mode
        .as_mut()
        .and_then(|s| s.covers.as_mut())
        .filter(|_| !path.trim().is_empty())
        .and_then(|c| c.get_file(std::path::Path::new(path.trim()), w, h, scale));
    div()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .rounded(px(6.))
        .overflow_hidden()
        .bg(theme::ink_a(0.06))
        .border_1()
        .border_color(theme::card_border())
        .flex()
        .items_center()
        .justify_center()
        .child(match src {
            Some(src) => img(src).size_full().object_fit(ObjectFit::Cover).into_any_element(),
            None => icon(Icon::Image, px(16.), theme::text_dim()).into_any_element(),
        })
}

/// Saves a copy of `t` with the user's themes, named "<name> (copy)"; the
/// theme in use does not change.
fn duplicate(d: &mut SettingsPage, t: ConsoleTheme, cx: &mut Context<SettingsPage>) {
    let app = d.ctx.app.clone();
    let mut copy = t;
    copy.name = tr!("{name} (copy)", name = shown_name(&copy));
    copy.id.clear();
    if presets::by_id(&copy.id).is_none() && copy.author == "Heronite" {
        copy.author.clear();
    }
    cx.spawn(async move |this, cx| {
        let res = cx.background_spawn(async move { store::save(&app, &copy).map(|t| (t, store::list(&app))) }).await;
        this.update(cx, |d, cx| {
            match res {
                Ok((t, list)) => {
                    if let Some(s) = d.console_mode.as_mut() {
                        s.theme.data.saved = list;
                        s.theme.notice = Some((tr!("“{name}” is with your themes.", name = t.name), false));
                    }
                }
                Err(e) => d.error = Some(format!("{e:#}").into()),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// Exports `t` (any theme, in use or not) to a file the user picks.
fn export(t: ConsoleTheme, cx: &mut Context<SettingsPage>) {
    let name = theme_rows::export_name(&t);
    let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| std::path::PathBuf::from("."));
    let rx = cx.prompt_for_new_path(&dir, Some(&name));
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(path))) = rx.await else { return };
        let res = cx.background_spawn({
            let path = path.clone();
            async move { store::export(&t, &path) }
        });
        let res = res.await;
        this.update(cx, |d, cx| {
            if let Some(s) = d.console_mode.as_mut() {
                s.theme.notice = Some(match res {
                    Ok(()) => (tr!("Exported to {path}", path = path.display()), false),
                    Err(e) => (format!("{e:#}"), true),
                });
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// Picks the theme `id`, or asks first when that would lose changes.
pub(super) fn pick(d: &mut SettingsPage, id: &str, cx: &mut Context<SettingsPage>) {
    let Some(st) = Status::of(d) else { return };
    if st.based_on == id && !st.edited {
        return;
    }
    if st.unsaved() {
        if let Some(s) = d.console_mode.as_mut() {
            s.pending = Some(id.to_string());
        }
        cx.notify();
        return;
    }
    theme_rows::change(d, &Command::new("theme.use", Arg::Pick(id.to_string())), cx);
}

/// Opens New theme, starting from the theme in use (or what it is based on
/// when unchanged).
pub(super) fn open_create(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let Some(st) = Status::of(d) else { return };
    let Some(s) = d.console_mode.as_mut() else { return };
    s.view = View::Create;
    s.pending = None;
    s.start_from = (!st.edited && !st.based_on.is_empty()).then(|| st.based_on.clone());
    s.theme.notice = None;
    s.details_of = None;
    for input in [&s.name, &s.author, &s.description, &s.version] {
        input.update(cx, |i, cx| i.set_value("", window, cx));
    }
    cx.notify();
}

pub(super) fn render(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) -> Div {
    let Some(st) = Status::of(d) else { return div() };
    let col_w = column_width(window);
    div()
        .flex()
        .flex_col()
        .child(themes(d, &st, col_w, window, cx))
        .child(in_use(d, &st, col_w, window, cx))
        .child(super::cards(d, &[Card::Appearance], window, cx).0)
        .child(startup(d, window, cx))
}

/// Which themes the gallery shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(in crate::pages::settings) enum Gallery {
    #[default]
    All,
    BuiltIn,
    Installed,
    Yours,
}

/// Where a theme of the gallery comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    BuiltIn,
    /// A package someone made, installed.
    Installed,
    Yours,
}

/// A card of the gallery: the key that picks it (`package:<id>` for an
/// installed theme), and its preview file when it has one.
struct Entry {
    key: String,
    theme: ConsoleTheme,
    kind: Kind,
    preview: Option<std::path::PathBuf>,
}

/// One more of the gallery's cards is cut off at the right edge: there are more.
const CARDS_IN_VIEW: f32 = 3.3;
/// How long the gallery takes to slide to another page.
const SLIDE: std::time::Duration = std::time::Duration::from_millis(280);

/// The gallery sliding to another page (an arrow or a dot): the row's
/// offset goes from `from` to `to` (px, negative) on an ease-out curve. The
/// page asks for frames only while one runs; the wheel and swipes cancel it.
#[derive(Clone, Copy, Debug)]
pub(in crate::pages::settings) struct Slide {
    from: f32,
    to: f32,
    start: std::time::Instant,
}

/// The slide shared by the row's handlers and the render that steps it.
pub(in crate::pages::settings) type SlideCell = std::rc::Rc<std::cell::Cell<Option<Slide>>>;

/// Moves the row to `x` (px, negative): a slide when animations are on.
fn slide_to(scroll: &ScrollHandle, cell: &SlideCell, x: f32) {
    let from = f32::from(scroll.offset().x);
    if (from - x).abs() < 0.5 {
        return;
    }
    if theme::animations() {
        cell.set(Some(Slide { from, to: x, start: std::time::Instant::now() }));
    } else {
        cell.set(None);
        scroll.set_offset(point(px(x), scroll.offset().y));
    }
}

/// One frame of the slide running, if any; asks for the next frame until it ends.
fn step_slide(scroll: &ScrollHandle, cell: &SlideCell, window: &mut Window) {
    let Some(s) = cell.get() else { return };
    let t = (s.start.elapsed().as_secs_f32() / SLIDE.as_secs_f32()).min(1.);
    let eased = 1. - (1. - t).powi(3);
    scroll.set_offset(point(px(s.from + (s.to - s.from) * eased), scroll.offset().y));
    if t < 1. {
        window.request_animation_frame();
    } else {
        cell.set(None);
    }
}

fn themes(d: &mut SettingsPage, st: &Status, col_w: f32, window: &mut Window, cx: &mut Context<SettingsPage>) -> Stateful<Div> {
    let card_w = ((col_w - 2. * TILE_GAP) / CARDS_IN_VIEW).clamp(200., 300.).floor();
    let Some(s) = d.console_mode.as_ref() else { return div().id("cm-themes") };
    let (pending, confirm) = (s.pending.clone(), s.confirm_delete.clone());
    let (filter, scroll, reveal, sliding) = (s.gallery_filter, s.gallery.clone(), s.reveal, s.slide.clone());
    step_slide(&scroll, &sliding, window);

    let yours_n = st.saved.len();
    let installed = s.theme.data.installed.clone();
    let installed_n = installed.len();
    let filter = match filter {
        Gallery::Yours if yours_n == 0 => Gallery::All,
        Gallery::Installed if installed_n == 0 => Gallery::All,
        f => f,
    };
    let shows = |k: Gallery| filter == Gallery::All || filter == k;
    let mut list: Vec<Entry> = Vec::new();
    if shows(Gallery::BuiltIn) {
        list.extend(presets::all().into_iter().map(|t| Entry { key: t.id.clone(), theme: t, kind: Kind::BuiltIn, preview: None }));
    }
    if shows(Gallery::Installed) {
        list.extend(installed.iter().map(|l| Entry {
            key: theme_rows::package_key(l),
            theme: l.theme.clone(),
            kind: Kind::Installed,
            preview: Some(l.preview.clone()).filter(|p| p.is_file()),
        }));
    }
    if shows(Gallery::Yours) {
        // The user's own first in "All" would hide the built-in ones a new user looks for.
        list.extend(st.saved.iter().cloned().map(|t| Entry { key: t.id.clone(), theme: t, kind: Kind::Yours, preview: None }));
    }
    if reveal {
        // Opened, or another filter: the theme in use comes into view.
        if let Some(i) = list.iter().position(|e| e.key == st.based_on) {
            scroll.scroll_to_item(i);
        }
        if let Some(s) = d.console_mode.as_mut() {
            s.reveal = false;
        }
    }
    let mut row = div()
        .id("cm-gallery")
        .flex()
        .gap(px(TILE_GAP))
        .pb(px(6.))
        .overflow_x_scroll()
        // Sideways swipes only; the wheel goes through `slide` below.
        .restrict_scroll_to_axis()
        .track_scroll(&scroll)
        .on_scroll_wheel({
            let (scroll, sliding) = (scroll.clone(), sliding.clone());
            move |ev, window, cx| {
                // The hand takes over from a slide.
                sliding.set(None);
                let d = ev.delta.pixel_delta(window.line_height());
                if d.y.abs() > d.x.abs() {
                    if slide(&scroll, d.y) {
                        cx.stop_propagation();
                        window.refresh();
                    }
                } else {
                    // A sideways swipe moves the row itself: the dots follow.
                    window.refresh();
                }
            }
        });
    for e in list {
        let current = e.key == st.based_on;
        let deleting = confirm.as_deref() == Some(e.key.as_str());
        // An installed theme's own picture shows what its author meant; the
        // live one stands in when it has none.
        let pic = match &e.preview {
            Some(path) => super::packages::picture(d, Some(path), card_w - 12., window),
            None => picture(d, &e.theme, card_w - 12., window),
        };
        row = row.child(theme_card(e, current, current && st.edited, deleting, pic, card_w, cx));
    }

    let pages = Pages::of(&scroll, card_w + TILE_GAP, col_w);
    let import = icon_button_sm("cm-import", ButtonKind::Ghost, Icon::Download, tr!("Import…"), true, {
        let entity = cx.entity().downgrade();
        move |_, _, cx| {
            entity.update(cx, |_, cx| super::import::choose(cx)).ok();
        }
    })
    .tooltip(crate::ui::tooltip(tr!("Choose a theme file, or drop one on the themes.")));
    let more = icon_button_sm("cm-get-more", ButtonKind::Ghost, Icon::Storefront, tr!("Get more themes"), true, {
        let entity = cx.entity().downgrade();
        move |_, _, cx| {
            entity.update(cx, super::packages::open_online).ok();
        }
    })
    .tooltip(crate::ui::tooltip(tr!("Console themes others made, to install.")));
    let create = icon_button_sm("cm-theme-create", ButtonKind::Glass, Icon::Add, tr!("New theme"), true, {
        let entity = cx.entity().downgrade();
        move |_, window, cx| {
            entity.update(cx, |d, cx| open_create(d, window, cx)).ok();
        }
    })
    .tooltip(crate::ui::tooltip(tr!(
        "Start from any theme and change everything: tabs, layouts, covers, background, colours and controls."
    )));

    let mut filters = vec![(Gallery::All, tr!("All").to_string()), (Gallery::BuiltIn, tr!("Built-in").to_string())];
    if installed_n > 0 {
        filters.push((Gallery::Installed, tr!("Installed ({n})", n = installed_n)));
    }
    if yours_n > 0 {
        filters.push((Gallery::Yours, tr!("Yours ({n})", n = yours_n)));
    }
    let mut pills = div().flex().items_center().gap(px(4.));
    for (i, (g, label)) in filters.into_iter().enumerate() {
        let on = g == filter;
        pills = pills.child(
            div()
                .id(SharedString::from(format!("cm-gallery-filter-{i}")))
                .px(px(10.))
                .py(px(3.))
                .rounded_full()
                .text_size(px(12.))
                .cursor_pointer()
                .when(on, |d| d.bg(theme::accent_tint()).text_color(theme::text_primary()))
                .when(!on, |d| d.text_color(theme::text_muted()).hover(|s| s.bg(theme::ink_a(0.06))))
                .child(label)
                .on_click(cx.listener(move |d, _, _, cx| {
                    if let Some(s) = d.console_mode.as_mut() {
                        s.gallery_filter = g;
                        s.reveal = true;
                        s.slide.set(None);
                        s.gallery.set_offset(point(px(0.), px(0.)));
                    }
                    cx.notify();
                })),
        );
    }
    let bar = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.))
        .px(px(6.))
        .pb(px(8.))
        .child(div().text_size(px(12.)).text_color(theme::text_muted()).child(tr!("Themes")))
        .child(pills)
        .child(div().flex_1())
        .children(pages.map(|p| p.arrows(&scroll, &sliding)))
        .child(create)
        .child(import)
        .child(more);
    let importing = super::import::render(d, st, col_w, window, cx);
    let installing = super::packages::render_installing(d, st, col_w, window, cx);
    div()
        .id("cm-themes")
        .flex()
        .flex_col()
        .rounded(px(theme::R_CARD))
        .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(theme::accent_alpha(0.06)))
        .on_drop(cx.listener(|d, paths: &ExternalPaths, _, cx| {
            // A package someone made (its file, its folder or its
            // console-theme.json), else a theme file.
            if let Some(p) = paths.paths().iter().find(|p| super::packages::is_package(p)) {
                super::packages::read(d, p.clone(), cx);
            } else if let Some(p) = paths.paths().iter().find(|p| p.extension().is_some_and(|x| x == "json")) {
                super::import::read(d, p.clone(), cx);
            }
        }))
        .child(bar)
        .children(installing)
        .children(importing)
        .children(pending.map(|id| pending_banner(st, &id, cx)))
        .child(row)
        .children(pages.map(|p| p.dots(&scroll, &sliding)))
}

/// Moves the gallery by `delta` (negative: towards its end), within its
/// bounds; false when it could not move (already at that end).
fn slide(scroll: &ScrollHandle, delta: Pixels) -> bool {
    let (offset, max) = (scroll.offset(), scroll.max_offset().x);
    let x = (offset.x + delta).clamp(-max, px(0.));
    if x == offset.x {
        return false;
    }
    scroll.set_offset(point(x, offset.y));
    true
}

/// The gallery seen as pages of the cards that fit across it, for the
/// arrows and the dots; `None` while every card fits (known from the last
/// frame).
#[derive(Clone, Copy)]
struct Pages {
    /// Pixels of one page.
    step: f32,
    count: usize,
    /// How far the row can move, px.
    max: f32,
    at: f32,
}

impl Pages {
    fn of(scroll: &ScrollHandle, card: f32, view_w: f32) -> Option<Self> {
        let max = f32::from(scroll.max_offset().x);
        if max <= 0.5 {
            return None;
        }
        let step = (((view_w + TILE_GAP) / card).floor().max(1.)) * card;
        let at = -f32::from(scroll.offset().x);
        Some(Self { step, count: 1 + (max / step).ceil() as usize, max, at })
    }

    /// Where the row is, in pages (`1.5`: halfway from the second page to the
    /// third). The last page is the end of the row, however short.
    fn position(&self) -> f32 {
        let before_last = (self.count - 2) as f32 * self.step;
        if self.at <= before_last {
            self.at / self.step
        } else {
            (self.count - 2) as f32 + (self.at - before_last) / (self.max - before_last).max(1.)
        }
    }

    fn current(&self) -> usize {
        (self.position().round().max(0.) as usize).min(self.count - 1)
    }

    fn offset_of(&self, page: usize) -> f32 {
        -(page as f32 * self.step).min(self.max)
    }

    /// ‹ › of the title, a page each; the one at an end is dimmed.
    fn arrows(&self, scroll: &ScrollHandle, sliding: &SlideCell) -> Div {
        // From where a slide is going, so quick presses add up.
        let target = sliding.get().map_or(self.at, |s| -s.to);
        let page = Pages { at: target, ..*self }.current();
        let arrow = |id: &'static str, ic: Icon, to: Option<usize>| {
            let (scroll, sliding, x) = (scroll.clone(), sliding.clone(), to.map(|p| self.offset_of(p)));
            icon_button(id, ic, 18., to.is_some()).on_click(move |_, window, _| {
                if let Some(x) = x {
                    slide_to(&scroll, &sliding, x);
                    window.refresh();
                }
            })
        };
        let prev = (target > 0.5).then(|| page.saturating_sub(1));
        let next = (target < self.max - 0.5).then(|| (page + 1).min(self.count - 1));
        div().flex().gap(px(2.)).child(arrow("cm-gallery-prev", Icon::ChevronLeft, prev)).child(arrow(
            "cm-gallery-next",
            Icon::ChevronRight,
            next,
        ))
    }

    /// A dot per page under the row; the one of the page in view is a longer
    /// accent pill, and while the row moves the pill flows from dot to dot
    /// (its share of each comes from the row's position). A click goes to
    /// that page.
    fn dots(&self, scroll: &ScrollHandle, sliding: &SlideCell) -> Div {
        let pos = self.position();
        let mut row = div().flex().justify_center().items_center().gap(px(6.)).pt(px(8.));
        for i in 0..self.count {
            let w = (1. - (pos - i as f32).abs()).clamp(0., 1.);
            let (scroll, sliding, x) = (scroll.clone(), sliding.clone(), self.offset_of(i));
            row = row.child(
                div()
                    .id(SharedString::from(format!("cm-gallery-page-{i}")))
                    // A bigger target than the dot itself.
                    .p(px(4.))
                    .cursor_pointer()
                    .on_click(move |_, window, _| {
                        slide_to(&scroll, &sliding, x);
                        window.refresh();
                    })
                    .child(
                        div()
                            .h(px(6.))
                            .w(px(6. + 14. * w))
                            .rounded_full()
                            .bg(if w > 0.01 { Hsla::from(theme::accent_alpha(0.3 + 0.7 * w)) } else { theme::ink_a(0.22) })
                            .when(w < 0.5, |d| d.hover(|s| s.bg(theme::ink_a(0.4)))),
                    ),
            );
        }
        row
    }
}

/// "Your changes are not saved": shown when a theme is clicked while the
/// one in use has changes.
fn pending_banner(st: &Status, id: &str, cx: &mut Context<SettingsPage>) -> Div {
    let id = id.to_string();
    card_box()
        .mb(px(GAP))
        .py(px(12.))
        .gap(px(10.))
        .border_color(theme::accent_alpha(0.6))
        .child(
            div().flex().items_center().gap(px(10.)).child(icon(Icon::Warning, px(18.), theme::accent())).child(
                div()
                    .flex_1()
                    .text_size(px(14.))
                    .text_color(theme::text_primary())
                    .child(tr!("Your changes to “{name}” are not saved. Another theme replaces them.", name = st.name())),
            ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(button_sm("cm-pending-save", ButtonKind::Primary, tr!("Save them as a theme")).on_click(cx.listener(
                    |d, _, window, cx| {
                        open_create(d, window, cx);
                        if let Some(s) = d.console_mode.as_mut() {
                            s.start_from = None;
                        }
                    },
                )))
                .child(button_sm("cm-pending-switch", ButtonKind::Danger, tr!("Switch anyway")).on_click(cx.listener(
                    move |d, _, _, cx| {
                        if let Some(s) = d.console_mode.as_mut() {
                            s.pending = None;
                        }
                        theme_rows::change(d, &Command::new("theme.use", Arg::Pick(id.clone())), cx);
                    },
                )))
                .child(button_sm("cm-pending-cancel", ButtonKind::Ghost, tr!("Keep my changes")).on_click(cx.listener(|d, _, _, cx| {
                    if let Some(s) = d.console_mode.as_mut() {
                        s.pending = None;
                    }
                    cx.notify();
                }))),
        )
}

pub(super) fn pill(text: impl Into<SharedString>, strong: bool) -> Div {
    div()
        .flex_none()
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .text_size(px(11.))
        .when(strong, |d| d.bg(theme::accent()).text_color(theme::on_accent()).font_weight(theme::W_BOLD))
        .when(!strong, |d| d.bg(theme::ink_a(0.08)).text_color(theme::text_muted()))
        .child(text.into())
}

fn theme_card(e: Entry, current: bool, changed: bool, deleting: bool, pic: Div, w: f32, cx: &mut Context<SettingsPage>) -> Stateful<Div> {
    let Entry { key, theme: t, kind, .. } = e;
    let yours = kind == Kind::Yours;
    // The element ids: a package's key has a colon.
    let slug = key.replace(':', "-");
    let id = key.clone();
    let name = shown_name(&t);
    let about = description(&t);
    let by = (kind != Kind::BuiltIn && !t.author.is_empty()).then(|| tr!("by {author}", author = t.author.clone()));
    let mut badges = div().flex().items_center().gap(px(6.));
    if current {
        badges = badges.child(pill(tr!("In use"), true));
    }
    if changed {
        badges = badges.child(pill(tr!("Changed"), false));
    } else if yours && !current {
        badges = badges.child(pill(tr!("Yours"), false));
    }
    // Over the picture: what can be done with the theme besides using it.
    let group = SharedString::from(format!("cm-theme-card-{slug}"));
    let tool = |key: &str, ic: Icon, tip: &'static str| {
        div()
            .id(SharedString::from(format!("cm-theme-{slug}-{key}")))
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme::black_a(0.55))
            .cursor_pointer()
            .hover(|s| s.bg(theme::black_a(0.85)))
            .tooltip(crate::ui::tooltip(tip))
            .child(icon(ic, px(13.), theme::white_a(0.9)))
    };
    // Shown under the pointer only: the small pictures stay clear.
    let mut tools = div().absolute().top(px(10.)).right(px(10.)).flex().gap(px(4.)).invisible().group_hover(group.clone(), |s| s.visible());
    if yours {
        let id = id.clone();
        tools = tools.child(tool("edit", Icon::Edit, tr!("Edit")).on_click(cx.listener(move |d, _, window, cx| {
            cx.stop_propagation();
            // The theme in use opens as it is, changes and all.
            if d.console_mode.as_ref().is_some_and(|s| s.theme.prefs.based_on == id) {
                super::editor::open(d, window, cx);
                return;
            }
            pick(d, &id, cx);
            if d.console_mode.as_ref().is_some_and(|s| s.pending.is_none()) {
                super::editor::open(d, window, cx);
            }
        })));
    }
    let copy = t.clone();
    tools = tools.child(tool("copy", Icon::ContentCopy, tr!("Make a copy")).on_click(cx.listener(move |d, _, _, cx| {
        cx.stop_propagation();
        duplicate(d, copy.clone(), cx);
    })));
    let shared = t.clone();
    tools = tools.child(tool("export", Icon::OpenInNew, tr!("Export…")).on_click(cx.listener(move |_, _, _, cx| {
        cx.stop_propagation();
        export(shared.clone(), cx);
    })));
    if kind != Kind::BuiltIn {
        let id = id.clone();
        let (ic, tip) = if yours { (Icon::DeleteOutline, tr!("Delete")) } else { (Icon::DeleteOutline, tr!("Uninstall")) };
        tools = tools.child(tool("delete", ic, tip).on_click(cx.listener(move |d, _, _, cx| {
            cx.stop_propagation();
            if let Some(s) = d.console_mode.as_mut() {
                s.confirm_delete = Some(id.clone());
            }
            cx.notify();
        })));
    }
    let footer = if deleting {
        let id = id.clone();
        let (question, yes) = if yours {
            (tr!("Delete “{name}”?", name = name.clone()), tr!("Delete it"))
        } else {
            (tr!("Uninstall “{name}”?", name = name.clone()), tr!("Uninstall"))
        };
        // Its picture goes with its folder: console mode goes back to the default look.
        let note = (kind == Kind::Installed && current).then(|| {
            div()
                .w_full()
                .text_size(px(11.5))
                .line_height(px(15.))
                .text_color(theme::text_dim())
                .child(tr!("It is in use: console mode goes back to Heronite's own look."))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(div().w_full().text_size(px(12.5)).text_color(theme::text_primary()).child(question))
            .children(note)
            .child(button_sm(SharedString::from(format!("cm-theme-{slug}-delete-yes")), ButtonKind::Danger, yes).on_click(cx.listener(
                move |d, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(s) = d.console_mode.as_mut() {
                        s.confirm_delete = None;
                    }
                    match id.strip_prefix(PACKAGE) {
                        Some(pkg) => super::packages::uninstall(d, pkg, cx),
                        None => theme_rows::store_op(d, StoreOp::DeleteSaved(id.clone()), window, cx),
                    }
                },
            )))
            .child(button_sm(SharedString::from(format!("cm-theme-{slug}-delete-no")), ButtonKind::Ghost, tr!("Cancel")).on_click(
                cx.listener(|d, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(s) = d.console_mode.as_mut() {
                        s.confirm_delete = None;
                    }
                    cx.notify();
                }),
            ))
            .into_any_element()
    } else {
        // Two lines; the whole description, the screens and the author in the tooltip.
        let tip =
            [Some(about.clone()), Some(tabs_line(&t)), by].into_iter().flatten().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("\n");
        div()
            .id(SharedString::from(format!("cm-theme-{slug}-about")))
            .text_size(px(11.5))
            .line_height(px(15.))
            .h(px(30.))
            .text_color(theme::text_dim())
            .line_clamp(2)
            .tooltip(crate::ui::tooltip(tip))
            .child(if about.is_empty() { tabs_line(&t) } else { about })
            .into_any_element()
    };
    div()
        .id(group.clone())
        .group(group)
        .relative()
        .flex()
        .flex_col()
        .gap(px(8.))
        .w(px(w))
        .flex_none()
        .p(px(6.))
        .pb(px(10.))
        .rounded(px(theme::R_TILE))
        .border_1()
        .border_color(if current { theme::accent().into() } else { theme::card_border() })
        .bg(if current { theme::accent_tint() } else { theme::card_fill() })
        .cursor_pointer()
        .hover(|s| s.border_color(theme::accent_alpha(0.7)))
        .on_click(cx.listener(move |d, _, _, cx| {
            if d.console_mode.as_ref().is_some_and(|s| s.confirm_delete.is_some()) {
                return;
            }
            pick(d, &id, cx);
        }))
        .child(pic)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .px(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(20.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(theme::font_heading())
                                .font_weight(theme::W_BOLD)
                                .text_size(px(13.5))
                                .text_color(theme::text_primary())
                                .child(name),
                        )
                        .child(badges),
                )
                .child(footer),
        )
        .child(tools)
}

/// The theme in use: its live picture and actions, the quick changes beside.
fn in_use(d: &mut SettingsPage, st: &Status, col_w: f32, window: &mut Window, cx: &mut Context<SettingsPage>) -> Div {
    let wide = col_w >= 700.;
    let pic_w = if wide { (col_w * 0.46).floor() } else { col_w - 34. };
    let pic = picture(d, &st.theme, pic_w, window);
    let notice = d.console_mode.as_ref().and_then(|s| s.theme.notice.clone());

    let status = match (&st.own, st.edited, &st.base_name) {
        (Some(_), false, _) => tr!("Your theme, saved on this PC.").to_string(),
        (Some(_), true, _) => tr!("Changed since it was saved.").to_string(),
        (None, false, Some(_)) if st.installed => tr!("An installed theme. Change it here, or make a copy of your own.").to_string(),
        (None, false, Some(_)) => tr!("A built-in theme. Change it here, or make a copy of your own.").to_string(),
        (None, true, Some(b)) => tr!("Changed from {name}. Save it as a theme to keep these changes.", name = b.clone()),
        (None, _, None) => tr!("Not saved as a theme.").to_string(),
    };
    let mut actions = div().flex().flex_wrap().items_center().gap(px(8.)).child(icon_button_sm(
        "cm-all-options",
        ButtonKind::Primary,
        Icon::Tune,
        tr!("All options"),
        true,
        {
            let entity = cx.entity().downgrade();
            move |_, window, cx| {
                entity.update(cx, |d, cx| super::editor::open(d, window, cx)).ok();
            }
        },
    ));
    if st.edited {
        actions = match &st.own {
            Some(t) => actions.child(
                button_sm("cm-save", ButtonKind::Glass, tr!("Save to “{name}”", name = t.name.clone()))
                    .on_click(cx.listener(|d, _, window, cx| theme_rows::store_op(d, StoreOp::Save, window, cx))),
            ),
            None => actions.child(button_sm("cm-save-as", ButtonKind::Glass, tr!("Save as a theme…")).on_click(cx.listener(
                |d, _, window, cx| {
                    open_create(d, window, cx);
                    if let Some(s) = d.console_mode.as_mut() {
                        s.start_from = None;
                    }
                },
            ))),
        };
        if st.base_name.is_some() {
            actions = actions.child(
                button_sm("cm-revert", ButtonKind::Ghost, tr!("Undo changes"))
                    .on_click(cx.listener(|d, _, _, cx| theme_rows::run_press(d, "theme.revert", cx))),
            );
        }
    }
    let notice_line = notice.map(|(text, error)| {
        div().text_size(px(12.5)).text_color(if error { theme::danger_text() } else { theme::text_muted() }).child(text)
    });
    let left = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .flex_none()
        .w(px(pic_w))
        .child(pic)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .font_family(theme::font_heading())
                        .font_weight(theme::W_BOLD)
                        .text_size(px(17.))
                        .text_color(theme::text_primary())
                        .truncate()
                        .child(st.name()),
                )
                .when(st.edited, |d| d.child(pill(tr!("Changed"), false))),
        )
        .child(meta_text(status))
        .child(actions)
        .children(notice_line);
    let right = quick_changes(d, window, cx);
    let body = if wide {
        div().flex().items_start().gap(px(22.)).child(left).child(div().flex_1().min_w_0().child(right))
    } else {
        div().flex().flex_col().gap(px(16.)).child(left).child(right)
    };
    div().flex().flex_col().child(caption(tr!("The theme in use"))).child(card_box().p(px(16.)).child(body))
}

/// The [`QUICK`] options, each with its label beside its control and a ↺
/// while it differs from the theme it started from.
fn quick_changes(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) -> Div {
    let Some(s) = d.console_mode.as_ref() else { return div() };
    let all = theme_rows::all_rows(&s.theme.ctx());
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(div().text_size(px(14.)).text_color(theme::text_primary()).font_weight(theme::W_500).child(tr!("Quick changes")))
        .child(div().pb(px(6.)).child(meta_text(tr!("The changes everyone makes. They show in console mode at once."))));
    for id in QUICK {
        let Some(r) = all.iter().find(|r| r.id.as_ref() == id) else { continue };
        // The volume is disabled while the sounds are off: it only shows then.
        if id == "controls.sound_volume" && !r.enabled {
            continue;
        }
        let control = if id == "interface.accent" {
            Some(super::colours::accent_dots(d, r, 26., cx).into_any_element())
        } else {
            form::control_in(d, r, 22, window, cx)
        };
        let Some(control) = control else { continue };
        let reset = form::reset_button(d, id, cx);
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .min_h(px(40.))
                .child(div().w(px(104.)).flex_none().text_size(px(13.)).text_color(theme::text_muted()).child(r.label.clone()))
                .child(div().flex_1().min_w_0().flex().items_center().gap(px(6.)).child(control).children(reset)),
        );
        if id == "interface.accent" {
            if let Some(p) = super::colours::open_picker_of(d, id, window, cx) {
                col = col.child(div().pl(px(116.)).pb(px(8.)).child(div().w(px(280.)).child(p)));
            }
        }
        // "Your own picture" asks for the picture right there.
        let own = d.console_mode.as_ref().is_some_and(|s| s.theme.prefs.theme.background.source == BackgroundSource::Image);
        if id == "background.source" && own {
            if let Some(r) = all.iter().find(|r| r.id.as_ref() == "background.image") {
                if let Some(c) = form::control(d, r, window, cx) {
                    col = col.child(div().pl(px(116.)).pb(px(6.)).child(c));
                }
            }
        }
    }
    // A Spotlight tab, or the Showcase game page: both show these sections.
    let spotlight = d.console_mode.as_ref().is_some_and(|s| {
        let t = &s.theme.prefs.theme;
        t.game_page == GamePage::Showcase || t.tabs.iter().any(|t| t.layout == Layout::Spotlight)
    });
    if spotlight {
        col = col.child(
            div()
                .pt(px(10.))
                .pb(px(2.))
                .text_size(px(13.))
                .text_color(theme::text_primary())
                .font_weight(theme::W_500)
                .child(tr!("Game page sections")),
        );
        for id in QUICK_SPOTLIGHT {
            let Some(r) = all.iter().find(|r| r.id.as_ref() == id) else { continue };
            let Some(control) = form::control_in(d, r, 22, window, cx) else { continue };
            let reset = form::reset_button(d, id, cx);
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(34.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .text_color(theme::text_muted())
                            .truncate()
                            .child(without_layout_prefix(&r.label)),
                    )
                    .child(div().flex_none().flex().items_center().gap(px(6.)).child(control).children(reset)),
            );
        }
    }
    col
}

fn startup(d: &mut SettingsPage, window: &mut Window, cx: &mut Context<SettingsPage>) -> Div {
    let rows = card_rows(d, Card::Startup);
    let els: Vec<AnyElement> = rows.iter().map(|r| form::option_row(d, r, window, cx)).collect();
    div()
        .flex()
        .flex_col()
        .child(caption(Card::Startup.title()))
        .child(div().px(px(6.)).pb(px(8.)).child(meta_text(tr!("Not part of a theme: these stay on this PC."))))
        .child(card(els))
}

#[cfg(test)]
mod tests {
    use super::Pages;

    #[test]
    fn a_layout_prefix_is_left_out() {
        assert_eq!(super::without_layout_prefix("Spotlight: more like this"), "More like this");
        assert_eq!(super::without_layout_prefix("À la une : médias"), "Médias");
        assert_eq!(super::without_layout_prefix("Media"), "Media");
    }

    #[test]
    fn the_row_maps_to_pages_with_a_short_last_one() {
        // Pages of 600px over a row that moves 1400px: 0, 600, 1200 and the end.
        let at = |at: f32| Pages { step: 600., count: 4, max: 1400., at };
        assert_eq!(at(0.).position(), 0.);
        assert_eq!(at(300.).position(), 0.5);
        assert_eq!(at(600.).current(), 1);
        // The short last page still takes the pill the whole way.
        assert_eq!(at(1300.).position(), 2.5);
        assert_eq!(at(1400.).current(), 3);
        assert_eq!(at(0.).offset_of(3), -1400.);
        assert_eq!(at(0.).offset_of(1), -600.);
    }
}
