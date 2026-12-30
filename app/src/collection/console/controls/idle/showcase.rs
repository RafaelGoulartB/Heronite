//! A Showcase frame is a complete, local picture and logo or nothing.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_art::{custom_logo, logo_sources, store_logo};
use heronite_data::console_theme::Clock;
use heronite_data::organize::{GameExtras, Organize};
use heronite_data::{CollectionGame, Library};
use heronite_images::{ImageRef, Variant};

use super::super::super::hero::logo_element;
use super::{backdrop_size, seed, shuffle, Idle, IdleMode, Slide};
use crate::console::kit::{self, u};
use crate::console::look;
use crate::images::{logo_chain, ArtChains, ImageStore};
use crate::theme;

// Offline misses must never suppress a later request in the library.
const PREFIX: &str = "showcase:";

pub(super) fn cancel(images: &mut ImageStore) {
    images.invalidate(&[PREFIX.into()]);
}

/// Rule out games with no logo source before building the order.
pub(super) fn has_logo(game: &CollectionGame) -> bool {
    custom_logo(game).is_some()
        || store_logo(game).is_some()
        || game.tag_steam_id().is_some()
        || game.metadata.as_ref().and_then(|m| m.logo_url.as_deref()).is_some_and(|s| !s.is_empty())
}

/// Leave Steam's local folder lookup to the image worker. Never submit a URL.
fn local(mut chain: Vec<ImageRef>, cache: &Path) -> Vec<ImageRef> {
    for item in &mut chain {
        if let ImageRef::Url(url) = item {
            *item = ImageRef::File(heronite_images::cache_path(cache, url));
        }
    }
    chain
}

pub(super) enum Candidate {
    Loading,
    Failed,
    Ready(Arc<RenderImage>, Caption),
}

// Even a library of broken links should leave time for input between attempts.
const MAX_SKIPS: usize = 8;

pub(super) struct Session {
    pub(super) source: ArtChains,
    phase: Phase,
    skipped: usize,
}

impl Session {
    pub(super) fn new(source: ArtChains) -> Self {
        Self { source, phase: Phase::Seeking, skipped: 0 }
    }
}

enum Phase {
    Seeking,
    Loading(Instant),
    Showing(Instant),
}

#[derive(Debug, PartialEq)]
pub(super) enum Step {
    Wait(Duration),
    Cancel,
    Next,
}

impl Idle {
    fn current(&self) -> bool {
        self.cur.as_ref().is_some_and(|s| Some(&s.key) == self.order.get(self.at))
    }

    /// Only a committed picture spends a place in the round. The display
    /// interval starts when both images are ready, even after a slow load.
    pub(super) fn advance_showcase(&mut self, now: Instant, seed: u64) -> Step {
        let Some(show) = &mut self.showcase else { return Step::Next };
        match show.phase {
            Phase::Showing(end) | Phase::Loading(end) if now < end => {
                // A load may finish while the timer sleeps.
                return Step::Wait((end - now).min(self.slide));
            }
            _ => {}
        }
        show.skipped = 0;
        match std::mem::replace(&mut show.phase, Phase::Seeking) {
            Phase::Showing(_) => {
                self.at += 1;
                self.wrap(seed);
            }
            Phase::Loading(_) => {
                self.shown = self.turns;
                self.reject(seed);
                return Step::Cancel;
            }
            // Move the clock even if the entire batch was broken.
            Phase::Seeking => self.shown = self.turns,
        }
        Step::Next
    }

    fn wrap(&mut self, seed: u64) {
        if self.at == self.order.len() {
            shuffle(&mut self.order, seed);
            self.at = 0;
        }
        // The first pick can fail, putting the last game back at the front.
        if self.at == 0 && self.order.len() > 1 && self.current() {
            self.order.swap(0, 1);
        }
    }

    /// Remove once for this session, without consuming another turn.
    fn reject(&mut self, seed: u64) {
        // Only the unvisited tail changes. No shifting a large library.
        self.order.swap_remove(self.at);
        self.wrap(seed);
        if self.order.is_empty() {
            self.mode = IdleMode::Dim;
            self._slides = Task::ready(());
            self.cur = None;
            self.prev = None;
        }
    }

