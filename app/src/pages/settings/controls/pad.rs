use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{AButton, ConsoleButton};
use heronite_data::overlay_prefs::{ChordButton, PadOpen};
use heronite_i18n::tr;
use heronite_platform::{supported, Feature};

mod model;

use model::Model;

use super::{console_button, shares_guide, toggle_selected, Show};
use crate::overlay::labels;
use crate::pages::settings::{overlay, SettingsPage};
use crate::theme;

const BOX_W: f32 = 880.;
const BOX_H: f32 = 340.;
const CALLOUT_W: f32 = 212.;
const CALLOUT_H: f32 = 32.;
const CALLOUT_GAP: f32 = 6.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Part {
    LT,
    RT,
    LB,
    RB,
    LStick,
    RStick,
    DPad,
    A,
    B,
    X,
    Y,
    View,
    Menu,
    Guide,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    Top,
}

impl Part {
    const ALL: [Part; 14] = [
        Part::LT,
        Part::RT,
        Part::LB,
        Part::RB,
        Part::LStick,
        Part::RStick,
        Part::DPad,
        Part::A,
        Part::B,
        Part::X,
        Part::Y,
        Part::View,
        Part::Menu,
        Part::Guide,
    ];

    pub(super) fn of_chord(b: ChordButton) -> Part {
        match b {
            ChordButton::RB => Part::RB,
            ChordButton::LB => Part::LB,
            ChordButton::A => Part::A,
            ChordButton::B => Part::B,
            ChordButton::X => Part::X,
            ChordButton::Y => Part::Y,
            ChordButton::Left | ChordButton::Right => Part::DPad,
            ChordButton::Start => Part::Menu,
            ChordButton::Select => Part::View,
        }
    }
}

pub(super) struct Callout {
    pub part: Part,
    also: Option<Part>,
    cap: String,
    title: String,
    off: bool,
    /// Drawn quieter: the button does what it always did.
    quiet: bool,
    remapped: bool,
    /// A click opens a menu.
    edits: bool,
    /// Pressed right now.
    lit: bool,
    vertical: bool,
}

pub(super) fn callout(part: Part, cap: impl Into<String>, title: impl Into<String>) -> Callout {
    Callout {
        part,
        also: None,
        cap: cap.into(),
        title: title.into(),
        off: false,
        quiet: false,
        remapped: false,
        edits: false,
        lit: false,
        vertical: false,
    }
}

impl Callout {
    #[cfg(target_os = "linux")]
    pub(super) fn editable(mut self, changed: bool) -> Self {
        self.quiet = !changed;
        self.remapped = changed;
        self.edits = true;
        self
    }

    /// What the button sends now, while it is tested.
    #[cfg(target_os = "linux")]
    pub(super) fn live(mut self, on: bool) -> Self {
        self.quiet = !on;
        self.lit = on;
        self
    }

    fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }
}

/// The overlay's controller button, written `cap`, doing `title`.
fn overlay_button(cap: String, title: &'static str) -> Callout {
    let (part, also) = super::open_parts();
    let mut c = callout(part, cap, title);
    c.also = also;
    c
}

/// The overlay's controller button, tapped to open it.
fn opens_overlay() -> Callout {
    let title =
        if crate::overlay::pad_open() == PadOpen::GuideTwice { tr!("Tap twice: open the overlay") } else { tr!("Tap: open the overlay") };
    overlay_button(labels::open_text(), title)
}

/// During a game: Guide opens the overlay; held with a button, a shortcut.
fn in_game(d: &SettingsPage) -> Vec<Callout> {
    let mut v = Vec::new();
    if !supported(Feature::Overlay) {
        return v;
    }
    let p = &d.overlay.prefs;
    let off = !p.enabled;
    v.push(opens_overlay().off(off));
    let shot = overlay::screenshot_button(p);
    v.push(callout(Part::of_chord(shot), overlay::button_short(shot), tr!("Take a screenshot")).off(off || !p.screenshot_shortcut));
    let taken = |b: ChordButton| p.screenshot_shortcut && shot == b;
    if supported(Feature::Replay) && !taken(ChordButton::X) {
        v.push(callout(Part::X, "X", tr!("Save the replay")).off(off || !p.replay_shortcut));
    }
    if !taken(ChordButton::Y) {
        v.push(callout(Part::Y, "Y", tr!("Mark a moment")).off(off || !p.moment_shortcut));
    }
    let mut volume = callout(Part::DPad, "↑↓", tr!("Volume up / down")).off(off || !p.volume_shortcut);
    volume.vertical = true;
    v.push(volume);
    v
}

