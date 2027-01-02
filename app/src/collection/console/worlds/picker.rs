use gpui_kit::prelude::*;
use heronite_i18n::trn;
use heronite_images::Variant;

use super::*;
use crate::console::kit::{self, u};
use crate::console::pointer::{self, Clickable};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

fn mark(axis: WorldAxis) -> Icon {
    match axis {
        WorldAxis::Systems => Icon::SportsEsports,
        WorldAxis::Genres => Icon::Palette,
    }
}

/// Keep the selection near the centre without leaving gaps at either end.
fn visible(n: usize, i: usize, slots: usize) -> std::ops::Range<usize> {
    let len = slots.min(n);
    let start = i.saturating_sub(len / 2).min(n - len);
    start..start + len
}

const STRIP_GAP: f32 = 5.;

/// Neighbours overlap by the transparent fifth of each strip, less a
/// small gap. Give the row a definite width so the arrows flank the art
/// even before the first image has loaded.
fn gallery_widths(room: f32, count: usize) -> (f32, f32) {
    let neighbours = count.saturating_sub(1) as f32;
    let gaps = neighbours * STRIP_GAP;
    let units = 1. + neighbours * 0.8;
    let strip = ((room - gaps) / units).clamp(80., 346.);
    (strip, strip * units + gaps)
}

/// The diagonal strips overlap. A click in the transparent corner belongs
/// to the visible neighbour. Beneath the artwork the label is centred.
fn strip_hit(x: f32, y: f32) -> bool {
    let left = if y >= 1. { 0.1 } else { (1. - y) * 0.2 };
    (left..=left + 0.8).contains(&x)
}

fn axis_switch(axis: WorldAxis, inside: bool) -> Div {
    if inside {
        return kit::title(by_label(axis), 26.);
    }
    div().flex().items_center().gap(u(8.)).children([WorldAxis::Systems, WorldAxis::Genres].map(|choice| {
        let on = axis == choice;
        let fill = theme::console_focus();
        let ink = if on { kit::on_fill(fill) } else { theme::text_primary() };
        div()
            .flex()
            .items_center()
            .gap(u(10.))
            .px(u(20.))
            .h(u(45.))
            .rounded_full()
            .bg(kit::well(0.65))
            .text_color(ink)
            .text_size(u(17.))
            .font_weight(theme::W_BOLD)
            .when(on, |d| d.bg(fill))
            .when(!on, |d| d.on_pads([Pad::LT]))
            .child(icon(mark(choice), u(21.), ink))
            .child(axis_label(choice))
    }))
}

fn heading(group: &Group, max_w: f32, size: f32) -> Div {
    let size = size.min(max_w / (group.name.chars().count().max(1) as f32 * 0.6)).max(26.);
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(u(8.))
        .max_w(u(max_w))
        .on_pads([Pad::A])
        .child(kit::title(group.name.clone(), size).max_w_full().truncate())
        .child(
            div()
                .flex()
                .items_center()
                .gap(u(16.))
                .text_size(u(20.))
                .text_color(kit::ink(0.87))
                .child(trn!(group.count, "{n} game", "{n} games"))
                .child(div().w(u(1.)).h(u(18.)).bg(kit::ink(0.36)))
                .child(div().flex().items_center().gap(u(4.)).font_weight(theme::W_BOLD).child(tr!("Open")).child(icon(
                    Icon::ChevronRight,
                    u(22.),
                    theme::text_primary(),
                ))),
        )
}

fn arrow(left: bool) -> Div {
    let (ic, pad) = if left { (Icon::ChevronLeft, Pad::Left) } else { (Icon::ChevronRight, Pad::Right) };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(u(40.))
        .rounded_full()
        .bg(kit::well(0.6))
        .child(icon(ic, u(26.), theme::text_primary()))
        .on_pads([pad])
}

