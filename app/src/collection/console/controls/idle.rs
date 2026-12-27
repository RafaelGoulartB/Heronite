use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{Idle as IdleMode, IdleGames};
use heronite_images::Variant;

use super::super::super::CollectionView;
use super::super::backdrop::{backdrop_id, backdrop_size};
use crate::console::kit::{self, u};
use crate::console::{look, motion, themes};
use crate::theme;

/// The zoom moves a few pixels a second (under half a pixel a frame at 15):
/// as smooth as at 60, for a quarter of the work over the hours a screen
/// saver can stay up.
const SLIDE_FPS: f32 = 15.;
const MAX_SLIDES: usize = 60;

pub(super) struct Idle {
    mode: IdleMode,
    /// Games whose art is shown, in a shuffled order.
    order: Vec<SharedString>,
    at: usize,
    /// Pictures asked for so far, and the turn of the one on screen (the
    /// clock moves with each one, even when the same game shows again).
    turns: usize,
    shown: usize,
    /// How long each picture stays.
    slide: Duration,
    /// The art on screen (and the one before it, under the fade).
    cur: Option<(SharedString, Arc<RenderImage>)>,
    prev: Option<Arc<RenderImage>>,
    _slides: Task<()>,
}

/// The corner of the clock on turn `turns`, `(top, right)`: it goes round
/// the screen, so nothing stays lit in one place on an OLED screen.
fn clock_corner(turns: usize) -> (bool, bool) {
    match turns % 4 {
        0 => (false, false),
        1 => (true, true),
        2 => (false, true),
        _ => (true, false),
    }
}

/// `keys` in a random order for `seed` (xorshift Fisher-Yates), at most `MAX_SLIDES`.
fn shuffled(mut keys: Vec<SharedString>, seed: u64) -> Vec<SharedString> {
    let mut x = seed | 1;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for i in (1..keys.len()).rev() {
        keys.swap(i, (next() % (i as u64 + 1)) as usize);
    }
    keys.truncate(MAX_SLIDES);
    keys
}

impl CollectionView {
    /// Shows the idle screen of `mode` (Attract falls back to Dim without art).
    pub(super) fn start_idle(&mut self, mode: IdleMode, cx: &mut Context<Self>) {
        if mode == IdleMode::Off || self.console.controls.idle.is_some() {
            return;
        }
        let (games, slide) = themes::read(&self.app_paths, |p| (p.idle_games, p.idle_slide()));
        let order = if mode == IdleMode::Attract { self.idle_order(games) } else { Vec::new() };
        let mode = if order.is_empty() { IdleMode::Dim } else { mode };
        let slides = cx.spawn(async move |this, cx| {
            // Dim has nothing to advance.
            if mode == IdleMode::Dim {
                return;
            }
            loop {
                cx.background_executor().timer(slide).await;
                if this.update(cx, |this, cx| this.next_slide(cx)).is_err() {
                    break;
                }
            }
        });
        self.console.controls.idle = Some(Idle { mode, order, at: 0, turns: 0, shown: 0, slide, cur: None, prev: None, _slides: slides });
        cx.notify();
    }

    /// The games of `games` that have art, shuffled.
    fn idle_order(&self, games: IdleGames) -> Vec<SharedString> {
        let mut keys: Vec<SharedString> = self
            .console_games(games.as_str())
            .iter()
            .map(|g| SharedString::from(g.key.clone()))
            .filter(|k| self.art.has_stage(k))
            .collect();
        keys.sort();
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(7, |d| d.as_nanos() as u64);
        shuffled(keys, seed)
    }

    fn game_title(&self, key: &SharedString) -> SharedString {
        self.lib.as_ref().and_then(|l| l.get(key)).map_or(SharedString::default(), |g| g.title.clone().into())
    }

    fn next_slide(&mut self, cx: &mut Context<Self>) {
        let Some(idle) = self.console.controls.idle.as_mut().filter(|i| !i.order.is_empty()) else { return };
        idle.at = (idle.at + 1) % idle.order.len();
        idle.turns += 1;
        cx.notify();
    }