/// Outside games: the button held for console mode, and the overlay when it
/// opens without a game.
fn outside(d: &SettingsPage) -> Vec<Callout> {
    let mut v = Vec::new();
    let both = super::tap_and_hold(d);
    let hold = if both { tr!("Hold: console mode · tap: overlay") } else { tr!("Hold: console mode") };
    match console_button(d) {
        ConsoleButton::Off => {}
        ConsoleButton::BackStart => {
            let mut c = callout(Part::View, "Back + Start", hold);
            c.also = Some(Part::Menu);
            v.push(c);
        }
        ConsoleButton::Bumpers => {
            v.push(callout(Part::LB, "LB + RB", hold));
            v.push(callout(Part::RB, "LB + RB", hold));
        }
        _ => v.push(callout(Part::Guide, "Guide", hold)),
    }
    if supported(Feature::Overlay) && !shares_guide(d) {
        let p = &d.overlay.prefs;
        let on = p.enabled && p.without_game;
        let c = opens_overlay().off(!on);
        if !v.iter().any(|o| o.part == c.part) {
            v.push(c);
        }
    }
    v
}

/// While the overlay is open: fixed but for which button confirms.
fn overlay_open() -> Vec<Callout> {
    if !supported(Feature::Overlay) {
        return Vec::new();
    }
    let close = overlay_button(labels::held_text(), tr!("Close the overlay"));
    let (confirm, back) = super::table::confirm_parts();
    vec![
        close,
        callout(Part::LB, "LB", tr!("Previous tab")),
        callout(Part::RB, "RB", tr!("Next tab")),
        callout(Part::LStick, tr!("L stick"), tr!("Move")),
        callout(Part::DPad, tr!("D-pad"), tr!("Move")),
        callout(confirm, confirm.cap(), tr!("Select")),
        callout(back, back.cap(), tr!("Back · close")),
        callout(Part::Y, "Y", tr!("Mark a moment in Notes")),
    ]
}

/// In console mode, as its theme has it.
fn console(d: &SettingsPage) -> Vec<Callout> {
    let theme = super::console_theme(d);
    let details = theme.nav.a_button == AButton::Details;
    let (opens, other) = if details { (tr!("Open the game page"), tr!("Play")) } else { (tr!("Play"), tr!("Open the game page")) };
    let (confirm, back) = super::table::confirm_parts();
    let name = |p: Part| p.cap();
    vec![
        callout(Part::LT, "LT", tr!("Jump back by letter")),
        callout(Part::LB, "LB", tr!("Previous tab")),
        callout(Part::LStick, tr!("L stick"), tr!("Move")),
        callout(Part::DPad, tr!("D-pad"), tr!("Move")),
        callout(Part::RT, "RT", tr!("Jump on by letter")),
        callout(Part::RB, "RB", tr!("Next tab")),
        callout(Part::Y, "Y", tr!("Search and filters")),
        callout(Part::X, "X", other),
        callout(back, name(back), tr!("Back · sidebar")),
        callout(confirm, name(confirm), opens),
        callout(Part::Menu, "Menu", tr!("Open the menu")),
    ]
}

