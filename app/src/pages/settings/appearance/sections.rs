//! "Game sections": the order and visibility of the blocks of a game's page.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{Block, DlcView, ExtSections, Section};
use heronite_i18n::tr;

use super::set_look;
use super::SettingsPage;
use crate::icons::Icon;
use crate::pages::settings::metadata::DragGhost;
use crate::theme;
use crate::ui::controls::{icon_button, row, tabs, toggle, toggle_row, with_sub_rows};
use crate::ui::dropdown::{menu_item, menu_panel};
use crate::ui::icon;

/// A section being dragged to another place.
struct SectionDrag {
    block: Block,
    from: usize,
    name: SharedString,
}

/// The installed extensions' sections: id, name and whose it is.
pub(crate) fn ext_section_labels() -> Vec<(String, String, String)> {
    use heronite_ext::manifest::WidgetTarget;
    let mut out: Vec<(String, String, String)> = Vec::new();
    for m in crate::ui::hui::cached_manifests() {
        for w in m
            .contributes
            .widgets
            .iter()
            .filter(|w| w.replaces.is_none() && w.targets.iter().any(|t| matches!(t, WidgetTarget::Focus | WidgetTarget::Drawer)))
        {
            let (_, id) = crate::ui::hui::contribution_slot(crate::ui::hui::Contribution::Widget(WidgetTarget::Focus), &m.id, &w.id);
            if !out.iter().any(|(x, _, _)| *x == id) {
                out.push((id, w.label.clone().unwrap_or_else(|| m.name.clone()), m.name.clone()));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Places the extensions' sections, applies it and saves it (its own key of
/// `appearance.json`).
fn set_ext_sections(d: &mut SettingsPage, ext: ExtSections, cx: &mut Context<SettingsPage>) {
    theme::set_ext_sections(ext.clone());
    let app = d.ctx.app.clone();
    cx.background_spawn(async move {
        if let Err(err) = ext.save(&app) {
            log::warn!("saving appearance.json: {err:#}");
        }
    })
    .detach();
}

pub(crate) fn section_label(s: Section) -> &'static str {
    match s {
        Section::Screenshots => tr!("Screenshots"),
        Section::Overview => tr!("Overview"),
        Section::Details => tr!("Details"),
        Section::Dlc => tr!("DLC"),
        Section::Hltb => tr!("How Long To Beat"),
        Section::Achievements => tr!("Achievements"),
        Section::Timeline => tr!("Timeline"),
        Section::Related => tr!("Related games"),
        Section::Media => tr!("Store media"),
        Section::Links => tr!("Links"),
    }
}

/// How "DLC" shows, as a quiet word by the arrows that opens its two choices.
fn dlc_view_picker(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> AnyElement {
    let now = d.appearance.ui.dlc_view;
    let label = |view: DlcView| match view {
        DlcView::Line => tr!("One line"),
        DlcView::Card => tr!("Full card"),
    };
    let word = div()
        .id("sec-dlc-view")
        .flex()
        .items_center()
        .gap(px(2.))
        .text_size(px(12.))
        .text_color(theme::text_dim())
        .cursor_pointer()
        .hover(|s| s.text_color(theme::text_primary()))
        .child(label(now))
        .child(icon(Icon::ExpandMore, px(14.), theme::text_dim()))
        .on_click(cx.listener(|d, _, _, cx| {
            d.appearance.dlc_open = true;
            cx.notify();
        }));
    let menu = d.appearance.dlc_open.then(|| {
        let mut menu = menu_panel(130.);
        for view in DlcView::ALL.iter().copied() {
            menu = menu.child(
                menu_item(SharedString::from(format!("sec-dlc-{}", view.as_str())), view == now)
                    .text_size(px(13.))
                    .child(label(view))
                    .on_click(cx.listener(move |d, _, _, cx| {
                        d.appearance.dlc_open = false;
                        set_look(d, cx, |a| a.dlc_view = view);
                    })),
            );
        }
        let catcher = div().id("sec-dlc-catcher").w(px(20000.)).h(px(20000.)).occlude().on_mouse_down(
            MouseButton::Left,
            cx.listener(|d, _, _, cx| {
                d.appearance.dlc_open = false;
                cx.notify();
            }),
        );
        div()
            .absolute()
            .top(px(22.))
            .right_0()
            .child(deferred(anchored().position(point(px(0.), px(0.))).child(catcher)).with_priority(39))
            .child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .snap_to_window_with_margin(px(8.))
                        .child(div().occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu)),
                )
                .with_priority(40),
            )
    });
    div().relative().flex_none().child(word).children(menu).into_any_element()
}

const VIDEO_CACHE_SIZES: [u32; 5] = [0, 25, 50, 100, 250];

/// Under "Store media": videos, screenshots or both.
fn media_kinds_row(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> AnyElement {
    use heronite_data::settings::StoreMediaKinds;
    let items = [
        (StoreMediaKinds::Both, tr!("Both")),
        (StoreMediaKinds::Videos, tr!("Videos")),
        (StoreMediaKinds::Screenshots, tr!("Screenshots")),
    ];
    let this = cx.entity();
    let pick = tabs("store-media-kinds", &items, d.settings.store_media_kinds, move |kinds, _, cx| {
        this.update(cx, |d, cx| {
            let res = heronite_data::settings::save_store_media_kinds(&d.ctx.data_paths, kinds);
            d.saved(res, cx);
        })
    });
    div().pl(px(20.)).child(row(tr!("Show"), Some(tr!("The store's trailers, its screenshots, or both.")), pick)).into_any_element()
}

/// Under "Store media": whether the first trailer plays by itself.
fn autoplay_row(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> AnyElement {
    let on = d.settings.video_autoplay;
    div()
        .pl(px(20.))
        .child(
            toggle_row(
                "video-autoplay",
                tr!("Autoplay trailers"),
                Some(tr!("The selected game's first trailer starts on its own, muted. Trailers always start muted: turn the sound on from their controls.")),
                on,
            )
            .on_click(cx.listener(move |d, _, _, cx| {
                let res = heronite_data::settings::save_video_autoplay(&d.ctx.data_paths, !on);
                d.saved(res, cx);
            })),
        )
        .into_any_element()
}

/// Under "Store media": how much of the trailers stays on this PC.
fn video_cache_row(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> AnyElement {
    let now = d.settings.video_cache_limit_mb;
    let labels: Vec<(u32, String)> =
        VIDEO_CACHE_SIZES.iter().map(|mb| (*mb, if *mb == 0 { tr!("None").to_string() } else { format!("{mb} MB") })).collect();
    let this = cx.entity();
    let pick = tabs("video-cache", &labels, now, move |mb, _, cx| {
        this.update(cx, |d, cx| {
            let res = heronite_data::settings::save_video_cache_limit(&d.ctx.data_paths, mb);
            d.saved(res, cx);
            let app = d.ctx.app.clone();
            cx.background_spawn(async move { crate::collection::store_media::trim_kept(&app, mb) }).detach();
        })
    });
    div()
        .pl(px(20.))
        .child(row(
            tr!("Video cache"),
            Some(tr!(
                "The first seconds of the trailers of the installed games you visit, so they start at once. Trailers are never downloaded whole: the rest streams while they play."
            )),
            pick,
        ))
        .into_any_element()
}

/// Moves `block` by `delta` places among the page's own sections and the
/// extensions' (`ids`), and saves the order.
fn move_block(d: &mut SettingsPage, ids: &[String], block: &Block, delta: i32, cx: &mut Context<SettingsPage>) {
    let (own, ext) = theme::ext_sections().moved(&theme::appearance().sections, ids, block, delta);
    set_ext_sections(d, ext, cx);
    set_look(d, cx, |a| a.sections = own);
}

fn toggle_block(d: &mut SettingsPage, block: &Block, cx: &mut Context<SettingsPage>) {
    match block {
        Block::Own(section) => set_look(d, cx, |a| a.sections = a.sections.toggled(*section)),
        Block::Ext(id) => {
            set_ext_sections(d, theme::ext_sections().toggled(id), cx);
            set_look(d, cx, |_| {});
        }
    }
}

/// The sections of a game's page, its own and the installed extensions'
/// (their widgets), in one order: dragged or moved with the arrows.
pub(super) fn game_sections(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> AnyElement {
    let title = row(
        tr!("Game sections"),
        Some(tr!("Order and visibility of the blocks of a game's page and of the grid's panel. Drag to change the order.")),
        div(),
    )
    .into_any_element();
    let sections = d.appearance.ui.sections;
    let ext = ext_section_labels();
    let ids: Vec<String> = ext.iter().map(|(id, _, _)| id.clone()).collect();
    let places = theme::ext_sections();
    let blocks = places.blocks(&sections, &ids);
    let count = blocks.len();
    let mut rows = Vec::new();
    for (i, block) in blocks.into_iter().enumerate() {
        let (key, label, from, shown) = match &block {
            Block::Own(section) => (section.as_str().to_owned(), section_label(*section).to_owned(), None, sections.shown(*section)),
            Block::Ext(id) => {
                let (_, label, ext_name) = ext.iter().find(|(x, _, _)| x == id).cloned().unwrap_or_default();
                (id.clone(), label, Some(ext_name), !places.hidden(id))
            }
        };
        let mut extras = Vec::new();
        if block == Block::Own(Section::Media) && shown {
            extras.push(media_kinds_row(d, cx));
            if d.settings.store_media_kinds.videos() {
                extras.push(autoplay_row(d, cx));
                extras.push(video_cache_row(d, cx));
            }
        }
        let picker = (block == Block::Own(Section::Dlc) && shown).then(|| dlc_view_picker(d, cx));
        let line = section_row(&block, i, count, &ids, key.clone(), label, from, shown, picker, cx);
        let ids = ids.clone();
        rows.push(
            div()
                .id(SharedString::from(format!("sec-{key}")))
                .flex()
                .flex_col()
                // Room for the line that shows where a dragged section lands.
                .border_y_2()
                .border_color(transparent_black())
                .drag_over::<SectionDrag>(move |s, drag, _, _| {
                    // It takes this row's place: above it coming from below, below it coming from above.
                    match drag.from.cmp(&i) {
                        std::cmp::Ordering::Greater => s.border_color(theme::accent()).border_b_0().pb(px(2.)),
                        std::cmp::Ordering::Less => s.border_color(theme::accent()).border_t_0().pt(px(2.)),
                        std::cmp::Ordering::Equal => s,
                    }
                })
                .on_drop(cx.listener(move |d, drag: &SectionDrag, _, cx| {
                    if drag.from != i {
                        move_block(d, &ids, &drag.block, i as i32 - drag.from as i32, cx);
                    }
                }))
                .child(line)
                .children(extras.into_iter().map(|r| div().border_t_1().border_color(theme::row_separator()).child(r)))
                .into_any_element(),
        );
    }
    with_sub_rows(title, rows)
}

/// One section: its handle, name, what it adds (`extra`), arrows and switch.
fn section_row(
    block: &Block,
    i: usize,
    count: usize,
    ids: &[String],
    key: String,
    label: String,
    from: Option<String>,
    shown: bool,
    extra: Option<AnyElement>,
    cx: &mut Context<SettingsPage>,
) -> Stateful<Div> {
    let arrow = |dir: &'static str, ic: Icon, delta: i32, enabled: bool| {
        let (block, ids) = (block.clone(), ids.to_vec());
        icon_button(SharedString::from(format!("sec-{key}-{dir}")), ic, 18., enabled)
            .when(enabled, |b| b.on_click(cx.listener(move |d, _, _, cx| move_block(d, &ids, &block, delta, cx))))
    };
    let (up, down) = (arrow("up", Icon::ArrowUpward, -1, i > 0), arrow("down", Icon::ArrowDownward, 1, i + 1 < count));
    let switched = block.clone();
    let drag = SectionDrag { block: block.clone(), from: i, name: label.clone().into() };
    let name = div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(14.))
        .text_color(if shown { theme::text_primary().into() } else { theme::ink_a(0.4) })
        .child(label)
        .children(from.map(|name| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.))
                .text_color(theme::text_dim())
                .child(icon(Icon::Extension, px(13.), theme::text_dim()))
                .child(name)
        }));
    div()
        .id(SharedString::from(format!("sec-{key}-row")))
        .flex()
        .items_center()
        .gap(px(8.))
        .py(px(4.))
        .rounded(px(theme::R_ITEM))
        .cursor(CursorStyle::OpenHand)
        .hover(|s| s.bg(theme::ink_a(0.04)))
        .on_drag(drag, |d, _, _, cx| cx.new(|_| DragGhost(d.name.clone())))
        .child(icon(Icon::DragIndicator, px(18.), theme::ink_a(0.3)))
        .child(name)
        .children(extra)
        .child(up)
        .child(down)
        .child(
            toggle(SharedString::from(format!("sec-{key}-shown")), shown, false)
                .on_click(cx.listener(move |d, _, _, cx| toggle_block(d, &switched, cx))),
        )
}
