use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_data::appearance::{Accent, Appearance, AutoViewState, BackgroundSource, SLIDESHOW_SECS};
use heronite_images::{ImageRef, Variant};

use super::CollectionView;
use crate::theme;

#[derive(Default)]
pub(super) struct LookState {
    /// The appearance the cards were last built with.
    applied: Option<Appearance>,
    /// Count of slideshow steps; picks the screenshot behind the Collection.
    pub slide: usize,
    slideshow: Option<Task<()>>,
    auto_view: AutoViewState,
    opening: Option<(WindowBounds, Instant)>,
    /// Light or not, and the custom colours, the widgets' theme was last applied with.
    scheme: Option<(bool, Option<heronite_data::appearance::Palette>)>,
    pub theme_epoch: u64,
}

impl LookState {
    pub(super) fn new(opening: WindowBounds) -> Self {
        let opening = (!matches!(opening, WindowBounds::Windowed(_))).then(|| (opening, Instant::now()));
        Self { opening, ..Self::default() }
    }

    /// A visible window can still have its restore size. Remember these widths
    /// but don't treat the compositor's maximize/fullscreen as a user resize.
    fn placing(&mut self, size: Size<Pixels>, maximized: bool, fullscreen: bool, now: Instant) -> bool {
        let Some((request, since)) = self.opening else { return false };
        let placed = match request {
            WindowBounds::Maximized(_) => maximized,
            WindowBounds::Fullscreen(_) => fullscreen,
            WindowBounds::Windowed(_) => false,
        };
        // Repainting at the restore size says nothing about whether the
        // request was accepted. Even a slow maximize must still be observed.
        if size == request.get_bounds().size {
            return placed;
        }
        // The size can arrive before the native state. Only use the timeout
        // for a different size without that state (e.g. a tiling WM).
        if !placed && now.duration_since(since) < Duration::from_secs(2) {
            return true;
        }
        self.opening = None;
        placed
    }
}

/// Size the accent is measured on: a cover shrunk to a few pixels.
pub(super) const ACCENT_SAMPLE: (u32, u32) = (8, 12);

impl CollectionView {
    /// Runs at the start of each render.
    pub(super) fn sync_look(&mut self, cx: &mut Context<Self>) {
        let a = theme::appearance();
        let before = self.look.applied.replace(a);
        if before.is_some_and(|b| b.cover_label != a.cover_label) {
            self.refresh_groups();
        }
        let epoch = theme::pack::epoch();
        let theme_changed = std::mem::replace(&mut self.look.theme_epoch, epoch) != epoch;
        if theme_changed && before.is_some() {
            // Only the previous theme's own images need dropping; stage (`s:`)
            // and glass (`g:`) textures already key on rolloff and source.
            self.images.forget_prefix("t:");
            self.theme_tabs.clear();
            self.theme_logo = None;
            self.theme_card_cache.clear();
            // A theme's card layout may have a different height; re-measure
            // without rebuilding every `CardVm`.
            self.row_heights.clear_core();
            self.rebuild_items();
        }
        // The widgets' theme was applied dark at start, before the settings loaded.
        let scheme = (theme::is_light(), theme::custom_palette());
        if self.look.scheme != Some(scheme) || before.is_some_and(|b| b.font != a.font) {
            self.look.scheme = Some(scheme);
            theme::apply_component_theme(cx);
        }
        self.sync_game_accent(a);
        self.sync_slideshow(a, cx);
        self.sync_home(a, cx);
    }

    fn sync_game_accent(&mut self, a: Appearance) {
        if a.accent != Accent::Game || a.accent_own.is_some() {
            theme::set_game_accent(None);
            return;
        }
        let Some(key) = self.selected.clone() else {
            theme::set_game_accent(None);
            return;
        };
        let (w, h) = ACCENT_SAMPLE;
        let id: SharedString = format!("a:{key}").into();
        let art = &self.art;
        let img = self.images.get_or_request(&id, || art.cover(&key), w, h, Variant::Cover, 200);
        // Keep the last colour while the next one loads.
        if let Some(rgb) = img.as_ref().and_then(|img| img.as_bytes(0)).and_then(accent_from_bgra) {
            theme::set_game_accent(Some(rgb));
        }
    }

