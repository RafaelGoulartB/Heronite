use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_data::appearance::BackgroundSource;
use heronite_images::Variant;

use super::stage_preview::Look;
use super::CollectionView;
use crate::theme;

/// How long a new picture takes to cover the one before it.
pub(super) const CROSS_FADE: Duration = Duration::from_millis(500);

/// The picture behind the Collection, ready to draw.
pub(super) struct StageArt {
    /// Names the fade: another picture fades in, another look of the same
    /// one (a blur, a window size) takes its place at once.
    pub picture: SharedString,
    pub image: ImageSource,
    /// The picture it fades in over, while it does.
    pub before: Option<ImageSource>,
}

impl CollectionView {
    pub(super) fn stage_image(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<StageArt> {
        let picked = if !self.stage_enabled {
            None
        } else if let Some(key) = self.selected.clone() {
            self.stage_source(&key).map(|(source, chain)| (key, source, chain))
        } else {
            self.home_source().map(|(source, chain)| (SharedString::from("home"), source, chain))
        };
        let Some((key, source, chain)) = picked else {
            self.end_stage_preview();
            self.stage_before = None;
            // Off: the big blurred texture is not kept around (with no
            // picture for the Home it is, for the next selection).
            let off = !self.stage_enabled || theme::appearance().background == BackgroundSource::Solid;
            if off && self.shown_stage.take().is_some() {
                self.images.forget_prefix("s:");
            }
            return None;
        };
        let scale = window.scale_factor();
        let size = crate::ui::content_size(window);
        let (pw, ph) = ((f32::from(size.width) * scale) as u32, (f32::from(size.height) * scale) as u32);
        let blur = self.blur_px * scale;
        let sat = self.saturation;
        // The roll-off keeps white text legible over bright art; on the light
        // theme the text is dark and the light fade does that instead.
        let rolloff = if theme::is_light() { 0. } else { self.rolloff };
        let id: SharedString = format!("s:{key}:{source}:{pw}x{ph}:{blur}:{sat}:{rolloff}").into();
        let empty = chain.is_empty();
        let picture = format!("{key}:{source}");
        let live_chain = theme::appearance().animated_backgrounds.then(|| chain.clone());
        // A slider in hand asks for a look at each step: those are drawn from
        // the decoded picture, and only the last one is made at full size.
        let moving = self.stage_look_in_hand() && !empty;
        let ready = if moving {
            let ready = self.images.loaded(&id);
            if ready.is_none() {
                self.preview_stage(&picture, || chain, (pw, ph), Look { blur, saturation: sat, rolloff }, cx);
            }
            ready
        } else {
            self.images.get_or_request(&id, || chain, pw, ph, Variant::Backdrop { blur_px: blur, saturation: sat, rolloff }, 1000)
        };
        if let Some(img) = ready {
            if !moving {
                self.end_stage_preview();
            }
            self.show_stage(picture.clone().into(), img);
        } else if let Some(img) = self.stage_preview.image(&picture) {
            return Some(StageArt { picture: picture.into(), image: ImageSource::Render(img), before: None });
        } else if empty {
            self.shown_stage = None;
        }
        // A moving one: its frames in place of the still, under its id.
        if !moving {
            let look = super::live_stage::StageLook { blur, saturation: sat, rolloff };
            let still = SharedString::from(picture.clone());
            if let Some((picture, image)) =
                self.live_stage(&still, &picture, live_chain.as_deref().unwrap_or(&[]), (pw, ph), look, window, cx)
            {
                return Some(StageArt { picture, image, before: self.stage_before() });
            }
        }
        let before = self.stage_before();
        self.shown_stage.as_ref().map(|(picture, img)| StageArt {
            picture: picture.clone(),
            image: ImageSource::Render(img.clone()),
            before,
        })
    }

    /// The still behind the Collection is `img` from now on.
    fn show_stage(&mut self, picture: SharedString, img: Arc<RenderImage>) {
        let last = self.shown_stage.replace((picture.clone(), img));
        if let Some((_, img)) = last.filter(|(p, _)| *p != picture && theme::fades()) {
            self.stage_before = Some((img, Instant::now()));
        }
    }

    fn stage_before(&mut self) -> Option<ImageSource> {
        self.stage_before.take_if(|(_, since)| since.elapsed() >= CROSS_FADE);
        self.stage_before.as_ref().map(|(img, _)| ImageSource::Render(img.clone()))
    }

    pub(super) fn glass_image(&mut self, window: &Window) -> Option<Arc<RenderImage>> {
        use crate::ui::glass::{glass_target, GLASS_SATURATION};
        if !crate::theme::glass_shows_art() {
            if self.shown_glass.take().is_some() {
                self.images.forget_prefix("g:");
            }
            return None;
        }
        // The selected game's art, else the Home's picture.
        let (key, chain): (SharedString, Vec<_>) = match self.selected.clone() {
            Some(key) => {
                let chain = self.art.stage(&key);
                (key, chain)
            }
            None => self.home_source().map(|(source, chain)| (format!("home:{source}").into(), chain))?,
        };
        let scale = window.scale_factor();
        let size = crate::ui::content_size(window);
        let (tw, th) = glass_target(f32::from(size.width), f32::from(size.height), scale);
        let blur = crate::theme::glass_blur_px();
        let id: SharedString = format!("g:{key}:{tw}x{th}:{blur}").into();
        let empty = chain.is_empty();
        let ready =
            self.images.get_or_request(&id, || chain, tw, th, Variant::Glass { blur_px: blur * scale, saturation: GLASS_SATURATION }, 500);
        if let Some(img) = ready {
            self.shown_glass = Some((key, img));
        } else if empty {
            self.shown_glass = None;
        }
        self.shown_glass.as_ref().map(|(_, img)| img.clone())
    }
}
