use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::hui::{
    BackgroundFit, BackgroundImage, Gap, HuiNode, LayoutAlign, LayoutBackground, LayoutDirection, LayoutJustify, LayoutStyle,
};

use super::render::{render_node, render_nodes, RenderState};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// Clip the artwork itself so menus and focus rings can still extend outside the container.
pub(super) fn background(image: Option<&BackgroundImage>, radius: f32, st: &RenderState<'_>) -> Option<Div> {
    let image = image.filter(|image| image.opacity > 0.)?;
    let load = st.pictures.background(&image.src)?;
    let (fit, x, y) = (image.fit, image.position_x, image.position_y);
    let art = canvas(load, move |bounds, texture, window, _| {
        let Some(texture) = texture else { return };
        let target = image_bounds(bounds, texture.size(0), fit, x, y);
        window.paint_image(bounds, target, Corners::all(px(radius.max(0.))), texture, 0, false).ok();
    });
    Some(div().absolute().inset_0().opacity(image.opacity).child(art.size_full()))
}

fn image_bounds(bounds: Bounds<Pixels>, size: Size<DevicePixels>, fit: BackgroundFit, x: f32, y: f32) -> Bounds<Pixels> {
    let fit = match fit {
        BackgroundFit::Cover => ObjectFit::Cover,
        BackgroundFit::Contain => ObjectFit::Contain,
        BackgroundFit::Fill => ObjectFit::Fill,
    };
    let size = fit.get_bounds(bounds, size).size;
    let origin = point(bounds.origin.x + (bounds.size.width - size.width) * x, bounds.origin.y + (bounds.size.height - size.height) * y);
    Bounds { origin, size }
}

pub(super) fn layout(
    id: &str,
    style: &LayoutStyle,
    image: Option<&BackgroundImage>,
    children: &[HuiNode],
    st: &RenderState<'_>,
) -> AnyElement {
    let layout = div()
        .flex()
        .min_w_0()
        .gap(px(f32::from(style.gap)))
        .p(px(f32::from(style.padding)))
        .flex_grow(f32::from(style.grow))
        .when_some(style.basis, |d, n| d.flex_basis(px(f32::from(n))))
        .when_some(style.max_width, |d, n| d.max_w(px(f32::from(n))))
        .when_some(style.min_height, |d, n| d.min_h(px(f32::from(n))))
        .when(style.wrap, |d| d.flex_wrap());
    let layout = match style.direction {
        LayoutDirection::Column => layout.flex_col(),
        LayoutDirection::Row => layout.flex_row(),
    };
    let layout = match style.align {
        LayoutAlign::Start => layout.items_start(),
        LayoutAlign::Center => layout.items_center(),
        LayoutAlign::End => layout.items_end(),
        LayoutAlign::Stretch => layout.items_stretch(),
    };
    let layout = match style.justify {
        LayoutJustify::Start => layout.justify_start(),
        LayoutJustify::Center => layout.justify_center(),
        LayoutJustify::End => layout.justify_end(),
        LayoutJustify::Between => layout.justify_between(),
    };
    let (layout, border) = match style.background {
        LayoutBackground::None => (layout, theme::card_border()),
        LayoutBackground::Card => (layout.bg(theme::card_fill()), theme::card_border()),
        LayoutBackground::Panel => (layout.bg(theme::glass_fill_solid()), theme::glass_border()),
        LayoutBackground::Accent => (layout.bg(theme::accent_tint()), theme::accent_tint_border()),
    };
    let radius = style.radius.map_or_else(theme::r_card, |n| theme::radius(f32::from(n)));
    layout
        .id(SharedString::from(id.to_owned()))
        .when(style.border, |d| d.border_1().border_color(border))
        .rounded(px(radius))
        .children(background(image, if style.border { radius - 1. } else { radius }, st))
        .children(children.iter().map(|child| {
            let node = render_node(child, st);
            let Some(width) = style.min_item_width else { return node };
            // A flex basis wraps on the available panel width but still lets one tile shrink on its own line.
            div().flex().flex_col().flex_basis(px(f32::from(width))).flex_grow(1.).flex_shrink(1.).min_w_0().child(node).into_any_element()
        }))
        .into_any_element()
}

pub(super) fn disclosure(id: &str, title: &str, default_open: bool, children: &[HuiNode], st: &RenderState<'_>) -> AnyElement {
    let open = st.selections.is_open(id, default_open);
    let header = div()
        .id(SharedString::from(id.to_owned()))
        .role(Role::Button)
        .aria_label(title.to_owned())
        .aria_expanded(open)
        .flex()
        .items_center()
        .min_h(px(36.))
        .gap(px(8.))
        .px(px(10.))
        .py(px(6.))
        .rounded(px(theme::r_item()))
        .when_some(st.cb.as_ref(), |d, cb| {
            let toggle = cb.set_disclosure.clone();
            let id = id.to_owned();
            d.tab_index(0)
                .cursor_pointer()
                .hover(|s| s.bg(theme::menu_item_hover()))
                .focus_visible(|s| s.bg(theme::accent_tint()))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    toggle(id.clone(), !open, cx);
                })
        })
        .child(icon(if open { Icon::ExpandMore } else { Icon::ChevronRight }, px(18.), theme::text_muted()))
        .child(
            div()
                .min_w_0()
                .text_size(px(13.5))
                .line_height(px(19.))
                .font_weight(theme::W_BOLD)
                .text_color(theme::text_bright())
                .child(title.to_owned()),
        );
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .w_full()
        .bg(theme::card_fill())
        .rounded(px(theme::r_card()))
        .border_1()
        .border_color(theme::card_border())
        .child(header)
        .when(open, |d| d.child(div().px(px(14.)).pt(px(6.)).pb(px(14.)).child(render_nodes(children, Gap::Normal, st))))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px, size, Bounds, DevicePixels};

    use super::{image_bounds, BackgroundFit};

    #[test]
    fn crop_and_alignment_follow_the_actual_panel_bounds() {
        let panel = Bounds::new(point(px(20.), px(80.)), size(px(300.), px(100.)));
        let square = size(DevicePixels(500), DevicePixels(500));
        let crop = image_bounds(panel, square, BackgroundFit::Cover, 0.5, 0.5);
        assert_eq!(crop, Bounds::new(point(px(20.), px(-20.)), size(px(300.), px(300.))));
        assert_eq!(image_bounds(panel, square, BackgroundFit::Cover, 0., 1.).bottom(), panel.bottom());
        let right = image_bounds(panel, square, BackgroundFit::Contain, 1., 0.5);
        assert_eq!(right, Bounds::new(point(px(220.), px(80.)), size(px(100.), px(100.))));
        assert_eq!(image_bounds(panel, square, BackgroundFit::Fill, 1., 0.), panel);
    }
}