    pub(super) fn resolve(&mut self, now: Instant, mut load: impl FnMut(&SharedString) -> Candidate) {
        while let Some(key) = self.order.get(self.at) {
            let same = self.current();
            let Some(show) = &mut self.showcase else { return };
            if matches!(show.phase, Phase::Showing(_)) {
                return;
            }
            if same {
                // With one usable game, move the clock without reloading the pictures.
                show.phase = Phase::Showing(now + self.slide);
                self.shown = self.turns;
                return;
            }
            if show.skipped == MAX_SKIPS {
                return;
            }
            match load(key) {
                Candidate::Failed => {
                    show.skipped += 1;
                    show.phase = Phase::Seeking;
                    self.reject(seed());
                }
                Candidate::Loading => {
                    // Bound a stalled worker independently of the normal slide tick.
                    if matches!(show.phase, Phase::Seeking) {
                        show.phase = Phase::Loading(now + (self.slide * 2).max(Duration::from_secs(15)));
                    }
                    return;
                }
                Candidate::Ready(art, caption) => {
                    show.phase = Phase::Showing(now + self.slide);
                    self.commit(Slide { key: key.clone(), art, caption: Some(caption) });
                    return;
                }
            }
        }
    }
}

fn logo_size() -> (f32, f32) {
    let width = (kit::vw() * 0.39).min(560.);
    (width, width * 0.31)
}

fn unavailable(images: &mut ImageStore, id: &SharedString) -> Candidate {
    if !images.is_failed(id) {
        return Candidate::Loading;
    }
    // The order already drops this game for the session. Don't keep a second
    // list of all the missing images in the shared cache.
    images.invalidate(&[id.to_string()]);
    Candidate::Failed
}

/// Try the smaller image first. Only the current candidate can queue a decode.
pub(super) fn load(
    images: &mut ImageStore,
    art: &ArtChains,
    lib: Option<&Library>,
    extras: &GameExtras,
    key: &SharedString,
    window: &Window,
) -> Candidate {
    let Some(lib) = lib else { return Candidate::Failed };
    let Some(game) = lib.get(key) else { return Candidate::Failed };
    let scale = kit::scale() * window.scale_factor();
    let (w, h) = logo_size();
    let (w, h) = ((w * scale).round() as u32, (h * scale).round() as u32);
    let id = format!("{PREFIX}logo:{key}:{w}x{h}").into();
    let sources = || {
        // This can check local paths. Do it once for the candidate, never for the whole order.
        if !art.has_stage(key) {
            return Vec::new();
        }
        let folder = &lib.settings.screenshots.folder;
        let shots = (!folder.is_empty()).then(|| Path::new(folder));
        let sources = logo_sources(&lib.paths, shots, dirs::home_dir().as_deref(), game);
        local(logo_chain(&sources), &lib.paths.images_cache_dir())
    };
    let Some(logo) = images.get_or_request(&id, sources, w, h, Variant::Fit { ink: None }, 150) else {
        return unavailable(images, &id);
    };
    let (w, h) = backdrop_size(window);
    let id = format!("{PREFIX}art:{key}:{w}x{h}").into();
    let sources = || local(art.stage(key), &lib.paths.images_cache_dir());
    let Some(picture) = images.get_or_request(&id, sources, w, h, Variant::Stage { blur_px: 0., saturation: 1. }, 1000) else {
        return unavailable(images, &id);
    };
    if !visible(&logo, &picture) {
        return Candidate::Failed;
    }
    let caption = Caption::new(logo, game, extras);
    Candidate::Ready(picture, caption)
}

// A transparent mark or a blank stage (flattened over black) can decode successfully.
fn visible(logo: &RenderImage, stage: &RenderImage) -> bool {
    logo.as_bytes(0).is_some_and(|b| b.as_chunks::<4>().0.iter().any(|p| p[3] != 0))
        && stage.as_bytes(0).is_some_and(|b| b.as_chunks::<4>().0.iter().any(|p| p[..3] != [0; 3]))
}

