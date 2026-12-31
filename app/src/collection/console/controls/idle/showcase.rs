//! A Showcase frame is a complete, local picture and logo or nothing.

use std::collections::HashSet;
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
    images.set_pinned([]);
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

type Ids = [SharedString; 2];

/// Keep the original dimensions through a resize, including for cancellation.
#[derive(Clone)]
pub(super) struct Request {
    ids: Ids,
    logo: (u32, u32),
    art: (u32, u32),
}

impl Request {
    fn new(key: &str, generation: u64, logo: (u32, u32), art: (u32, u32)) -> Self {
        let id = |kind: &str, (w, h)| format!("{PREFIX}{kind}:{key}:{w}x{h}:{generation}").into();
        Self { ids: [id("logo", logo), id("art", art)], logo, art }
    }
}

pub(super) enum Candidate {
    Loading(Request),
    Failed,
    Ready(Arc<RenderImage>, Caption),
}

// Even a library of broken links should leave time for input between attempts.
const MAX_SKIPS: usize = 8;
pub(super) const RETRY: Duration = Duration::from_secs(1);

pub(super) struct Session {
    pub(super) source: ArtChains,
    pub(super) generation: u64,
    rejected: HashSet<SharedString>,
    // Keep the visited prefix in place until the round ends, even across reloads.
    removed: HashSet<SharedString>,
    rotate_at: Instant,
    layer_end: Option<Instant>,
    pub(super) fade_first: bool,
    phase: Phase,
    skipped: usize,
}

impl Session {
    pub(super) fn new(source: ArtChains) -> Self {
        Self {
            source,
            generation: 0,
            rejected: HashSet::new(),
            removed: HashSet::new(),
            rotate_at: Instant::now(),
            layer_end: None,
            fade_first: false,
            phase: Phase::Seeking,
            skipped: 0,
        }
    }

    pub(super) fn start_layer(&mut self, now: Instant) {
        self.layer_end.get_or_insert_with(|| now + Duration::from_millis(super::LAYER_FADE_MS));
    }
}

enum Phase {
    Seeking,
    Loading(Instant, Request),
    Showing(Instant),
}

#[derive(Debug, PartialEq)]
pub(super) enum Step {
    Wait(Duration),
    Cancel(Ids),
    Next,
}

impl Idle {
    /// Refresh only the unvisited tail. A removed slide can finish its turn,
    /// but must not come back at the next shuffle.
    /// Returns whether the slide timer needs restarting after Dim.
    pub(super) fn reload_showcase(&mut self, source: ArtChains, keys: Vec<SharedString>, images: &mut ImageStore) -> bool {
        let Some(show) = &mut self.showcase else { return false };
        let was_dim = self.mode == IdleMode::Dim;
        show.source = source;
        // A replacement may share a key with the picture still under the fade.
        show.generation += 1;
        let showing = matches!(show.phase, Phase::Showing(_));
        if !showing {
            show.phase = Phase::Seeking;
        }
        let mut available: HashSet<_> = keys.iter().filter(|k| !show.rejected.contains(*k)).collect();
        show.removed.clear();
        if available.is_empty() {
            self.dim();
        } else {
            let visited = self.at + usize::from(showing);
            for key in &self.order[..visited] {
                if !available.remove(key) {
                    show.removed.insert(key.clone());
                }
            }
            let mut tail = self.order.split_off(visited);
            tail.retain(|key| available.remove(key));
            self.order.extend(tail);
            self.order.extend(keys.iter().filter(|k| available.contains(*k)).cloned());
            self.mode = IdleMode::Attract;
            if !showing {
                self.wrap(seed());
            }
        }
        // Invalidate pending and cached images from the old library, never
        // those still displayed. The same candidate can be retried immediately.
        self.pin_slides(images);
        images.invalidate(&[PREFIX.into()]);
        was_dim && self.mode == IdleMode::Attract
    }

    pub(super) fn needs_pair(&self) -> bool {
        self.showcase.as_ref().is_some_and(|s| !matches!(s.phase, Phase::Showing(_)))
    }

    pub(super) fn pin_slides(&self, images: &mut ImageStore) {
        let slides = self.cur.iter().chain(self.prev.iter().map(|(s, _)| s));
        let held = slides.filter_map(|s| s.caption.as_ref()).flat_map(|c| &c.ids);
        let pending = self.showcase.iter().filter_map(|s| match &s.phase {
            Phase::Loading(_, request) => Some(&request.ids),
            _ => None,
        });
        images.set_pinned(held.chain(pending.flatten()));
    }

    pub(super) fn discard(&self, images: &mut ImageStore, ids: &Ids) {
        self.pin_slides(images);
        images.invalidate_ids(ids);
    }

    fn current(&self) -> bool {
        self.cur.as_ref().is_some_and(|s| Some(&s.key) == self.order.get(self.at))
    }

    /// Only a committed picture spends a place in the round. The display
    /// interval starts when both images are ready, even after a slow load.
    pub(super) fn advance_showcase(&mut self, now: Instant, seed: u64) -> Step {
        let Some(show) = &mut self.showcase else { return Step::Next };
        match show.phase {
            Phase::Showing(end) if now < end => return Step::Wait(end - now),
            // A batch can fail while this timer sleeps.
            Phase::Loading(end, _) if now < end => return Step::Wait((end - now).min(RETRY)),
            _ => {}
        }
        show.skipped = 0;
        // Retrying missing pictures is independent of the clock's OLED rotation.
        if self.cur.is_some() && !matches!(show.phase, Phase::Showing(_)) && now >= show.rotate_at {
            self.shown += 1;
            self.turns = self.shown;
            show.rotate_at = now + self.slide;
        }
        match std::mem::replace(&mut show.phase, Phase::Seeking) {
            Phase::Showing(_) => {
                self.turns = self.shown + 1;
                show.rotate_at = now + self.slide;
                self.at += 1;
                self.wrap(seed);
            }
            Phase::Loading(_, request) => {
                self.reject(seed);
                return Step::Cancel(request.ids);
            }
            Phase::Seeking => {}
        }
        Step::Next
    }

