mod showcase;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{Idle as IdleMode, IdleGames, IdleLayout};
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
const LAYER_FADE_MS: u64 = 1400;

pub(super) struct Idle {
    mode: IdleMode,
    showcase: Option<showcase::Session>,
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
    cur: Option<Slide>,
    prev: Option<(Slide, usize)>,
    _slides: Task<()>,
}

struct Slide {
    key: SharedString,
    art: Arc<RenderImage>,
    caption: Option<showcase::Caption>,
}

impl Idle {
    fn commit(&mut self, slide: Slide) {
        if self.cur.as_ref().is_none_or(|s| s.key != slide.key) {
            self.prev = self.cur.replace(slide).map(|s| (s, self.shown));
        }
        self.shown = self.turns;
    }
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

fn seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(7, |d| d.as_nanos() as u64)
}

/// In-place xorshift Fisher-Yates.
fn shuffle(keys: &mut [SharedString], seed: u64) {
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
}

fn shuffled(mut keys: Vec<SharedString>, layout: IdleLayout, seed: u64) -> Vec<SharedString> {
    keys.sort();
    if layout == IdleLayout::Showcase {
        keys.dedup();
    }
    shuffle(&mut keys, seed);
    if layout == IdleLayout::Classic {
        keys.truncate(MAX_SLIDES);
    }
    keys
}

impl CollectionView {
    /// Shows the idle screen of `mode` (Attract falls back to Dim without art).
    pub(super) fn start_idle(&mut self, mode: IdleMode, cx: &mut Context<Self>) {
        if mode == IdleMode::Off || self.console.controls.idle.is_some() {
            return;
        }
        let (games, slide, layout) = themes::read(&self.app_paths, |p| (p.idle_games, p.idle_slide(), p.idle_layout));
        let showcase = (mode == IdleMode::Attract && layout == IdleLayout::Showcase).then(|| showcase::Session::new(self.art.clone()));
        let order = if mode == IdleMode::Attract { self.idle_order(games, layout) } else { Vec::new() };
        let mode = if order.is_empty() { IdleMode::Dim } else { mode };
        let first = if showcase.is_some() { showcase::RETRY } else { slide };
        let slides = if mode == IdleMode::Attract { Self::slide_timer(first, cx) } else { Task::ready(()) };
        self.console.controls.idle =
            Some(Idle { mode, showcase, order, at: 0, turns: 0, shown: 0, slide, cur: None, prev: None, _slides: slides });
        cx.notify();
    }