pub(super) struct Caption {
    logo: Arc<RenderImage>,
    system: Option<SharedString>,
    genre: Option<SharedString>,
}

impl Caption {
    fn new(logo: Arc<RenderImage>, game: &CollectionGame, extras: &GameExtras) -> Self {
        let org = Organize { extras: Some(extras), ..Default::default() };
        let platforms = game.metadata.iter().flat_map(|m| &m.platforms).map(String::as_str);
        let system = org
            .system(game)
            .into_iter()
            .chain(platforms)
            .chain(game.game.install.platform.as_deref())
            .map(str::trim)
            .find(|s| !s.is_empty());
        let genre = game.genres().into_iter().map(str::trim).find(|s| !s.is_empty());
        Self { logo, system: system.map(|s| s.to_uppercase().into()), genre: genre.map(|g| g.to_owned().into()) }
    }

    pub(super) fn render(&self, window: &Window, turn: usize) -> Div {
        let (w, h) = logo_size();
        let (top, right) = caption_corner(turn);
        let logo = logo_element(ImageSource::Render(self.logo.clone()), w, h, window);
        let facts = div()
            .flex()
            .items_center()
            .gap(u(14.))
            .w_full()
            .when(right, |d| d.justify_end())
            .children(self.system.as_ref().map(|system| {
                kit::wordmark(system)
                    .text_size(u(17.))
                    .text_color(theme::white_a(0.96))
                    .max_w(relative(if self.genre.is_some() { 0.56 } else { 1. }))
                    .truncate()
            }))
            .when(self.system.is_some() && self.genre.is_some(), |d| {
                d.child(div().flex_none().w(u(4.)).h(u(4.)).rounded_full().bg(theme::white_a(0.72)))
            })
            .children(
                self.genre.clone().map(|genre| div().min_w_0().text_size(u(19.)).text_color(theme::white_a(0.88)).truncate().child(genre)),
            );
        let caption = corner(
            div().w(u(w)).flex().flex_col().gap(u(14.)).child(logo).when(self.system.is_some() || self.genre.is_some(), |d| d.child(facts)),
            top,
            right,
        );
        div()
            .absolute()
            .inset_0()
            .bg(linear_gradient(
                if top { 180. } else { 0. },
                linear_color_stop(theme::black_a(0.77), 0.),
                linear_color_stop(theme::black_a(0.), 0.54),
            ))
            .child(caption)
            .children(clock(!top, !right))
    }
}

/// Adjacent corners keep the incoming clock off the outgoing logo during a fade.
fn caption_corner(turn: usize) -> (bool, bool) {
    (turn % 4 >= 2, matches!(turn % 4, 1 | 2))
}

fn corner(block: Div, top: bool, right: bool) -> Div {
    let side = u(kit::vw() * 0.06);
    let block = block.absolute();
    let block = if top { block.top(relative(0.08)) } else { block.bottom(relative(0.08)) };
    if right {
        block.right(side).items_end()
    } else {
        block.left(side).items_start()
    }
}

fn clock(top: bool, right: bool) -> Option<Div> {
    let interface = &look::theme().interface;
    if interface.clock == Clock::Off {
        return None;
    }
    let now = chrono::Local::now();
    let time = now.format(heronite_i18n::time_pattern()).to_string();
    let block = div()
        .flex()
        .flex_col()
        .whitespace_nowrap()
        .font_family(kit::heading_font())
        .text_color(white())
        .child(div().font_weight(theme::W_BOLD).text_size(u(47.)).line_height(u(52.)).child(time))
        .when(interface.date, |d| {
            d.child(
                div()
                    .text_size(u(20.))
                    .text_color(theme::white_a(0.91))
                    .child(heronite_data::text::DateLocale::current().short(now.date_naive())),
            )
        });
    Some(
        div()
            .absolute()
            .inset_0()
            .bg(linear_gradient(
                if top { 180. } else { 0. },
                linear_color_stop(theme::black_a(0.54), 0.),
                linear_color_stop(theme::black_a(0.), 0.35),
            ))
            .child(corner(block, top, right)),
    )
}

#[cfg(test)]
mod tests;