/// On the desktop (`collection/desktop_pad.rs`), off while its setting is.
fn desktop() -> Vec<Callout> {
    let off = !crate::console::look::controls().desktop;
    let (confirm, back) = super::table::confirm_parts();
    vec![
        callout(Part::LT, "LT", tr!("Right-click")),
        callout(Part::LB, "LB", tr!("Page before")),
        callout(Part::LStick, tr!("L stick"), tr!("Scroll")),
        callout(Part::DPad, tr!("D-pad"), tr!("Move")),
        callout(Part::RT, "RT", tr!("Click")),
        callout(Part::RB, "RB", tr!("Page after")),
        callout(Part::Y, "Y", tr!("Search everything")),
        callout(Part::X, "X", tr!("The game's actions")),
        callout(back, back.cap(), tr!("Back · close")),
        callout(confirm, confirm.cap(), tr!("Confirm · play")),
        callout(Part::RStick, tr!("R stick"), tr!("Move the pointer")),
    ]
    .into_iter()
    .map(|c| c.off(off))
    .collect()
}

/// The callouts of `show`.
pub(super) fn callouts(d: &SettingsPage, show: Show) -> Vec<Callout> {
    match show {
        Show::InGame => in_game(d),
        Show::Outside => outside(d),
        Show::Desktop => desktop(),
        Show::Overlay => overlay_open(),
        Show::Console => console(d),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Look {
    Idle,
    Used,
    Picked,
}

#[derive(Clone, Copy)]
struct Tones {
    body: Hsla,
    body_line: Hsla,
    well: Hsla,
    part: Hsla,
    part_line: Hsla,
    used: Hsla,
    used_line: Hsla,
    picked: Hsla,
    picked_fill: Hsla,
    lead: Hsla,
}

impl Tones {
    fn new() -> Self {
        let base: Hsla = theme::opaque_card();
        let body = base.blend(theme::ink_a(0.07));
        Tones {
            body,
            body_line: theme::ink_a(0.36),
            well: base.blend(theme::ink_a(0.03)),
            part: body.blend(theme::ink_a(0.05)),
            part_line: theme::ink_a(0.42),
            used: body.blend(theme::ink_a(0.26)),
            used_line: theme::ink_a(0.85),
            picked: theme::accent().into(),
            picked_fill: body.blend(theme::accent_alpha(0.22).into()),
            lead: theme::ink_a(0.30),
        }
    }

    fn fill(&self, look: Look) -> Hsla {
        match look {
            Look::Idle => self.part,
            Look::Used => self.used,
            Look::Picked => self.picked_fill,
        }
    }

    fn line(&self, look: Look) -> (Hsla, f32) {
        match look {
            Look::Idle => (self.part_line, 1.2),
            Look::Used => (self.used_line, 1.5),
            Look::Picked => (self.picked, 2.),
        }
    }
}

struct Lead {
    points: Vec<(f32, f32)>,
    dashed: bool,
    picked: bool,
}

struct Paint {
    tones: Tones,
    looks: Vec<(Part, Look)>,
    dpad_vertical: bool,
    leads: Vec<Lead>,
}

impl Paint {
    fn look(&self, part: Part) -> Look {
        self.looks.iter().find(|(q, _)| *q == part).map(|(_, l)| *l).unwrap_or(Look::Idle)
    }
}

/// The colour of marks on a part in `look`.
fn mark_colour(look: Look) -> Hsla {
    if look == Look::Idle { theme::text_dim() } else { theme::text_primary() }.into()
}

/// `model`'s shapes as paths in the theme's colours, the tab's parts lit.
fn paint_controller(bounds: Bounds<Pixels>, model: Model, p: &Paint, window: &mut Window) {
    use model::{Role, Seg};
    let o = bounds.origin;
    let k = f32::from(bounds.size.width) / BOX_W;
    let at = |(x, y): (f32, f32)| {
        let (bx, by) = model.at_box(x, y);
        point(o.x + px(bx * k), o.y + px(by * k))
    };
    let build = |segs: &[Seg], mut b: PathBuilder| {
        for seg in segs {
            match *seg {
                Seg::Move(x, y) => b.move_to(at((x, y))),
                Seg::Line(x, y) => b.line_to(at((x, y))),
                Seg::Quad(c, a) => b.curve_to(at(a), at(c)),
                Seg::Cubic(c1, c2, a) => b.cubic_bezier_to(at(a), at(c1), at(c2)),
                Seg::Close => b.close(),
            }
        }
        b.build().ok()
    };
    let t = &p.tones;
    let dpad = p.look(Part::DPad);
    let vertical = p.dpad_vertical && dpad != Look::Idle;
    for shape in model.shapes() {
        let (fill, line): (Option<Hsla>, Option<(Hsla, f32)>) = match shape.role {
            Role::Part(part) => (Some(t.fill(p.look(part))), Some(t.line(p.look(part)))),
            Role::Idle => (Some(t.fill(Look::Idle)), Some(t.line(Look::Idle))),
            Role::Trigger(part) => {
                let look = p.look(part);
                (Some(if look == Look::Idle { t.well } else { t.fill(look) }), Some(t.line(look)))
            }
            Role::Ridge(part) => {
                let (c, w) = t.line(p.look(part));
                (None, Some((c.opacity(0.7), w * 0.8)))
            }
            Role::Body => (Some(t.body.blend(theme::ink_a(0.025))), Some((t.body_line, 2.))),
            Role::Well => (Some(t.well), Some((t.body_line, 1.2))),
            Role::Seam => (None, Some((t.body_line, 0.9))),
            Role::Dots => (Some(t.part_line), None),
            Role::Seat => (Some(t.well), None),
            Role::Marks(a, b) => {
                let look = [a, b].into_iter().flatten().map(|q| p.look(q)).max().unwrap_or(Look::Idle);
                (None, Some((mark_colour(look), 1.1)))
            }
            Role::Arrows => (Some(mark_colour(dpad)), None),
            Role::Arm(up_down) => {
                let look = if p.dpad_vertical && !up_down { Look::Idle } else { dpad };
                (Some(t.fill(look)), Some(t.line(look)))
            }
            Role::Cross if vertical => (Some(t.fill(Look::Idle)), None),
            Role::Cross => (Some(t.fill(dpad)), Some(t.line(dpad))),
            Role::CrossArm => (vertical.then(|| t.fill(dpad)), None),
            Role::CrossLine => (None, vertical.then(|| t.line(dpad))),
        };
        if let Some(c) = fill {
            if let Some(path) = build(&shape.segs, PathBuilder::fill()) {
                window.paint_path(path, c);
            }
        }
        if let Some((c, w)) = line {
            if let Some(path) = build(&shape.segs, PathBuilder::stroke(px(w * k))) {
                window.paint_path(path, c);
            }
        }
    }
}

/// The leader lines, and a dot where each meets its part.
fn paint_leads(bounds: Bounds<Pixels>, leads: &[Lead], tones: &Tones, window: &mut Window) {
    let o = bounds.origin;
    let k = f32::from(bounds.size.width) / BOX_W;
    let px_of = |(x, y): (f32, f32)| point(o.x + px(x * k), o.y + px(y * k));
    for lead in leads {
        let color = if lead.picked { tones.picked } else { tones.lead };
        let mut b = PathBuilder::stroke(px(if lead.picked { 1.6 } else { 1.2 }));
        if lead.dashed {
            b = b.dash_array(&[px(3.), px(4.)]);
        }
        let mut pts = lead.points.iter();
        if let Some(first) = pts.next() {
            b.move_to(px_of(*first));
            for q in pts {
                b.line_to(px_of(*q));
            }
        }
        if let Ok(path) = b.build() {
            window.paint_path(path, color);
        }
        if let Some(first) = lead.points.first() {
            let c = px_of(*first);
            let r = 2.6;
            let dot: Vec<Point<Pixels>> = (0..12)
                .map(|i| {
                    let a = i as f32 / 12. * std::f32::consts::TAU;
                    point(c.x + px(r * a.cos()), c.y + px(r * a.sin()))
                })
                .collect();
            let mut b = PathBuilder::fill();
            b.add_polygon(&dot, true);
            if let Ok(path) = b.build() {
                window.paint_path(path, color);
            }
        }
    }
}

struct Placed {
    index: usize,
    x: f32,
    y: f32,
    w: f32,
    rank: usize,
}

pub(super) const MIN_W: f32 = 640.;

const TOP_W: f32 = 290.;

/// Stacks each side's callouts by where their lines bend, keeping them in
/// the box; the top ones go side by side, in the order of their buttons.
fn place(model: Model, parts: &[Part]) -> Vec<Placed> {
    let mut out = Vec::new();
    for side in [Side::Left, Side::Right] {
        let mut list: Vec<(usize, f32)> = parts
            .iter()
            .enumerate()
            .filter(|(_, p)| model.route(**p).0 == side)
            .map(|(i, p)| (i, model.at_box(model.route(*p).2 .0, model.route(*p).2 .1).1))
            .collect();
        list.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut tops: Vec<f32> = Vec::new();
        let mut next = 0f32;
        for (_, ky) in &list {
            let top = (ky - CALLOUT_H / 2.).max(next);
            tops.push(top);
            next = top + CALLOUT_H + CALLOUT_GAP;
        }
        let mut limit = BOX_H - CALLOUT_H;
        for top in tops.iter_mut().rev() {
            if *top > limit {
                *top = limit;
            }
            limit = *top - CALLOUT_H - CALLOUT_GAP;
        }
        let x = if side == Side::Left { 0. } else { BOX_W - CALLOUT_W };
        out.extend(list.iter().zip(tops).enumerate().map(|(rank, ((i, _), y))| Placed { index: *i, x, y: y.max(0.), w: CALLOUT_W, rank }));
    }
    let mut top: Vec<(usize, f32)> = parts
        .iter()
        .enumerate()
        .filter(|(_, p)| model.route(**p).0 == Side::Top)
        .map(|(i, p)| (i, model.at_box(model.route(*p).1 .0, 0.).0))
        .collect();
    top.sort_by(|a, b| a.1.total_cmp(&b.1));
    match top.as_slice() {
        [] => {}
        [(i, _)] => out.push(Placed { index: *i, x: (BOX_W - TOP_W) / 2., y: 0., w: TOP_W, rank: 0 }),
        // Two: they meet halfway between their buttons, so each line goes
        // straight up into its own.
        [(i, a), (j, b)] => {
            let split = (a + b) / 2.;
            out.push(Placed { index: *i, x: split - CALLOUT_GAP / 2. - CALLOUT_W, y: 0., w: CALLOUT_W, rank: 0 });
            out.push(Placed { index: *j, x: split + CALLOUT_GAP / 2., y: 0., w: CALLOUT_W, rank: 1 });
        }
        more => {
            // Between the side ones, which start as high.
            let n = more.len() as f32;
            let w = ((BOX_W - 2. * (CALLOUT_W + CALLOUT_GAP) - (n - 1.) * CALLOUT_GAP) / n).min(CALLOUT_W);
            for (rank, (i, _)) in more.iter().enumerate() {
                let x = CALLOUT_W + CALLOUT_GAP + rank as f32 * (w + CALLOUT_GAP);
                out.push(Placed { index: *i, x, y: 0., w, rank });
            }
        }
    }
    out
}

/// The leader line of each callout, in box units.
fn routes(model: Model, parts: &[Part], placed: &[Placed]) -> Vec<Vec<(f32, f32)>> {
    parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let (side, anchor, knee) = model.route(*part);
            let a = model.at_box(anchor.0, anchor.1);
            let Some(pl) = placed.iter().find(|p| p.index == i) else { return Vec::new() };
            if side == Side::Top {
                if a.0 > pl.x && a.0 < pl.x + pl.w {
                    return vec![a, (a.0, CALLOUT_H)];
                }
                // Above the triggers' lines.
                let mid = CALLOUT_H + 7.;
                let cx = pl.x + pl.w / 2.;
                return vec![a, (a.0, mid), (cx, mid), (cx, CALLOUT_H)];
            }
            let k = model.at_box(knee.0, knee.1);
            let cy = pl.y + CALLOUT_H / 2.;
            let step = 12. + LANE * pl.rank as f32;
            let (edge, lane) = if side == Side::Left {
                (CALLOUT_W, (CALLOUT_W + step).min(k.0 - 6.))
            } else {
                (BOX_W - CALLOUT_W, (BOX_W - CALLOUT_W - step).max(k.0 + 6.))
            };
            vec![a, k, (lane, k.1), (lane, cy), (edge, cy)]
        })
        .collect()
}

