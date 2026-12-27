mod arrangement;
mod description;
mod panels;
mod section_title;

pub(super) use arrangement::{block_key, Arrangement};
pub(super) use section_title::{section_title, MenuEntry, OnTitle, TitleAction, TitleMenu, TitleState};

pub use description::{description_preview, html_image_size};
pub(in crate::collection) use panels::{format_hours as hltb_hours, hltb_marker, hltb_note_text, HLTB_COLOURS};
pub(super) use panels::{RELATED_COVER_H, RELATED_COVER_W};

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

thread_local! {
    static BARE_PANELS: Cell<bool> = const { Cell::new(false) };
}

pub(in crate::collection) fn with_bare_panels<T>(bare: bool, f: impl FnOnce() -> T) -> T {
    let prev = BARE_PANELS.replace(bare);
    let out = f();
    BARE_PANELS.set(prev);
    out
}

pub(in crate::collection) fn bare_panels() -> bool {
    BARE_PANELS.with(Cell::get)
}

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{Block, ExtSections, Section};

use self::description::{plain_text, render_html};
use self::panels::{details_panel, hltb_missing_panel, hltb_panel, related_panel};
use super::vm::{DetailField, DetailRow, DetailValue, FocusVm};
use crate::icons::Icon;
use crate::theme;
use heronite_i18n::tr;

pub(super) type CoverFor = Rc<dyn Fn(&str) -> Option<ImageSource>>;
/// Width of a chip's text (`ui::chip`: 12px body font), in logical px.
pub(super) type MeasureChip = Rc<dyn Fn(&str) -> f32>;

/// What Details needs besides its rows.
#[derive(Clone)]
pub(super) struct DetailsUi {
    /// Labels of the chip rows showing every value (their "+N" was clicked).
    pub open: Vec<SharedString>,
    pub measure: MeasureChip,
    pub on_field: crate::ui::hui::OnGameField,
    /// The section pointed at and the open title menu.
    pub titles: TitleState,
    /// Keys of the rows the user turned off (`UiState::detail_rows_hidden`).
    pub hidden: BTreeSet<String>,
}

/// Widths of the focus panel's columns, in logical px.
#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    /// Everything stacked in one scrolling column (the left column becomes a row).
    pub narrow: bool,
    /// Fixed left column (cover, Play, status, rating, facts); 0 when narrow.
    pub left_w: f32,
    pub stacked: bool,
    pub main_w: f32,
    pub side_w: f32,
    pub offset: f32,
}

const LEFT_PAD: f32 = 36.;
/// Gap between the left column and the details (same as between main and side).
const CONTENT_PAD_L: f32 = COL_GAP;
const CONTENT_PAD_R: f32 = 36.;
const COL_GAP: f32 = 38.4;
const MAIN_MIN_W: f32 = 520.;
const SIDE_MIN_W: f32 = 352.;
const SIDE_MAX_W: f32 = 480.;

pub(super) fn layout(panel_w: f32) -> Layout {
    let narrow = panel_w <= 1100. - theme::LIST_COL_W_MD;
    if narrow {
        let w = panel_w - 2. * 19.2;
        return Layout { narrow, left_w: 0., stacked: true, main_w: w, side_w: w, offset: 0. };
    }
    let left_w = if panel_w >= 1400. { 264. } else { 232. };
    // `.collectionFocus__body { width: min(1480px, 100%) }`, next to the left column.
    let room = panel_w - LEFT_PAD - left_w - CONTENT_PAD_L - CONTENT_PAD_R;
    let inner_w = room.min(1480.);
    let offset = ((room - inner_w) / 2.).max(0.);
    // minmax(0,1.2fr) minmax(22rem,30rem): the side column reaches its
    // max (480) before the flexible column takes the rest.
    let side_w = (inner_w - COL_GAP).clamp(SIDE_MIN_W, SIDE_MAX_W).min(inner_w * 0.5).max(SIDE_MIN_W);
    let main_w = inner_w - side_w - COL_GAP;
    if main_w < MAIN_MIN_W {
        return Layout { narrow, left_w, stacked: true, main_w: inner_w, side_w: inner_w, offset };
    }
    Layout { narrow, left_w, stacked: false, main_w, side_w, offset }
}

