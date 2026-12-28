use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::CategoryStyle;

use crate::theme;

/// One category of a game, as its badge shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct CategoryBadge {
    pub name: SharedString,
    pub color: Rgba,
}

impl CategoryBadge {
    pub fn new(name: &str, index: usize) -> Self {
        Self { name: name.to_string().into(), color: colour_of(index) }
    }
}

const COLOURS: [u32; 6] = [0x9085e9, 0xf2c75c, 0x199e70, 0xd55181, 0x3987e5, 0xd95926];

pub fn colour_of(index: usize) -> Rgba {
    rgb(COLOURS[index % COLOURS.len()])
}

/// Text that reads on `bg`: picks the candidate with >= 4.5:1 WCAG contrast.
fn ink_on(bg: Rgba) -> Rgba {
    let to8 = |c: Rgba| {
        ((c.r.clamp(0., 1.) * 255.).round() as u8, (c.g.clamp(0., 1.) * 255.).round() as u8, (c.b.clamp(0., 1.) * 255.).round() as u8)
    };
    let bg8 = to8(bg);
    let dark = rgb(0x1a1407);
    let white = rgb(0xffffff);
    let c_dark = heronite_data::appearance::contrast(bg8, to8(dark));
    let c_white = heronite_data::appearance::contrast(bg8, to8(white));
    let (best, best_c) = if c_dark >= c_white { (dark, c_dark) } else { (white, c_white) };
    if best_c >= 4.5 {
        return best;
    }
    let black = rgb(0x000000);
    if heronite_data::appearance::contrast(bg8, (0, 0, 0)) > best_c {
        black
    } else {
        best
    }
}

pub fn initials(name: &str) -> String {
    let name = name.trim();
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.len() == 1 && name.chars().count() <= 3 {
        return name.to_uppercase();
    }
    let take = if words.len() >= 2 { 2 } else { 1 };
    words.iter().take(take).filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).collect()
}

/// The space the badges are drawn in.
#[derive(Clone, Copy)]
pub struct Area {
    /// The cover's width and corner radius.
    pub w: f32,
    pub radius: f32,
    /// The window's scale factor (the SVG shapes' resolution).
    pub scale: f32,
    pub unit: f32,
    pub play_room: bool,
}

impl Area {
    /// `v` design px on screen.
    fn u(&self, v: f32) -> Pixels {
        px(v * self.unit)
    }
}

pub fn takes_top_right(style: CategoryStyle) -> bool {
    matches!(style, CategoryStyle::Ribbon | CategoryStyle::Bookmarks | CategoryStyle::Corner)
}

pub fn overlay(style: CategoryStyle, cats: &[CategoryBadge], a: Area, hovered: bool) -> Option<AnyElement> {
    if cats.is_empty() {
        return None;
    }
    Some(match style {
        CategoryStyle::Ribbon => ribbon(cats, a),
        CategoryStyle::Tags => tags(cats, a, None).into_any_element(),
        CategoryStyle::Band if hovered => return None,
        CategoryStyle::Band => band(cats, a).into_any_element(),
        CategoryStyle::Circles => {
            div().absolute().top(a.u(6.)).left(a.u(6.)).flex().gap(a.u(4.)).children(circles(cats, a)).into_any_element()
        }
        CategoryStyle::Bookmarks => bookmarks(cats, a),
        CategoryStyle::Corner => corner(cats, a),
    })
}

/// "+2" for the categories past the first `shown`.
fn more(cats: &[CategoryBadge], shown: usize) -> Option<String> {
    (cats.len() > shown).then(|| format!("+{}", cats.len() - shown))
}