    /// A timer that moves the screenshot behind the Collection along.
    fn sync_slideshow(&mut self, a: Appearance, cx: &mut Context<Self>) {
        let wanted = a.background == BackgroundSource::Screenshot && a.background_slideshow && self.shots.items.len() > 1;
        if !wanted {
            self.look.slideshow = None;
            return;
        }
        if self.look.slideshow.is_some() {
            return;
        }
        self.look.slideshow = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(SLIDESHOW_SECS)).await;
            let alive = this
                .update(cx, |this, cx| {
                    this.look.slide = this.look.slide.wrapping_add(1);
                    cx.notify();
                })
                .is_ok();
            if !alive {
                break;
            }
        }));
    }

    pub(super) fn stage_source(&self, key: &SharedString) -> Option<(String, Vec<ImageRef>)> {
        let art = || ("art".to_string(), self.art.stage(key));
        Some(match theme::appearance().background {
            BackgroundSource::GameArt => art(),
            BackgroundSource::Solid => return None,
            BackgroundSource::Cover => ("cover".into(), self.art.cover(key)),
            BackgroundSource::Screenshot => {
                let shots = &self.shots.items;
                if self.shots.game.as_ref() != Some(key) || shots.is_empty() {
                    return Some(art());
                }
                let i = self.look.slide % shots.len();
                (format!("shot{i}"), vec![ImageRef::File(shots[i].path.clone())])
            }
            BackgroundSource::Custom => {
                (format!("custom{}", theme::custom_background_epoch()), vec![ImageRef::File(self.app_paths.custom_background())])
            }
            // The active desktop theme's picture; the game's art without one.
            BackgroundSource::Theme => match theme::pack::active().and_then(|t| Some((t.sha256.clone(), t.background.image_path.clone()?)))
            {
                Some((sha, path)) => (format!("t:{sha}"), vec![ImageRef::File(path)]),
                None => art(),
            },
        })
    }

    /// Settings → Appearance → "Open the Collection in".
    pub(super) fn apply_start_view(&mut self) {
        let mode = theme::appearance().start_view.resolve(self.ui.mode);
        self.ui_dirty |= self.ui.mode != mode;
        self.ui.mode = mode;
        self.grid.drawer_closed = self.ui.mode == super::CollectionMode::List || !self.ui.grid_open_on_select;
    }

    /// Settings → Appearance → "Switch with the window's width".
    pub(super) fn sync_auto_view(&mut self, viewport_w: f32, window: &Window, cx: &mut Context<Self>) {
        let change = self.look.auto_view.update(theme::appearance().auto_view, viewport_w);
        if self.look.opening.is_some()
            && self.look.placing(window.viewport_size(), window.is_maximized(), window.is_fullscreen(), Instant::now())
        {
            return;
        }
        if let Some(mode) = change {
            if self.show_mode(mode, cx) {
                self.ui_dirty = true;
            }
        }
    }

    /// Settings → Appearance → "Reset widths".
    pub(super) fn reset_panel_widths(&mut self, cx: &mut Context<Self>) {
        self.ui.list_column_w = None;
        self.ui.grid_drawer_w = None;
        self.save_ui();
        cx.notify();
    }
}

pub(super) fn accent_from_bgra(bgra: &[u8]) -> Option<(u8, u8, u8)> {
    let (mut r, mut g, mut b, mut wsum) = (0f32, 0f32, 0f32, 0f32);
    for px in bgra.as_chunks::<4>().0 {
        let (pb, pg, pr) = (px[0] as f32 / 255., px[1] as f32 / 255., px[2] as f32 / 255.);
        let (max, min) = (pr.max(pg).max(pb), pr.min(pg).min(pb));
        // Vivid, not too dark: those pixels make the cover's colour.
        let w = (max - min) * max + 0.02;
        r += pr * w;
        g += pg * w;
        b += pb * w;
        wsum += w;
    }
    if wsum <= 0. {
        return None;
    }
    let (r, g, b) = (r / wsum, g / wsum, b / wsum);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max - min < 0.04 {
        return None;
    }
    let hue = if max == r {
        ((g - b) / (max - min)).rem_euclid(6.)
    } else if max == g {
        (b - r) / (max - min) + 2.
    } else {
        (r - g) / (max - min) + 4.
    } * 60.;
    let c = hsla(hue / 360., 0.75, 0.74, 1.).to_rgb();
    let to = |v: f32| (v * 255.).round().clamp(0., 255.) as u8;
    Some((to(c.r), to(c.g), to(c.b)))
}

#[cfg(test)]
mod tests {
    use super::LookState;
    use gpui_kit::{px, size, Bounds, Point, WindowBounds};
    use std::time::{Duration, Instant};

    #[test]
    fn opening_ignores_both_orders_of_the_window_state_and_size_events() {
        let restore = Bounds { origin: Point::default(), size: size(px(960.), px(700.)) };
        let screen = size(px(1920.), px(1080.));
        for request in [WindowBounds::Maximized(restore), WindowBounds::Fullscreen(restore)] {
            let full = matches!(request, WindowBounds::Fullscreen(_));
            for state_first in [false, true] {
                let mut look = LookState::new(request);
                let now = Instant::now();
                assert!(!look.placing(restore.size, false, false, now));
                let interim = if state_first { restore.size } else { screen };
                assert!(look.placing(interim, state_first && !full, state_first && full, now));
                assert!(look.placing(screen, !full, full, now));
                assert!(!look.placing(restore.size, false, false, now));
            }
        }
    }

    #[test]
    fn redraws_at_the_restore_size_cannot_expire_a_slow_maximize() {
        let restore = Bounds { origin: Point::default(), size: size(px(850.), px(630.)) };
        let mut look = LookState::new(WindowBounds::Maximized(restore));
        let later = Instant::now() + Duration::from_secs(5);
        assert!(!look.placing(restore.size, false, false, later));
        assert!(look.placing(size(px(3440.), px(1440.)), true, false, later));
        assert!(!look.placing(restore.size, false, false, later));
    }

    #[test]
    fn an_ignored_maximize_request_does_not_disable_width_switching() {
        let restore = Bounds { origin: Point::default(), size: size(px(960.), px(700.)) };
        let mut look = LookState::new(WindowBounds::Maximized(restore));
        let now = Instant::now();
        let tiled = size(px(1600.), px(900.));
        assert!(look.placing(tiled, false, false, now));
        assert!(!look.placing(tiled, false, false, now + Duration::from_secs(3)));
        assert!(!look.placing(size(px(1920.), px(1080.)), true, false, now + Duration::from_secs(4)));
    }
}