    fn wrap(&mut self, seed: u64) {
        if self.at == self.order.len() {
            if let Some(show) = &mut self.showcase {
                self.order.retain(|k| !show.removed.contains(k));
                show.removed.clear();
            }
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
        let key = self.order.swap_remove(self.at);
        if let Some(show) = &mut self.showcase {
            show.rejected.insert(key);
        }
        self.wrap(seed);
        if self.order.is_empty() {
            self.dim();
        }
    }

    fn dim(&mut self) {
        self.mode = IdleMode::Dim;
        self._slides = Task::ready(());
        self.cur = None;
        self.prev = None;
        self.at = 0;
        self.order.clear();
        if let Some(show) = &mut self.showcase {
            show.phase = Phase::Seeking;
            show.skipped = 0;
        }
    }

    pub(super) fn resolve(&mut self, now: Instant, mut load: impl FnMut(&SharedString, Option<&Request>) -> Candidate) {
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
            let pending = match &show.phase {
                Phase::Loading(_, request) => Some(request),
                _ => None,
            };
            match load(key, pending) {
                Candidate::Failed => {
                    show.skipped += 1;
                    show.phase = Phase::Seeking;
                    self.reject(seed());
                }
                Candidate::Loading(request) => {
                    // Bound a stalled worker independently of the normal slide tick.
                    if matches!(show.phase, Phase::Seeking) {
                        show.phase = Phase::Loading(now + (self.slide * 2).max(Duration::from_secs(15)), request);
                    }
                    return;
                }
                Candidate::Ready(art, caption) => {
                    // Let the layer do the first fade unless it has already settled on Dim.
                    show.fade_first = self.cur.is_none() && show.layer_end.is_some_and(|end| now >= end);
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

fn unavailable(images: &mut ImageStore, id: &SharedString, request: &Request) -> Candidate {
    if !images.is_failed(id) {
        return Candidate::Loading(request.clone());
    }
    // The order already drops this game for the session. Don't keep a second
    // list of all the missing images in the shared cache.
    images.invalidate_ids(&request.ids);
    Candidate::Failed
}

/// Try the smaller image first. Only the current candidate can queue a decode.
pub(super) fn load(
    images: &mut ImageStore,
    art: &ArtChains,
    lib: Option<&Library>,
    extras: &GameExtras,
    key: &SharedString,
    pending: Option<&Request>,
    generation: u64,
    window: &Window,
) -> Candidate {
    let Some(lib) = lib else { return Candidate::Failed };
    let Some(game) = lib.get(key) else { return Candidate::Failed };
    let request = pending.cloned().unwrap_or_else(|| {
        let scale = kit::scale() * window.scale_factor();
        let (w, h) = logo_size();
        Request::new(key, generation, ((w * scale).round() as u32, (h * scale).round() as u32), backdrop_size(window))
    });
    let [logo_id, art_id] = &request.ids;
    let sources = || {
        // This can check local paths. Do it once for the candidate, never for the whole order.
        if !art.has_backdrop(key) {
            return Vec::new();
        }
        let folder = &lib.settings.screenshots.folder;
        let shots = (!folder.is_empty()).then(|| Path::new(folder));
        let sources = logo_sources(&lib.paths, shots, dirs::home_dir().as_deref(), game);
        local(logo_chain(&sources), &lib.paths.images_cache_dir())
    };
    let (w, h) = request.logo;
    let Some(logo) = images.loaded(logo_id).or_else(|| images.get_or_request(logo_id, sources, w, h, Variant::Fit { ink: None }, 150))
    else {
        return unavailable(images, logo_id, &request);
    };
    let (w, h) = request.art;
    let sources = || local(art.backdrop(key), &lib.paths.images_cache_dir());
    let Some(picture) = images
        .loaded(art_id)
        .or_else(|| images.get_or_request(art_id, sources, w, h, Variant::Stage { blur_px: 0., saturation: 1. }, 1000))
    else {
        return unavailable(images, art_id, &request);
    };
    if !visible(&logo, &picture) {
        return Candidate::Failed;
    }
    let caption = Caption::new(logo, request.ids, game, extras);
    Candidate::Ready(picture, caption)
}

// A transparent mark or a blank stage (flattened over black) can decode successfully.
fn visible(logo: &RenderImage, stage: &RenderImage) -> bool {
    logo.as_bytes(0).is_some_and(|b| b.as_chunks::<4>().0.iter().any(|p| p[3] != 0))
        && stage.as_bytes(0).is_some_and(|b| b.as_chunks::<4>().0.iter().any(|p| p[..3] != [0; 3]))
}

pub(super) struct Caption {
    ids: Ids,
    logo: Arc<RenderImage>,
    system: Option<SharedString>,
    genre: Option<SharedString>,
}

impl Caption {
    fn new(logo: Arc<RenderImage>, ids: Ids, game: &CollectionGame, extras: &GameExtras) -> Self {
        let org = Organize { extras: Some(extras), ..Default::default() };
        let system = if game.launch_kind.as_deref() == Some("emulator") {
            org.system(game).map(str::to_uppercase)
        } else {
            Some(org.platform(game).to_uppercase())
        };
        let genre = game.genres().into_iter().map(str::trim).find(|s| !s.is_empty());
        Self { ids, logo, system: system.map(SharedString::from), genre: genre.map(|g| g.to_owned().into()) }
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
