//! The background while a slider changes how it looks: the picture stays
//! decoded and is drawn again off the UI thread at each step, one draw at a
//! time, always with the last values.

use std::sync::Arc;

use gpui_kit::*;
use heronite_images::{BackdropSource, ImageRef, Opts};

use super::CollectionView;

/// What a draw depends on, besides the picture.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Look {
    pub blur: f32,
    pub saturation: f32,
    pub rolloff: f32,
}

#[derive(Default)]
pub(super) struct StagePreview {
    /// The picture and the window's size it was decoded for.
    picture: Option<(String, (u32, u32))>,
    source: Option<Arc<BackdropSource>>,
    shown: Option<(Look, Arc<RenderImage>)>,
    /// Decoding the picture or drawing a look.
    task: Option<Task<()>>,
}

impl StagePreview {
    /// The last look drawn of `picture`.
    pub(super) fn image(&self, picture: &str) -> Option<Arc<RenderImage>> {
        self.picture.as_ref().filter(|(p, _)| p == picture)?;
        self.shown.as_ref().map(|(_, img)| img.clone())
    }
}

impl CollectionView {
    /// Asks for `look` of `picture`. The view is told when it is drawn.
    pub(super) fn preview_stage(
        &mut self,
        picture: &str,
        chain: impl FnOnce() -> Vec<ImageRef>,
        size: (u32, u32),
        look: Look,
        cx: &mut Context<Self>,
    ) {
        let wanted = (picture.to_owned(), size);
        if self.stage_preview.picture.as_ref() != Some(&wanted) {
            self.end_stage_preview();
            self.stage_preview.picture = Some(wanted);
        }
        let p = &mut self.stage_preview;
        if p.task.is_some() || p.shown.as_ref().is_some_and(|(l, _)| *l == look) {
            return;
        }
        let (source, chain) = (p.source.clone(), if p.source.is_none() { chain() } else { Vec::new() });
        let opts = Opts {
            video_still: Some(heronite_media::stills::video_still),
            ..Opts::new(self.data_paths.images_cache_dir(), Some(self.app_paths.thumbs_dir()))
        };
        p.task = Some(cx.spawn(async move |this, cx| {
            let drawn = cx
                .background_spawn(async move {
                    let source = match source {
                        Some(s) => s,
                        None => Arc::new(BackdropSource::load(&chain, size.0, size.1, &opts)?),
                    };
                    let frame = image::Frame::new(source.draw(look.blur, look.saturation, look.rolloff).into_image_buffer());
                    Ok::<_, heronite_images::ImageError>((source, Arc::new(RenderImage::new(smallvec::smallvec![frame]))))
                })
                .await;
            this.update(cx, |this, cx| {
                let p = &mut this.stage_preview;
                match drawn {
                    Ok((source, img)) => {
                        p.task = None;
                        p.source = Some(source);
                        if let Some((_, old)) = p.shown.replace((look, img)) {
                            this.images.retire(old);
                        }
                        // The slider may have moved on: the next render asks again.
                        cx.notify();
                    }
                    // Kept as busy: the same picture would fail again.
                    Err(err) => log::debug!("previewing the background: {err}"),
                }
            })
            .ok();
        }));
    }

    pub(super) fn end_stage_preview(&mut self) {
        if let Some((_, img)) = std::mem::take(&mut self.stage_preview).shown {
            self.images.retire(img);
        }
    }
}