    /// The idle layer, drawn over everything while it shows.
    pub(in super::super) fn render_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let idle = self.console.controls.idle.as_ref()?;
        let (mode, key) = (idle.mode, idle.order.get(idle.at).cloned());
        let layer = div()
            .id("console-idle")
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::black_a(if mode == IdleMode::Dim { 0.92 } else { 1. }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.console_activity(cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.console_pointer_moved(e.position, cx)));
        let layer = match (mode, key) {
            (IdleMode::Attract, Some(key)) => {
                let picture = self.slide(&key, window);
                layer.child(picture).child(self.idle_clock())
            }
            _ => layer,
        };
        Some(motion::fade_in("console-idle", layer, 1400))
    }

    /// The picture of `key` (slowly growing) once it is ready, fading in over
    /// the last one, darker on the side of the clock.
    fn slide(&mut self, key: &SharedString, window: &Window) -> Div {
        let size = crate::ui::content_size(window);
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        let (pw, ph) = backdrop_size(window);
        // The id of the console background with no blur: the texture is shared.
        let id = backdrop_id(Some(key), "art", (pw, ph), 0.);
        let art = &self.art;
        let ready = self.images.get_or_request(&id, || art.stage(key), pw, ph, Variant::Stage { blur_px: 0., saturation: 1. }, 1000);
        let (cur, prev, slide, top) = match self.console.controls.idle.as_mut() {
            Some(idle) => {
                if let Some(img) = ready {
                    if idle.cur.as_ref().is_none_or(|(k, _)| k != key) {
                        idle.prev = idle.cur.take().map(|(_, i)| i);
                        idle.cur = Some((key.clone(), img));
                    }
                    idle.shown = idle.turns;
                }
                (idle.cur.clone(), idle.prev.clone(), idle.slide, clock_corner(idle.shown).0)
            }
            None => (None, None, Duration::ZERO, false),
        };
        let still = move |i: Arc<RenderImage>| {
            img(ImageSource::Render(i)).absolute().left(px(0.)).top(px(0.)).w(px(w)).h(px(h)).object_fit(ObjectFit::Cover)
        };
        let drift = move |i: Arc<RenderImage>, tag: SharedString| -> AnyElement {
            if !motion::on() {
                return still(i).into_any_element();
            }
            // Grows 6% over the slide, from the centre.
            let pic = img(ImageSource::Render(i)).absolute().object_fit(ObjectFit::Cover);
            pic.with_animation(tag, Animation::new(slide + Duration::from_secs(2)).with_max_fps(SLIDE_FPS), move |el, t| {
                el.left(px(-w * 0.03 * t)).top(px(-h * 0.03 * t)).w(px(w * (1. + 0.06 * t))).h(px(h * (1. + 0.06 * t)))
            })
            .into_any_element()
        };
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .children(prev.map(|i| still(i).into_any_element()))
            .children(cur.map(|(k, i)| {
                let tag = SharedString::from(format!("idle-slide-{k}"));
                motion::fade_in(SharedString::from(format!("idle-fade-{k}")), div().absolute().inset_0().child(drift(i, tag)), 1600)
            }))
            .child(div().absolute().inset_0().bg(linear_gradient(
                if top { 180. } else { 0. },
                linear_color_stop(theme::black_a(0.8), 0.),
                linear_color_stop(theme::black_a(0.), 0.5),
            )))
    }

    /// The clock (as the theme sets it) and the game on screen, in the
    /// corner of its turn ([`clock_corner`]).
    fn idle_clock(&self) -> Div {
        let idle = self.console.controls.idle.as_ref();
        let title = idle.and_then(|i| i.cur.as_ref()).map_or(SharedString::default(), |(k, _)| self.game_title(k));
        let (top, right) = clock_corner(idle.map_or(0, |i| i.shown));
        let block = div().absolute().flex().flex_col().gap(u(4.)).when(right, |d| d.items_end());
        let block = if top { block.top(u(56.)) } else { block.bottom(u(56.)) };
        let block = if right { block.right(u(64.)) } else { block.left(u(64.)) };
        block
            .child(
                div()
                    .font_family(kit::heading_font())
                    .font_weight(theme::W_BOLD)
                    .text_size(u(72.))
                    .text_color(if kit::light() { white() } else { theme::text_primary().into() })
                    .children(look::clock_text(chrono::Local::now())),
            )
            .child(
                div()
                    .text_size(u(18.))
                    .text_color(if kit::light() { theme::white_a(0.7) } else { theme::text_muted().into() })
                    .child(title),
            )
    }
}