const LANE: f32 = 9.;

/// The drawing, its callouts and their lines, for the page's tab.
pub(super) fn map(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    let show = d.controls.show;
    let picked = d.controls.selected;
    let lines = callouts(d, show);
    draw(picked, lines, None, crate::console::look::pad_glyphs(), cx)
}

/// The drawing with `lines` around it. `popover` hangs from its button's callout.
pub(super) fn draw(
    picked: Option<Part>,
    lines: Vec<Callout>,
    popover: Option<(Part, Div)>,
    style: heronite_data::console_theme::Glyphs,
    cx: &mut Context<SettingsPage>,
) -> Div {
    let picked = picked.or(popover.as_ref().map(|(part, _)| *part));
    // Places in box units, as fractions of the drawing (it keeps its shape
    // at any width).
    let fx = |v: f32| relative(v / BOX_W);
    let fy = |v: f32| relative(v / BOX_H);
    let look_of = |part: Part| {
        if picked == Some(part) || lines.iter().any(|c| c.lit && c.part == part) {
            Look::Picked
        } else if lines.iter().any(|c| !c.off && (c.part == part || c.also == Some(part))) {
            Look::Used
        } else {
            Look::Idle
        }
    };
    let model = Model::of(style);
    let parts: Vec<Part> = lines.iter().map(|c| c.part).collect();
    let placed = place(model, &parts);
    let leads: Vec<Lead> = routes(model, &parts, &placed)
        .into_iter()
        .zip(&lines)
        .map(|(points, c)| Lead { points, dashed: c.off, picked: c.lit || picked == Some(c.part) })
        .collect();
    let dpad_vertical = lines.iter().any(|c| c.part == Part::DPad && c.vertical && !c.off)
        && !lines.iter().any(|c| c.part == Part::DPad && !c.vertical && !c.off);
    let paint_data = Paint { tones: Tones::new(), looks: Part::ALL.iter().map(|p| (*p, look_of(*p))).collect(), dpad_vertical, leads };
    let tones = paint_data.tones;
    let mut root = div().relative().w_full().max_w(px(BOX_W)).min_w(px(MIN_W)).aspect_ratio(BOX_W / BOX_H).mx_auto().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                paint_controller(bounds, model, &paint_data, window);
                paint_leads(bounds, &paint_data.leads, &paint_data.tones, window);
            },
        )
        .absolute()
        .inset_0(),
    );
    // The face buttons as boxes (drawn as the controller has them), Guide's
    // mark, and a click area on every part.
    let k = model.scale();
    let pad_box = |x: f32, y: f32, wd: f32, ht: f32| {
        let (bx, by) = model.at_box(x - wd / 2., y - ht / 2.);
        (fx(bx), fy(by), fx(wd * k), fy(ht * k))
    };
    let face_r = model.face_r();
    for part in [Part::A, Part::B, Part::X, Part::Y] {
        let (cx0, cy0) = model.centre(part);
        let (l, t, wd, ht) = pad_box(cx0, cy0, 2. * face_r, 2. * face_r);
        let look = look_of(part);
        let f = part.face();
        let (colour, letter) = super::face_look(style, f);
        // A neutral face (PlayStation, Nintendo, Deck) lights like the other parts.
        let lit = colour.unwrap_or(tones.used);
        let on_lit: Hsla = if colour.is_some() { theme::console_on_focus().into() } else { theme::text_primary().into() };
        let b = div()
            .absolute()
            .left(l)
            .top(t)
            .w(wd)
            .h(ht)
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.5))
            .font_weight(theme::W_BOLD);
        let b = match look {
            Look::Idle => b.bg(tones.part).border_1().border_color(tones.part_line).text_color(theme::text_dim()),
            Look::Used => b.bg(lit).when(colour.is_none(), |b| b.border_1().border_color(tones.used_line)).text_color(on_lit),
            Look::Picked => b.bg(lit).border_2().border_color(tones.picked).text_color(on_lit),
        };
        let b = match letter {
            Some(l) => b.child(l),
            None => {
                let shape: Hsla = if look == Look::Idle { theme::text_dim().into() } else { crate::console::kit::shape_color(f).into() };
                b.child(
                    canvas(|_, _, _| (), move |bounds, _, window, _| crate::console::kit::paint_shape(bounds, f, shape, window))
                        .absolute()
                        .inset_0(),
                )
            }
        };
        root = root.child(b);
    }
    if let Some(r) = model.guide_icon() {
        let (cx0, cy0) = model.centre(Part::Guide);
        let (l, t, wd, ht) = pad_box(cx0, cy0, 2. * r, 2. * r);
        let ic = if look_of(Part::Guide) == Look::Idle { theme::text_dim() } else { theme::text_primary() };
        let size = (2. * r * k * 0.62).min(13.);
        root = root.child(div().absolute().left(l).top(t).w(wd).h(ht).flex().items_center().justify_center().child(crate::ui::icon(
            crate::icons::Icon::SportsEsports,
            px(size),
            ic,
        )));
    }
    for part in Part::ALL {
        let (cx0, cy0) = model.centre(part);
        let (bw, bh) = model.hit(part);
        let (l, t, wd, ht) = pad_box(cx0, cy0, bw, bh);
        root = root.child(
            div()
                .id(SharedString::from(format!("controls-pad-{part:?}")))
                .absolute()
                .left(l)
                .top(t)
                .w(wd)
                .h(ht)
                .cursor_pointer()
                .on_click(cx.listener(move |d, _, window, cx| toggle_selected(d, part, window, cx))),
        );
    }
    let callout_el = |i: usize, c: &Callout, cx: &mut Context<SettingsPage>| {
        let on = c.lit || picked == Some(c.part);
        let part = c.part;
        let full = format!("{} · {}", super::styled_name(&c.cap, style), c.title);
        let b = div()
            .id(SharedString::from(format!("controls-callout-{i}")))
            .flex()
            .items_center()
            .gap(px(8.))
            .size_full()
            .px(px(8.))
            .rounded(px(10.))
            .border_1()
            .cursor_pointer()
            .when(!c.title.is_empty() && !(on && c.edits), |b| b.tooltip(crate::ui::tooltip(full)))
            .on_click(cx.listener(move |d, _, window, cx| toggle_selected(d, part, window, cx)))
            .child(super::styled_glyph(&c.cap, style))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .text_color(match (c.off, c.quiet) {
                        (true, _) => theme::text_dim(),
                        (_, true) => theme::text_muted(),
                        _ => theme::text_primary(),
                    })
                    .whitespace_nowrap()
                    .truncate()
                    .child(c.title.clone()),
            )
            .when(c.edits, |b| b.child(crate::ui::icon(crate::icons::Icon::ExpandMore, px(14.), theme::text_dim())));
        if on {
            b.bg(theme::accent_tint()).border_color(theme::accent())
        } else if c.remapped {
            b.bg(theme::accent_tint()).border_color(theme::ink_a(0.10))
        } else if c.off {
            b.border_dashed().border_color(theme::ink_a(0.16)).opacity(0.7)
        } else {
            b.bg(theme::opaque_card()).border_color(theme::ink_a(0.10))
        }
    };
    let mut popover = popover;
    for p in &placed {
        let line = &lines[p.index];
        let el = callout_el(p.index, line, cx);
        let hanging = popover.take_if(|(part, _)| *part == line.part).map(|(_, layer)| layer);
        root = root.child(div().absolute().left(fx(p.x)).top(fy(p.y)).w(fx(p.w)).h(fy(CALLOUT_H)).child(el).children(hanging));
    }
    let empty = lines.is_empty();
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(root)
        .when(empty, |c| c.child(div().flex().justify_center().child(crate::ui::fields::meta_text(tr!("Nothing is set for this.")))))
}