/// Main-column width in logical px (for sizing description images).
pub(super) fn main_column_width(panel_w: f32) -> f32 {
    layout(panel_w).main_w
}

pub(super) struct FocusProps {
    pub vm: FocusVm,
    pub cover_for: CoverFor,
    /// Description images by URL.
    pub html_images: CoverFor,
    /// Window width, for `clamp(1.55rem, 2.2vw, 2rem)`.
    pub viewport_w: f32,
    /// Container width of the focus panel (container queries).
    pub panel_w: f32,
    pub active_facets: Vec<(&'static str, SharedString)>,
    pub scroll: ScrollHandle,
    pub left: AnyElement,
    /// "Screenshots" section (first block of the main column).
    pub screenshots: Option<AnyElement>,
    /// Sessions and screenshots by day (after the overview).
    pub timeline: Option<AnyElement>,
    /// The achievements panel.
    pub extras: FocusExtras,
    pub related_ui: RelatedUi,
    pub details_ui: DetailsUi,
}

/// Panels built outside the focus panel (see `extras.rs`).
#[derive(Default)]
pub(super) struct FocusExtras {
    /// The "Achievements" section.
    pub achievements: Option<AnyElement>,
    /// "DLC" as a section of its own.
    pub dlc: Option<AnyElement>,
    /// "Store media": the store's trailers and screenshots.
    pub media: Option<AnyElement>,
    /// "Links": the store pages and sites, as icons.
    pub links: Option<AnyElement>,
    pub ext_sections: Vec<(String, AnyElement)>,
    pub replacements: std::collections::HashMap<&'static str, AnyElement>,
    pub arrangement: Arrangement,
}

pub(super) struct FocusActions {
    pub on_scroll: Box<dyn Fn(&mut Window, &mut App)>,
    pub on_facet: Rc<dyn Fn(&'static str, SharedString, &mut Window, &mut App)>,
    pub on_select: Rc<dyn Fn(SharedString, &mut Window, &mut App)>,
    /// A folder row of Details (install, emulator, ROM): opens it in the file manager.
    pub on_open_folder: Rc<dyn Fn(SharedString, &mut Window, &mut App)>,
    /// Shows every value of a chip row of Details (by its label).
    pub on_expand_detail: Rc<dyn Fn(SharedString, &mut Window, &mut App)>,
    /// The DLC row of Details: opens the drawer with all of them.
    pub on_dlc: Rc<dyn Fn(&mut Window, &mut App)>,
    /// Picks the group of "Related games".
    pub on_related: Rc<dyn Fn(RelatedUi, &mut Window, &mut App)>,
    /// The items of "How Long To Beat"'s menu.
    pub on_hltb: OnHltb,
    /// The titles that are menus (pointed at, opened, "Edit rows…").
    pub on_title: OnTitle,
}

/// A button of the "How Long To Beat" section.
#[derive(Clone)]
pub(super) enum HltbAction {
    Open(SharedString),
    /// Search HowLongToBeat and pick the game (or "not on HowLongToBeat").
    ChangeMatch,
    Refresh,
}

type OnHltb = Rc<dyn Fn(HltbAction, &mut Window, &mut App)>;

/// "How Long To Beat": the times, or a note when HowLongToBeat has none.
fn hltb_section(vm: &FocusVm, titles: TitleState, on: &OnHltb, on_title: &OnTitle) -> Option<Div> {
    let panel = match &vm.hltb {
        Some(h) => hltb_panel(h),
        None if vm.hltb_checked => hltb_missing_panel(),
        None => return None,
    };
    let entry = |id, icon, label: &'static str, action: HltbAction, separated| {
        let on = on.clone();
        MenuEntry { id, icon, label: label.into(), run: Rc::new(move |w: &mut Window, cx: &mut App| on(action.clone(), w, cx)), separated }
    };
    let mut entries = Vec::new();
    if let Some(link) = vm.hltb.as_ref().and_then(|h| h.link.clone()) {
        entries.push(entry("open", Icon::OpenInNew, tr!("Open on HowLongToBeat"), HltbAction::Open(link), false));
    }
    entries.push(entry("match", Icon::Edit, tr!("Change match…"), HltbAction::ChangeMatch, false));
    if vm.hltb.is_some() {
        entries.push(entry("refresh", Icon::Refresh, tr!("Refresh"), HltbAction::Refresh, true));
    }
    let title = section_title(TitleMenu::Hltb, tr!("How Long To Beat"), titles, entries, on_title);
    Some(div().flex().flex_col().child(hover_section("focus-hltb", TitleMenu::Hltb, on_title).child(title).child(panel)))
}

/// "Details": the rows the user keeps on; its title opens "Edit rows…".
fn details_section(details: Div, titles: TitleState, on_title: &OnTitle) -> Div {
    let (edit, custom) = (on_title.clone(), on_title.clone());
    let entries = vec![
        MenuEntry {
            id: "edit",
            icon: Icon::Edit,
            label: tr!("Edit rows…").into(),
            run: Rc::new(move |w: &mut Window, cx: &mut App| edit(TitleAction::EditDetails, w, cx)),
            separated: false,
        },
        MenuEntry {
            id: "custom",
            icon: Icon::ListAlt,
            label: tr!("Custom fields…").into(),
            run: Rc::new(move |w: &mut Window, cx: &mut App| custom(TitleAction::CustomFields, w, cx)),
            separated: false,
        },
    ];
    let title = section_title(TitleMenu::Details, tr!("Details"), titles, entries, on_title);
    div().flex().flex_col().child(hover_section("focus-details", TitleMenu::Details, on_title).child(title).child(details))
}

/// A section that reports the pointer over it (its title shows the chevron).
pub(super) fn hover_section(id: &'static str, menu: TitleMenu, on_title: &OnTitle) -> Stateful<Div> {
    let on = on_title.clone();
    div().id(id).flex().flex_col().on_hover(move |hovered: &bool, window, cx| on(TitleAction::Hovered(menu, *hovered), window, cx))
}

impl DetailsUi {
    fn rows(&self, vm: &FocusVm) -> Vec<DetailRow> {
        let extra = crate::ui::hui::game_fields(&vm.key, heronite_ext::manifest::GameFieldTarget::Details);
        let extra = extra.into_iter().map(|f| (f.label.clone(), DetailValue::Extension(Box::new(f))));
        shown_rows(&vm.details, &self.hidden, extra)
    }
}

/// The visible native rows followed by one group of published fields.
fn shown_rows(
    rows: &[DetailRow],
    hidden: &BTreeSet<String>,
    extra: impl IntoIterator<Item = (SharedString, DetailValue)>,
) -> Vec<DetailRow> {
    let mut shown: Vec<DetailRow> = rows.iter().filter(|r| !hidden.contains(r.key().as_ref())).cloned().collect();
    for (i, (label, value)) in extra.into_iter().enumerate() {
        shown.push(DetailRow { field: DetailField::Extension, label, value, split: i == 0 });
    }
    if let Some(first) = shown.first_mut() {
        first.split = false;
    }
    shown
}

/// What "Related games" shows of the focused game.
#[derive(Clone, Default)]
pub(super) struct RelatedUi {
    pub tab: usize,
    /// The sideways row of covers (back to its start with each group).
    pub scroll: ScrollHandle,
}

pub(in crate::collection) fn ext_section(part: super::grid::ExtWidgetPart) -> AnyElement {
    let heading = h3(part.title).when_some(part.source, |d, source| d.flex().items_center().gap(px(8.)).child(source));
    let title = if part.actions.is_empty() {
        heading
    } else {
        // Its actions at the title's right, on its line.
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .mb(px(4.))
            .child(heading.mb(px(0.)).min_w_0())
            .child(div().flex().flex_none().items_center().gap(px(2.)).mt(px(-4.)).children(part.actions))
    };
    div().flex().flex_col().min_w_0().child(title).child(panel(true).child(part.body)).into_any_element()
}

pub(super) fn h3(text: impl Into<SharedString>) -> Div {
    div()
        .mb(px(8.8))
        .font_family(theme::font_heading())
        .text_size(px(16.8))
        .line_height(px(20.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_bright())
        .child(text.into())
}

pub(super) fn small_tabs(
    id: &'static str,
    labels: &[SharedString],
    active: usize,
    on_pick: Rc<dyn Fn(usize, &mut Window, &mut App)>,
) -> Div {
    let mut bar = div().flex().flex_wrap().max_w_full().items_center().gap(px(2.)).p(px(2.)).rounded(px(12.)).bg(theme::seg_track());
    for (i, label) in labels.iter().enumerate() {
        let on = i == active;
        let pick = on_pick.clone();
        bar = bar.child(
            div()
                .id(SharedString::from(format!("{id}-{i}")))
                .px(px(10.))
                .py(px(2.))
                .rounded(px(10.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(if on { theme::text_bright() } else { Hsla::from(theme::seg_text()) })
                .when(on, |d| d.bg(theme::seg_active()))
                .when(!on, |d| d.hover(|s| s.text_color(theme::text_bright())))
                .on_click(move |_, w, cx| pick(i, w, cx))
                .child(label.clone()),
        );
    }
    bar
}

/// A section surface.
pub fn panel(facts: bool) -> Div {
    if bare_panels() {
        return div().flex().flex_col().min_w_0();
    }
    let d = div().flex().flex_col().min_w_0().overflow_hidden().border_1();
    if facts {
        d.pt(px(10.4))
            .px(px(16.))
            .pb(px(12.8))
            .rounded(px(theme::radius(12.)))
            .bg(theme::focus_card_fill(true))
            .border_color(theme::ink_a(0.1))
    } else {
        d.py(px(15.2)).px(px(16.8)).rounded(px(theme::radius(10.))).bg(theme::focus_card_fill(false)).border_color(theme::ink_a(0.07))
    }
}

pub(super) fn focus_panel(props: FocusProps, actions: FocusActions) -> AnyElement {
    let FocusProps {
        vm,
        cover_for,
        html_images,
        viewport_w,
        panel_w,
        active_facets,
        scroll,
        left,
        screenshots,
        timeline,
        extras,
        related_ui,
        details_ui,
    } = props;
    let on_scroll: Rc<dyn Fn(&mut Window, &mut App)> = Rc::from(actions.on_scroll);
    let scrollbar = crate::ui::scrollbar_draggable(
        "focus-scrollbar",
        scroll.offset().y,
        scroll.max_offset().y,
        scroll.bounds().size.height,
        {
            let (scroll, on_scroll) = (scroll.clone(), on_scroll.clone());
            move |distance, window, cx| {
                scroll.set_offset(point(px(0.), px(-distance)));
                on_scroll(window, cx);
            }
        },
        None,
    );
    let lay = layout(panel_w);
    let title_size = (viewport_w * 0.022).clamp(24.8, 32.);

    let header = header(&vm, title_size);
    let details_w = if lay.stacked { lay.main_w } else { lay.side_w };
    let rows = details_ui.rows(&vm);
    let details = details_panel(
        &rows,
        &active_facets,
        details_w,
        &details_ui,
        actions.on_facet,
        actions.on_open_folder,
        actions.on_expand_detail,
        actions.on_dlc,
    );
    let sections = Sections {
        screenshots,
        overview: overview(&vm, &html_images, main_column_width(panel_w), details_ui.titles, &actions.on_title),
        timeline,
        related: (!vm.related.is_empty())
            .then(|| related_panel(&vm.related, related_ui, &cover_for, actions.on_select, actions.on_related)),
        achievements: extras.achievements,
        dlc: extras.dlc,
        media: extras.media,
        links: extras.links,
        ext_sections: extras.ext_sections,
        replacements: extras.replacements,
        arrangement: extras.arrangement,
        details: details_section(details, details_ui.titles, &actions.on_title),
        hltb: hltb_section(&vm, details_ui.titles, &actions.on_hltb, &actions.on_title),
    };
    let body = body(&lay, sections);
    // Wide: the title sits above a fixed left column and the scrolling
    // details, so the cover, "Screenshots" and "Details" start on one line.
    let (top, scrolled_header, left_col, left_row) =
        if lay.narrow { (None, Some(header), None, Some(div().mb(px(24.)).child(left))) } else { (Some(header), None, Some(left), None) };

    let on_scroll_wheel = on_scroll.clone();
    let content_w = if lay.stacked { lay.main_w } else { lay.main_w + COL_GAP + lay.side_w };
    div()
        .id("focus")
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .children(top.map(|h| {
            div()
                .flex_none()
                .pt(px(38.4))
                .pl(px(lay.offset + LEFT_PAD))
                .pr(px(CONTENT_PAD_R))
                .child(h.max_w(px(lay.left_w + CONTENT_PAD_L + 1480.)))
        }))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .children(left_col.map(|left| {
                    div()
                        .id("focus-left")
                        .flex_none()
                        .w(px(lay.offset + lay.left_w + LEFT_PAD))
                        .h_full()
                        .overflow_y_scroll()
                        .pl(px(lay.offset + LEFT_PAD))
                        .pb(px(16.))
                        .child(left)
                }))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(
                            div()
                                .id("focus-inner")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&scroll)
                                .on_scroll_wheel(move |_, w, cx| on_scroll_wheel(w, cx))
                                .pt(px(if lay.narrow { 32. } else { 0. }))
                                .pl(px(if lay.narrow { 19.2 } else { CONTENT_PAD_L }))
                                .pr(px(if lay.narrow { 19.2 } else { CONTENT_PAD_R }))
                                .pb(px(24.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        // `layout`'s width in px, not `min(1480px, 100%)`
                                        // (see `body`).
                                        .w(px(content_w))
                                        .when(lay.narrow, |d| d.mx_auto())
                                        .children(scrolled_header)
                                        .children(left_row)
                                        .child(body),
                                ),
                        )
                        .children(scrollbar),
                ),
        )
        .into_any_element()
}

/// What [`stacked_details`] shows besides the view model.
pub(super) struct StackedProps {
    pub vm: FocusVm,
    pub cover_for: CoverFor,
    pub html_images: CoverFor,
    /// Width of the column, in logical px.
    pub width: f32,
    pub active_facets: Vec<(&'static str, SharedString)>,
    pub screenshots: Option<AnyElement>,
    pub timeline: Option<AnyElement>,
    pub extras: FocusExtras,
    pub related_ui: RelatedUi,
    pub details_ui: DetailsUi,
}

pub(super) fn stacked_details(props: StackedProps, actions: FocusActions) -> Div {
    let StackedProps { vm, cover_for, html_images, width, active_facets, screenshots, timeline, extras, related_ui, details_ui } = props;
    let lay = Layout { narrow: true, left_w: 0., stacked: true, main_w: width, side_w: width, offset: 0. };
    let rows = details_ui.rows(&vm);
    let details = details_panel(
        &rows,
        &active_facets,
        width,
        &details_ui,
        actions.on_facet,
        actions.on_open_folder,
        actions.on_expand_detail,
        actions.on_dlc,
    );
    body(
        &lay,
        Sections {
            screenshots,
            overview: overview(&vm, &html_images, width, details_ui.titles, &actions.on_title),
            timeline,
            related: (!vm.related.is_empty())
                .then(|| related_panel(&vm.related, related_ui, &cover_for, actions.on_select, actions.on_related)),
            achievements: extras.achievements,
            dlc: extras.dlc,
            media: extras.media,
            links: extras.links,
            ext_sections: extras.ext_sections,
            replacements: extras.replacements,
            arrangement: extras.arrangement,
            details: details_section(details, details_ui.titles, &actions.on_title),
            hltb: hltb_section(&vm, details_ui.titles, &actions.on_hltb, &actions.on_title),
        },
    )
}

/// What [`theme_parts`] builds the sections from.
pub(super) struct PartsProps<'a> {
    pub vm: &'a FocusVm,
    pub cover_for: CoverFor,
    pub html_images: CoverFor,
    /// Width of the overview's column (its pictures are sized for it).
    pub overview_w: f32,
    /// Width of Details' column (its chips wrap at it).
    pub details_w: f32,
    pub active_facets: Vec<(&'static str, SharedString)>,
    pub related_ui: RelatedUi,
    pub details_ui: DetailsUi,
}

/// The sections of the details a desktop theme's layout places one by one.
#[derive(Default)]
pub(super) struct ThemeParts {
    pub overview: Option<AnyElement>,
    pub details: Option<AnyElement>,
    pub hltb: Option<AnyElement>,
    pub related: Option<AnyElement>,
}

pub(super) fn theme_parts(
    p: PartsProps<'_>,
    actions: FocusActions,
    wanted: impl Fn(&str) -> bool,
    bare: impl Fn(&str) -> bool,
) -> ThemeParts {
    use crate::ui::controls::{icon_button_sm, ButtonKind};

    let look = crate::ui::hidden_parts::sections(theme::appearance().sections);
    let vm = p.vm;
    let overview = (wanted("game.overview") && look.shown(Section::Overview)).then(|| {
        with_bare_panels(bare("game.overview"), || {
            self::overview(vm, &p.html_images, p.overview_w, p.details_ui.titles, &actions.on_title)
                .when(vm.overview_html.is_none() && vm.overview.is_none(), |d| {
                    let edit = actions.on_title.clone();
                    let action = icon_button_sm(
                        "theme-description-edit",
                        ButtonKind::Glass,
                        Icon::Edit,
                        tr!("Edit description…"),
                        true,
                        move |_, w, cx| edit(TitleAction::EditDescription, w, cx),
                    );
                    d.child(action.mt(px(12.)).self_start())
                })
                .into_any_element()
        })
    });
    let details = (wanted("game.details") && look.shown(Section::Details)).then(|| {
        with_bare_panels(bare("game.details"), || {
            let rows = p.details_ui.rows(vm);
            let panel = details_panel(
                &rows,
                &p.active_facets,
                p.details_w,
                &p.details_ui,
                actions.on_facet.clone(),
                actions.on_open_folder.clone(),
                actions.on_expand_detail.clone(),
                actions.on_dlc.clone(),
            );
            details_section(panel, p.details_ui.titles, &actions.on_title).into_any_element()
        })
    });
    let hltb = (wanted("game.hltb") && look.shown(Section::Hltb))
        .then(|| with_bare_panels(bare("game.hltb"), || hltb_section(vm, p.details_ui.titles, &actions.on_hltb, &actions.on_title)))
        .flatten()
        .map(|d| {
            d.when(vm.hltb.is_none(), |d| {
                let pick = actions.on_hltb.clone();
                let action =
                    icon_button_sm("theme-hltb-match", ButtonKind::Glass, Icon::Edit, tr!("Change match…"), true, move |_, w, cx| {
                        pick(HltbAction::ChangeMatch, w, cx)
                    });
                d.child(action.mt(px(12.)).self_start())
            })
        })
        .map(IntoElement::into_any_element);
    let related = (wanted("game.related") && look.shown(Section::Related) && !vm.related.is_empty()).then(|| {
        with_bare_panels(bare("game.related"), || {
            related_panel(&vm.related, p.related_ui, &p.cover_for, actions.on_select.clone(), actions.on_related.clone()).into_any_element()
        })
    });
    ThemeParts { overview, details, hltb, related }
}

pub(super) fn theme_section_shown(id: &str) -> bool {
    let look = crate::ui::hidden_parts::sections(theme::appearance().sections);
    let section = match id {
        "game.screenshots" => Section::Screenshots,
        "game.media" => Section::Media,
        "game.timeline" => Section::Timeline,
        "game.achievements" => Section::Achievements,
        "game.links" => Section::Links,
        "game.hltb" => Section::Hltb,
        "game.dlc" => Section::Dlc,
        _ => return true,
    };
    look.shown(section)
}

/// Title and meta line.
fn header(vm: &FocusVm, title_size: f32) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .mb(px(28.))
        .child(
            div()
                .mb(px(6.4))
                .font_family(theme::font_heading())
                .text_size(px(title_size))
                .line_height(px(title_size * 1.15))
                .font_weight(theme::W_BOLD)
                .text_color(theme::text_bright())
                .child(vm.title.clone()),
        )
        .when(!vm.meta_line.is_empty(), |d| d.child(div().text_size(px(13.)).text_color(theme::ink_a(0.8)).child(vm.meta_line.clone())))
}

/// The blocks of the details, placed by [`body`].
struct Sections {
    screenshots: Option<AnyElement>,
    overview: Div,
    timeline: Option<AnyElement>,
    related: Option<Div>,
    achievements: Option<AnyElement>,
    dlc: Option<AnyElement>,
    media: Option<AnyElement>,
    links: Option<AnyElement>,
    ext_sections: Vec<(String, AnyElement)>,
    replacements: std::collections::HashMap<&'static str, AnyElement>,
    arrangement: Arrangement,
    details: Div,
    hltb: Option<Div>,
}

/// `column_w`: width the description images are sized for.
fn overview(vm: &FocusVm, html_images: &CoverFor, column_w: f32, titles: TitleState, on_title: &OnTitle) -> Div {
    let edit = on_title.clone();
    let entries = vec![MenuEntry {
        id: "edit",
        icon: Icon::Edit,
        label: tr!("Edit description…").into(),
        run: Rc::new(move |w: &mut Window, cx: &mut App| edit(TitleAction::EditDescription, w, cx)),
        separated: false,
    }];
    let title = section_title(TitleMenu::Overview, tr!("Overview"), titles, entries, on_title);
    let text = match &vm.overview_html {
        Some(blocks) => render_html(blocks, &**html_images, column_w),
        None => plain_text(vm.overview.clone().unwrap_or_else(|| tr!("No description available").into())),
    };
    div().flex().flex_col().child(hover_section("focus-overview", TitleMenu::Overview, on_title).child(title).child(text))
}

/// The page's own sections of the side column.
fn is_side(s: Section) -> bool {
    matches!(s, Section::Details | Section::Dlc | Section::Hltb | Section::Achievements | Section::Links)
}

/// Whether `block` goes to the side column when the page has two: an
/// extension's section keeps to the column of the section it follows.
pub(super) fn in_side_column(block: &Block, places: &ExtSections) -> bool {
    match block {
        Block::Own(s) => is_side(*s),
        Block::Ext(id) => places.after(id).is_some_and(is_side),
    }
}

fn body(lay: &Layout, s: Sections) -> Div {
    let Sections {
        screenshots,
        overview,
        timeline,
        related,
        achievements,
        dlc,
        media,
        links,
        ext_sections,
        mut replacements,
        arrangement,
        details,
        hltb,
    } = s;
    let look = crate::ui::hidden_parts::sections(theme::appearance().sections);
    let mut main_parts = [
        (Section::Screenshots, screenshots),
        (Section::Media, media),
        (Section::Overview, Some(replacements.remove("game.overview").unwrap_or_else(|| overview.into_any_element()))),
        (Section::Timeline, timeline),
        (Section::Related, related.map(|d| replacements.remove("game.related").unwrap_or_else(|| d.into_any_element()))),
    ];
    let mut take = |section: Section| main_parts.iter_mut().find(|(s, _)| *s == section).and_then(|(_, el)| el.take());
    let mut details =
        look.shown(Section::Details).then(|| replacements.remove("game.details").unwrap_or_else(|| details.into_any_element()));
    let mut hltb =
        hltb.filter(|_| look.shown(Section::Hltb)).map(|d| replacements.remove("game.hltb").unwrap_or_else(|| d.into_any_element()));
    let mut achievements = achievements.filter(|_| look.shown(Section::Achievements));
    let mut dlc = dlc.filter(|_| look.shown(Section::Dlc));
    let mut links = links.filter(|_| look.shown(Section::Links));
    let mut side_part = |section: Section| match section {
        Section::Details => details.take(),
        Section::Hltb => hltb.take(),
        Section::Achievements => achievements.take(),
        Section::Dlc => dlc.take(),
        Section::Links => links.take(),
        _ => None,
    };
    // The extensions' sections among the page's own, in Settings' order.
    let places = theme::ext_sections();
    let ids: Vec<String> = ext_sections.iter().map(|(id, _)| id.clone()).collect();
    let blocks = places.blocks(&look, &ids);
    let mut ext: std::collections::HashMap<String, AnyElement> = ext_sections.into_iter().filter(|(id, _)| !places.hidden(id)).collect();
    if lay.stacked {
        let mut col = div().flex().flex_col().gap(px(24.)).min_w_0();
        for block in &blocks {
            let el = match block {
                Block::Own(section) if is_side(*section) => side_part(*section),
                Block::Own(section) if look.shown(*section) => take(*section),
                Block::Own(_) => None,
                Block::Ext(id) => ext.remove(id),
            };
            col = col.children(el.map(|el| arrangement.place(block, el)));
        }
        return col;
    }
    let mut main = div().flex().flex_col().gap(px(24.)).min_w_0();
    let mut side = div().flex().flex_col().gap(px(24.)).min_w_0();
    for block in &blocks {
        let el = match block {
            Block::Own(section) if is_side(*section) => side_part(*section),
            Block::Own(section) if look.shown(*section) => take(*section),
            Block::Own(_) => None,
            Block::Ext(id) => ext.remove(id),
        };
        let el = el.map(|el| arrangement.place(block, el));
        if in_side_column(block, &places) {
            side = side.children(el);
        } else {
            main = main.children(el);
        }
    }
    // Both columns in px: a column left to stretch has everything in it
    // measured again and again to find its width, every frame.
    div().flex().items_start().gap(px(COL_GAP)).child(main.w(px(lay.main_w)).flex_none()).child(side.w(px(lay.side_w)).flex_none())
}

#[cfg(test)]
mod tests {
    use super::{layout, shown_rows, MAIN_MIN_W, SIDE_MAX_W};
    use crate::collection::vm::{DetailField, DetailRow, DetailValue};
    use crate::theme;

    #[test]
    fn game_fields_split_details_only_between_visible_groups() {
        let native = [DetailRow { field: DetailField::Notes, label: "Notes".into(), value: DetailValue::Text("abc".into()), split: true }];
        let extra = || [("Time".into(), DetailValue::Text("0".into())), ("Studio".into(), DetailValue::Text("North".into()))];
        let hidden = ["notes".to_string()].into_iter().collect();
        assert!(shown_rows(&native, &hidden, Vec::new()).is_empty());
        let alone = shown_rows(&native, &hidden, extra());
        assert!(alone.iter().all(|row| !row.split));
        let both = shown_rows(&native, &Default::default(), extra());
        assert_eq!(
            both.iter().map(|r| (r.label.as_ref(), r.split)).collect::<Vec<_>>(),
            [("Notes", false), ("Time", true), ("Studio", false)]
        );
        assert!(matches!(&both[1].value, DetailValue::Text(t) if t.as_ref() == "0"));
    }

    #[test]
    fn the_panel_width_picks_columns_stacked_or_narrow() {
        let lay = layout(1920. - theme::LIST_COL_W);
        assert!(!lay.narrow && !lay.stacked);
        assert!(lay.main_w >= MAIN_MIN_W);
        assert_eq!(lay.side_w, SIDE_MAX_W);
        let lay = layout(1600. - theme::LIST_COL_W);
        assert!(!lay.narrow && lay.stacked);
        assert_eq!(lay.left_w, 232.);
        let lay = layout(1000. - theme::LIST_COL_W_MD);
        assert!(lay.narrow && lay.stacked);
        assert_eq!(lay.left_w, 0.);
    }
}