fn panorama(groups: &[Group], i: usize, room: f32) -> Div {
    let range = visible(groups.len(), i, ((room / 196.) as usize).clamp(1, 7));
    let w = (room / range.len() as f32 - 10.).clamp(64., 290.);
    div().flex().items_center().gap(u(10.)).children(range.map(|j| {
        let on = i == j;
        let fill = theme::console_focus();
        div()
            .flex()
            .flex_col()
            .justify_center()
            .gap(u(5.))
            .w(u(w))
            .h(u(82.))
            .px(u(18.))
            .rounded(u(12.))
            .bg(kit::well(0.82))
            .text_color(theme::text_primary())
            .when(on, |d| d.bg(fill).text_color(kit::on_fill(fill)))
            .on_pads(pointer::focus_or_activate(pointer::along(i, j, Pad::Left, Pad::Right)))
            .child(div().truncate().text_size(u(18.)).font_weight(theme::W_BOLD).child(groups[j].name.clone()))
            .child(div().truncate().text_size(u(14.)).opacity(0.83).child(trn!(groups[j].count, "{n} game", "{n} games")))
    }))
}

impl CollectionView {
    pub(in crate::collection::console) fn world_top_bar(&self) -> Option<Div> {
        let w = self.console.worlds.inside.as_ref()?;
        let tabs = [tr!("Home").into(), tr!("All games").into(), by_label(other(w.axis)).into()];
        let width = kit::vw();
        let title = (width * 0.25).min(340.);
        let room = width - title - self.console_status_width() - 240.;
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(u(28.))
                .h(u(76.))
                .px(u(46.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(10.))
                        .max_w(u(title))
                        .on_pads([Pad::B])
                        .child(icon(mark(w.axis), u(25.), kit::accent_ink()))
                        .child(kit::title(w.name.clone(), 22.).min_w_0().truncate()),
                )
                .child(kit::tabs_within(&tabs, w.page.index(), room))
                .child(div().flex_1())
                .children(self.activity_in_bar())
                .child(
                    div().flex().flex_none().items_center().gap(u(22.)).children(self.console_status_icons()).child(self.layout_clock()),
                ),
        )
    }

    pub(in crate::collection::console) fn render_world_picker(
        &mut self,
        spec: &TabSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let axis = self.console.worlds.axis(self.console.tab);
        let groups = self.world_groups(&spec.source, axis);
        let at = self.console.worlds.position(self.console.tab);
        *at = (*at).min(groups.len().saturating_sub(1));
        let i = *at;
        self.console_focus_with_art(None, groups.get(i).map(|g| &g.art), cx);
        let width = layouts::body_width(window);
        // Reserve the hint bar even as it fades. Resizing the strips would
        // request a second set of textures on every Auto hide.
        let height = layouts::body_height(window, true);
        let side = (width * 0.052).clamp(24., 96.);
        let inner = width - 2. * side;
        let room = (inner - 112.).max(90.);
        let inside = self.console.worlds.open();
        let bar =
            div().flex().flex_none().items_center().justify_between().child(axis_switch(axis, inside)).when(!groups.is_empty(), |d| {
                d.child(div().text_size(u(17.)).font_weight(theme::W_BOLD).child(format!("{:02}  /  {:02}", i + 1, groups.len())))
            });
        let root = div().size_full().flex().flex_col().px(u(side)).pt(u(14.)).pb(u(42.)).child(bar);
        let Some(group) = groups.get(i) else {
            let note = if axis == WorldAxis::Genres { tr!("No games with genre information here.") } else { tr!("No games yet") };
            let target = if inside { tr!("All games") } else { axis_label(other(axis)) };
            return root.child(kit::empty(mark(axis), note, target).on_pads([Pad::A])).into_any_element();
        };
        let gallery = self.console.worlds.style() == WorldStyle::Gallery;
        let strip = if gallery { self.gallery(&groups, i, room, height, window) } else { panorama(&groups, i, room) };
        let row = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(u(16.))
            .when(groups.len() > 1, |d| d.child(arrow(true)))
            .child(strip)
            .when(groups.len() > 1, |d| d.child(arrow(false)));
        let title = heading(group, inner, if gallery { 40. } else { (height * 0.12).clamp(40., 88.) });
        let root = root.child(div().flex_1());
        if gallery { root.child(row).child(div().flex_1()).child(title) } else { root.child(title).child(div().h(u(42.))).child(row) }
            .into_any_element()
    }

    /// Only request artwork for visible strips. The cache uses the same
    /// cover chain as the library, with the diagonal mask applied off-thread.
    fn gallery(&mut self, groups: &[Group], i: usize, room: f32, height: f32, window: &Window) -> Div {
        let range = visible(groups.len(), i, ((room / 162.) as usize).clamp(1, 7));
        let (w, row_width) = gallery_widths(room, range.len());
        let h = (height - 270.).clamp(110., w * 1.75);
        let scale = kit::scale() * window.scale_factor();
        let (pw, ph) = ((w * scale).round() as u32, (h * scale).round() as u32);
        let first = range.start;
        let bounds = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let measured = bounds.clone();
        let art_h = u(h);
        div()
            .flex()
            .flex_none()
            .w(u(row_width))
            .items_center()
            .on_children_prepainted(move |rects, _, _| *measured.borrow_mut() = rects)
            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                let hit = bounds.borrow().iter().position(|b| {
                    let local = ev.position - b.origin;
                    b.contains(&ev.position) && strip_hit(local.x / b.size.width, local.y / art_h)
                });
                if let Some(offset) = hit {
                    cx.stop_propagation();
                    pointer::press(pointer::focus_or_activate(pointer::along(i, first + offset, Pad::Left, Pad::Right)), window, cx);
                }
            })
            .children(range.map(|j| {
                let on = i == j;
                let key = &groups[j].art;
                let id: SharedString = format!("strip:{key}:{pw}x{ph}").into();
                let art = &self.art;
                let cover = self.images.get_or_request(
                    &id,
                    || {
                        let mut chain = art.cover(key);
                        chain.extend(art.stage(key));
                        chain
                    },
                    pw,
                    ph,
                    Variant::Strip,
                    if on { 100 } else { 20 },
                );
                let image = match cover {
                    Some(src) => img(ImageSource::Render(src)).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                    None => icon(mark(self.console.worlds.axis(self.console.tab)), u(54.), theme::text_muted()).into_any_element(),
                };
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(u(10.))
                    .w(u(w))
                    .flex_none()
                    .when(j != first, |d| d.ml(u(-w * 0.2 + STRIP_GAP)))
                    .child(
                        div().flex().size_full().h(u(h)).items_center().justify_center().opacity(if on { 1. } else { 0.55 }).child(image),
                    )
                    .child(div().max_w(u(w * 0.8)).truncate().text_size(u(16.)).font_weight(theme::W_BOLD).child(groups[j].name.clone()))
                    .child(div().w(u(w * 0.48)).h(u(4.)).rounded_full().when(on, |d| d.bg(theme::console_focus())))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::visible;

    #[test]
    fn gallery_reserves_the_painted_width_between_the_arrows() {
        for room in [90., 507., 1260., 3200.] {
            let slots = ((room / 162.) as usize).clamp(1, 7);
            for count in 1..=slots {
                let (strip, row) = super::gallery_widths(room, count);
                let end = strip + (count - 1) as f32 * (strip * 0.8 + super::STRIP_GAP);
                assert!((row - end).abs() < 0.001);
                assert!(row <= room + 0.001);
            }
        }
    }

    #[test]
    fn gallery_hits_the_visible_side_of_a_diagonal() {
        use super::strip_hit;
        assert!(strip_hit(0.95, 0.1));
        assert!(!strip_hit(0.15, 0.1));
        assert!(!strip_hit(0.95, 0.9));
        assert!(strip_hit(0.15, 0.9));
        assert!(strip_hit(0.5, 1.1));
    }

    #[test]
    fn a_long_picker_only_requests_the_visible_strips() {
        assert_eq!(visible(2, 1, 5), 0..2);
        assert_eq!(visible(90, 0, 5), 0..5);
        assert_eq!(visible(90, 65, 5), 63..68);
        assert_eq!(visible(90, 89, 5), 85..90);
    }
}