    fn slide_timer(mut delay: Duration, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(delay).await;
            let Ok(Some(next)) = this.update(cx, |this, cx| this.next_slide(cx)) else { break };
            delay = next;
        })
    }

    pub(in super::super) fn stop_idle(&mut self) -> bool {
        let Some(idle) = self.console.controls.idle.take() else { return false };
        if idle.showcase.is_some() {
            drop(idle);
            showcase::cancel(&mut self.images);
        }
        true
    }

    /// The games of `games` that have art, shuffled.
    fn idle_order(&self, games: IdleGames, layout: IdleLayout) -> Vec<SharedString> {
        let keys = self
            .idle_games(games.as_str())
            .iter()
            .filter(|g| match layout {
                IdleLayout::Classic => self.art.has_stage(&g.key),
                IdleLayout::Showcase => showcase::has_logo(g) && heronite_data::art::has_stage_source(g),
            })
            .map(|g| SharedString::from(g.key.clone()))
            .collect::<Vec<_>>();
        shuffled(keys, layout, seed())
    }

    fn game_title(&self, key: &SharedString) -> SharedString {
        self.lib.as_ref().and_then(|l| l.get(key)).map_or(SharedString::default(), |g| g.title.clone().into())
    }

    fn next_slide(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        let idle = self.console.controls.idle.as_mut().filter(|i| !i.order.is_empty())?;
        let delay = if idle.showcase.is_some() {
            match idle.advance_showcase(Instant::now(), seed()) {
                showcase::Step::Wait(delay) => return Some(delay),
                showcase::Step::Cancel(ids) => idle.discard(&mut self.images, &ids),
                showcase::Step::Next => {}
            }
            showcase::RETRY
        } else {
            idle.at = (idle.at + 1) % idle.order.len();
            idle.turns += 1;
            idle.slide
        };
        cx.notify();
        Some(delay)
    }

    /// The idle layer, drawn over everything while it shows.
    pub(in super::super) fn render_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let idle = self.console.controls.idle.as_ref()?;
        if idle.showcase.as_ref().is_some_and(|show| !show.source.same_as(&self.art)) {
            let games = themes::read(&self.app_paths, |p| p.idle_games);
            let keys = self.idle_order(games, IdleLayout::Showcase);
            let idle = self.console.controls.idle.as_mut()?;
            let was_dim = idle.mode == IdleMode::Dim;
            idle.reload_showcase(self.art.clone(), keys, &mut self.images);
            if was_dim && idle.mode == IdleMode::Attract {
                idle._slides = Self::slide_timer(showcase::RETRY, cx);
            }
        }
        let idle = self.console.controls.idle.as_mut()?;
        if let Some(show) = &mut idle.showcase {
            show.start_layer(Instant::now());
        }
        if idle.mode == IdleMode::Attract {
            if let Some(show) = &idle.showcase {
                let generation = show.generation;
                if idle.needs_pair() {
                    idle.resolve(Instant::now(), |key, pending| {
                        showcase::load(
                            &mut self.images,
                            &self.art,
                            self.lib.as_deref(),
                            &self.game_extras,
                            key,
                            pending,
                            generation,
                            window,
                        )
                    });
                    idle.pin_slides(&mut self.images);
                }
            } else if let Some(key) = idle.order.get(idle.at) {
                let (pw, ph) = backdrop_size(window);
                // The id of the console background with no blur: the texture is shared.
                let id = backdrop_id(Some(key), "art", (pw, ph), 0.);
                let art = &self.art;
                if let Some(img) =
                    self.images.get_or_request(&id, || art.stage(key), pw, ph, Variant::Stage { blur_px: 0., saturation: 1. }, 1000)
                {
                    idle.commit(Slide { key: key.clone(), art: img, caption: None });
                }
            }
        }
        // Use the existing dim screen until Showcase has a complete picture.
        let dim = idle.mode == IdleMode::Dim || (idle.showcase.is_some() && idle.cur.is_none());
        let fade_first = idle.showcase.as_ref().is_some_and(|show| show.fade_first);
        let layer = div()
            .id("console-idle")
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::black_a(if dim || fade_first { 0.92 } else { 1. }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.console_activity(cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.console_pointer_moved(e.position, cx)));
        let layer = layer.when(!dim, |d| d.child(idle.render_slide(window, fade_first)));
        let layer = layer.when(!dim && idle.showcase.is_none(), |d| d.child(self.idle_clock()));
        Some(motion::fade_in("console-idle", layer, LAYER_FADE_MS))
    }
}

impl Idle {
    /// Both layouts use the same drift and fade. A Showcase logo fades with its art.
    fn render_slide(&self, window: &Window, fade_first: bool) -> Div {
        let size = crate::ui::content_size(window);
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        let (slide, top) = (self.slide, clock_corner(self.shown).0);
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
            .children(self.prev.as_ref().map(|(s, _)| still(s.art.clone()).into_any_element()))
            .children(self.prev.as_ref().and_then(|(s, turn)| s.caption.as_ref().map(|c| c.render(window, *turn))))
            .children(self.cur.as_ref().map(|s| {
                let tag = SharedString::from(format!("idle-slide-{}", s.key));
                let frame = div()
                    .absolute()
                    .inset_0()
                    .child(drift(s.art.clone(), tag))
                    .children(s.caption.as_ref().map(|c| c.render(window, self.shown)));
                if s.caption.is_some() && self.prev.is_none() && !fade_first {
                    return frame.into_any_element();
                }
                motion::fade_in(SharedString::from(format!("idle-fade-{}", s.key)), frame, 1600)
            }))
            .when(self.showcase.is_none(), |d| {
                d.child(div().absolute().inset_0().bg(linear_gradient(
                    if top { 180. } else { 0. },
                    linear_color_stop(theme::black_a(0.8), 0.),
                    linear_color_stop(theme::black_a(0.), 0.5),
                )))
            })
    }
}

impl CollectionView {
    /// The clock (as the theme sets it) and the game on screen, in the
    /// corner of its turn ([`clock_corner`]).
    fn idle_clock(&self) -> Div {
        let idle = self.console.controls.idle.as_ref();
        let title = idle.and_then(|i| i.cur.as_ref()).map_or(SharedString::default(), |s| self.game_title(&s.key));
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