fn chip(a: Area) -> Div {
    div()
        .flex()
        .items_center()
        .gap(a.u(4.))
        .h(a.u(18.))
        .px(a.u(6.))
        .rounded(a.u(4.))
        .bg(theme::black_a(0.72))
        .text_size(a.u(10.5))
        .line_height(a.u(14.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::white_a(0.92))
}

pub fn tags_after(cats: &[CategoryBadge], a: Area, lead: Div) -> Div {
    tags(cats, a, Some(lead))
}

fn tags(cats: &[CategoryBadge], a: Area, lead: Option<Div>) -> Div {
    let shown = if lead.is_some() {
        if a.w >= 220. {
            2
        } else {
            1
        }
    } else if a.w >= 160. && cats.len() <= 2 || a.w >= 200. {
        2
    } else {
        1
    };
    div()
        .absolute()
        .left(a.u(6.))
        .bottom(a.u(6.))
        .right(a.u(if a.play_room { 34. } else { 6. }))
        .flex()
        .items_center()
        .gap(a.u(3.))
        .overflow_hidden()
        .children(lead)
        .children(cats.iter().take(shown).map(|c| {
            chip(a)
                .min_w_0()
                .flex_shrink(1.)
                .child(div().flex_none().size(a.u(6.)).rounded_full().bg(c.color))
                .child(div().min_w_0().truncate().child(c.name.clone()))
        }))
        .children(more(cats, shown).map(|m| chip(a).flex_none().text_color(theme::white_a(0.7)).child(m)))
}

/// A strip along the bottom, one part per category (three at most).
fn band(cats: &[CategoryBadge], a: Area) -> Div {
    let mut parts: Vec<(String, Rgba)> = if cats.len() <= 3 {
        cats.iter().map(|c| (c.name.to_uppercase(), c.color)).collect()
    } else {
        cats.iter().take(2).map(|c| (c.name.to_uppercase(), c.color)).collect()
    };
    if let Some(m) = more(cats, parts.len()) {
        parts.push((m, rgb(0x20242c)));
    }
    let last = parts.len() - 1;
    let r = a.u(a.radius);
    div().absolute().left_0().right_0().bottom_0().h(a.u(20.)).flex().children(parts.into_iter().enumerate().map(|(i, (text, bg))| {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .px(a.u(3.))
            .bg(bg)
            .when(i == 0, |d| d.rounded_bl(r))
            .when(i == last, |d| d.rounded_br(r))
            .when(i > 0, |d| d.border_l_1().border_color(theme::black_a(0.25)))
            .text_size(a.u(9.5))
            .font_weight(theme::W_BOLD)
            .text_color(ink_on(bg))
            .child(div().min_w_0().truncate().child(text))
    }))
}

/// Round badges with the categories' initials (three, then "+N").
pub fn circles(cats: &[CategoryBadge], a: Area) -> Vec<AnyElement> {
    let shown = if cats.len() <= 3 { cats.len() } else { 2 };
    let dot = || {
        div()
            .flex_none()
            .h(a.u(18.))
            .min_w(a.u(18.))
            .px(a.u(3.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(a.u(9.))
            .font_weight(theme::W_BOLD)
            .shadow(vec![BoxShadow {
                color: theme::black_a(0.45),
                offset: point(a.u(0.), a.u(1.)),
                blur_radius: a.u(4.),
                spread_radius: a.u(0.),
                inset: false,
            }])
    };
    cats.iter()
        .take(shown)
        .map(|c| dot().bg(c.color).text_color(ink_on(c.color)).child(initials(&c.name)).into_any_element())
        .chain(more(cats, shown).map(|m| dot().bg(theme::black_a(0.62)).text_color(theme::white_a(0.92)).child(m).into_any_element()))
        .collect()
}

/// A ribbon across the top-right corner with the first category's name.
fn ribbon(cats: &[CategoryBadge], a: Area) -> AnyElement {
    let first = &cats[0];
    let s = (a.w * 0.5).clamp(52., 84.);
    let (c, len, thick) = (s * 0.3, s * 1.7, (s * 0.24).clamp(13., 17.));
    let (cx, cy) = (s - c, c);
    let mut label: String = first.name.to_uppercase().chars().take(9).collect();
    if first.name.chars().count() > 9 {
        label.push('…');
    }
    if let Some(m) = more(cats, 1) {
        label = format!("{label} {m}");
    }
    let body = format!(
        "<g transform='rotate(45 {cx} {cy})'>\
         <rect x='{x}' y='{y2}' width='{len}' height='{thick}' fill='#000' opacity='.3'/>\
         <rect x='{x}' y='{y}' width='{len}' height='{thick}' fill='{bg}'/>\
         <text x='{cx}' y='{cy}' dy='.36em' text-anchor='middle' font-family='Rubik, Cabin, sans-serif' \
         font-weight='600' font-size='{fs}' letter-spacing='.6' fill='{fg}'>{text}</text></g>",
        x = cx - len / 2.,
        y = cy - thick / 2.,
        y2 = cy - thick / 2. + 1.5,
        bg = hex(first.color),
        fg = hex(ink_on(first.color)),
        fs = thick * 0.56,
        text = xml(&label),
    );
    svg_img(&body, s, s, a).absolute().top_0().right_0().into_any_element()
}

fn bookmarks(cats: &[CategoryBadge], a: Area) -> AnyElement {
    let shown = if cats.len() <= 3 { cats.len() } else { 2 };
    let (w, h) = (18., 28.);
    let mark = |text: &str, bg: Rgba, fg: Rgba| {
        let body = format!(
            "<path d='M0 0H{w}V{h}L{m} {notch}L0 {h}Z' fill='{bg}' stroke='#000' stroke-opacity='.25' stroke-width='.8'/>\
             <text x='{m}' y='10.5' dy='.36em' text-anchor='middle' font-family='Rubik, Cabin, sans-serif' \
             font-weight='600' font-size='{fs}' fill='{fg}'>{text}</text>",
            m = w / 2.,
            notch = h - 6.5,
            bg = hex(bg),
            fg = hex(fg),
            fs = if text.chars().count() > 2 { 7. } else { 8.5 },
            text = xml(text),
        );
        svg_img(&body, w, h, a).into_any_element()
    };
    div()
        .absolute()
        .top_0()
        .right(a.u(8.))
        .flex()
        .gap(a.u(3.))
        .children(cats.iter().take(shown).map(|c| mark(&initials(&c.name), c.color, ink_on(c.color))))
        .children(more(cats, shown).map(|m| mark(&m, rgb(0x20242c), rgb(0xffffff))))
        .into_any_element()
}

fn corner_svg_body(cats: &[CategoryBadge], s: f32, r: f32) -> String {
    let first = &cats[0];
    let fg = hex(ink_on(first.color));
    let rest = more(cats, 1)
        .map(|m| {
            format!(
                "<text x='{x}' y='{y}' dy='.36em' text-anchor='middle' font-family='Rubik, Cabin, sans-serif' \
                 font-weight='600' font-size='{fs}' fill='{fg}'>{m}</text>",
                x = s * 0.8,
                y = s * 0.56,
                fs = s * 0.17,
            )
        })
        .unwrap_or_default();
    format!(
        "<path d='M0 0H{a}A{r} {r} 0 0 1 {s} {r}V{s}Z' fill='{bg}'/>\
         <path d='M0 0L{s} {s}' stroke='#000' stroke-opacity='.22' stroke-width='1.2'/>\
         <text x='{tx}' y='{ty}' dy='.36em' text-anchor='middle' font-family='Rubik, Cabin, sans-serif' \
         font-weight='600' font-size='{fs}' fill='{fg}'>{text}</text>{rest}",
        a = s - r,
        bg = hex(first.color),
        tx = s * 0.68,
        ty = s * 0.28,
        fs = s * 0.24,
        text = xml(&initials(&first.name)),
    )
}

fn corner(cats: &[CategoryBadge], a: Area) -> AnyElement {
    let s = (a.w * 0.32).clamp(36., 52.);
    let r = a.radius.min(s / 3.);
    let body = corner_svg_body(cats, s, r);
    svg_img(&body, s, s, a).absolute().top_0().right_0().into_any_element()
}

fn hex(c: Rgba) -> String {
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

/// `s` safe inside an SVG's text.
fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\'', "&apos;").replace('"', "&quot;")
}

thread_local! {
    static MADE: RefCell<HashMap<String, Arc<Image>>> = RefCell::new(HashMap::new());
}

fn svg_img(body: &str, w: f32, h: f32, a: Area) -> Img {
    let scale = a.scale.max(1.) * a.unit;
    let src = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{pw}' height='{ph}' viewBox='0 0 {w} {h}'>{body}</svg>",
        pw = (w * scale).round(),
        ph = (h * scale).round(),
    );
    let image = MADE.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() > 512 {
            m.clear();
        }
        m.entry(src).or_insert_with_key(|src| Arc::new(Image::from_bytes(ImageFormat::Svg, src.clone().into_bytes()))).clone()
    });
    img(image).w(a.u(w)).h(a.u(h)).flex_none()
}