impl Part {
    /// A face button's Xbox letter (by position: `glyph` draws it as the
    /// controller has it).
    pub(super) fn cap(self) -> &'static str {
        match self {
            Part::A => "A",
            Part::B => "B",
            Part::X => "X",
            Part::Y => "Y",
            _ => "",
        }
    }

    /// A face button's position.
    fn face(self) -> crate::console::kit::Face {
        use crate::console::kit::Face;
        match self {
            Part::B => Face::East,
            Part::X => Face::West,
            Part::Y => Face::North,
            _ => Face::South,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{place, routes, Model, Part, Side, CALLOUT_H};

    fn cross(p: (f32, f32), q: (f32, f32), r: (f32, f32), s: (f32, f32)) -> bool {
        let d = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
        let (d1, d2, d3, d4) = (d(r, s, p), d(r, s, q), d(p, q, r), d(p, q, s));
        (d1 * d2 < -1e-3) && (d3 * d4 < -1e-3)
    }

    #[test]
    fn leader_lines_never_cross() {
        use Part::*;
        let tabs: &[&[Part]] = &[
            &[Guide, RB, X, Y, DPad],
            &[View, Menu, X, Y, DPad],
            &[LB, RB, Guide],
            &[Guide, LB, RB, LStick, DPad, A, B, Y],
            &[LT, LB, LStick, DPad, RT, RB, Y, X, B, A, Menu],
            &[LT, LB, LStick, DPad, RT, RB, Y, X, A, B, Menu],
            &[LT, LB, LStick, DPad, RT, RB, Y, X, A, B, RStick, View, Guide, Menu],
        ];
        for (model, parts) in Model::ALL.iter().flat_map(|m| tabs.iter().map(move |t| (*m, *t))) {
            let placed = place(model, parts);
            let lines = routes(model, parts, &placed);
            for (i, line) in lines.iter().enumerate() {
                for other in placed.iter().filter(|p| p.index != i) {
                    for seg in line.windows(2) {
                        for n in 0..=50 {
                            let t = n as f32 / 50.;
                            let (x, y) = (seg[0].0 + (seg[1].0 - seg[0].0) * t, seg[0].1 + (seg[1].1 - seg[0].1) * t);
                            let inside =
                                x > other.x + 0.5 && x < other.x + other.w - 0.5 && y > other.y + 0.5 && y < other.y + CALLOUT_H - 0.5;
                            assert!(
                                !inside,
                                "{:?}'s line runs through {:?}'s callout in {parts:?} on {model:?}",
                                parts[i], parts[other.index]
                            );
                        }
                    }
                }
            }
            for (i, line) in lines.iter().enumerate() {
                let p = placed.iter().find(|p| p.index == i).expect("placed");
                let (x, y) = *line.last().expect("a line");
                let inside = x >= p.x - 0.01 && x <= p.x + p.w + 0.01 && y >= p.y - 0.01 && y <= p.y + CALLOUT_H + 0.01;
                assert!(inside, "{:?}'s line misses its callout in {parts:?} on {model:?}", parts[i]);
                let tops = parts.iter().filter(|p| model.route(**p).0 == Side::Top).count();
                if model.route(parts[i]).0 == Side::Top && tops <= 2 {
                    assert_eq!(line.len(), 2, "{:?}'s top line bends in {parts:?} on {model:?}", parts[i]);
                }
            }
            for (i, a) in lines.iter().enumerate() {
                for (j, b) in lines.iter().enumerate().skip(i + 1) {
                    if parts[i] == parts[j] {
                        continue;
                    }
                    for sa in a.windows(2) {
                        for sb in b.windows(2) {
                            assert!(
                                !cross(sa[0], sa[1], sb[0], sb[1]),
                                "{:?} and {:?} cross in {parts:?} on {model:?}",
                                parts[i],
                                parts[j]
                            );
                        }
                    }
                }
            }
        }
    }
}