#[cfg(test)]
mod tests {
    use super::{corner_svg_body, hex, ink_on, CategoryBadge};
    use gpui_kit::{rgb, Rgba};
    use heronite_data::appearance::contrast;

    fn to8(c: Rgba) -> (u8, u8, u8) {
        ((c.r.clamp(0., 1.) * 255.).round() as u8, (c.g.clamp(0., 1.) * 255.).round() as u8, (c.b.clamp(0., 1.) * 255.).round() as u8)
    }

    #[test]
    fn ink_on_keeps_arbitrary_category_colours_readable() {
        for value in [0x000000, 0x767676, 0x797979, 0xffffff, 0xf2c75c, 0x9085e9, 0xd55181] {
            let bg = rgb(value);
            assert!(contrast(to8(bg), to8(ink_on(bg))) >= 4.5, "text on #{value:06x} badge");
        }
    }

    #[test]
    fn corner_overflow_text_stays_fully_opaque_for_contrast() {
        let cats =
            [CategoryBadge { name: "ARPG".into(), color: rgb(0x797979) }, CategoryBadge { name: "Action".into(), color: rgb(0x3987e5) }];
        let svg = corner_svg_body(&cats, 44., 8.);
        let expected_fill = format!("fill='{}'", hex(ink_on(rgb(0x797979))));
        assert!(svg.contains("+1"));
        assert!(svg.contains(&expected_fill));
        assert!(!svg.contains("opacity='.85'"), "overflow text must not fade below 4.5:1");
    }
}
