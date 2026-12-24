use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::AppPaths;
use heronite_i18n::tr;
use heronite_images::ImageRef;

use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// The pictures that can move, each with its switch in Settings → Appearance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moving {
    Background,
    Cover,
}

impl Moving {
    /// What a picture of `kind` moves as; `None` for one that never does.
    pub fn of(kind: heronite_metadata::ArtKind) -> Option<Self> {
        match kind {
            heronite_metadata::ArtKind::Hero => Some(Self::Background),
            _ => kind.family().map(|_| Self::Cover),
        }
    }

    /// Whether those that move play (else they show their first frame).
    pub fn on(self) -> bool {
        let a = theme::appearance();
        match self {
            Self::Background => a.animated_backgrounds,
            Self::Cover => a.animated_covers,
        }
    }
}

/// Whether a picture moves (a video, an animated GIF or PNG, a WebP for a
/// cover), looked at off the UI thread once per picture: the one picked
/// before, shown in a picker, says it will show still too.
#[derive(Default)]
pub struct Moves {
    known: Option<(String, bool)>,
    asking: Option<String>,
}

impl Moves {
    /// Whether the picture of `chain` moves; `false` until known (the view
    /// is drawn again then). `field` is where the view keeps this.
    pub fn of<V: 'static>(
        &mut self,
        what: Moving,
        chain: &[ImageRef],
        paths: &heronite_data::DataPaths,
        cx: &mut Context<V>,
        field: fn(&mut V) -> &mut Moves,
    ) -> bool {
        let id = format!("{what:?} {:?}", chain.first());
        if let Some((known, moves)) = &self.known {
            if *known == id {
                return *moves;
            }
        }
        if self.asking.as_deref() != Some(id.as_str()) {
            self.asking = Some(id.clone());
            let (chain, cache) = (chain.to_vec(), paths.images_cache_dir());
            cx.spawn(async move |this, cx| {
                let look = async move {
                    match what {
                        Moving::Background => heronite_images::animation::moving_file(&chain).is_some(),
                        Moving::Cover => heronite_images::animation::moving_cover(&chain, &cache).is_some(),
                    }
                };
                let moves = cx.background_spawn(look).await;
                this.update(cx, |this, cx| {
                    let m = field(this);
                    m.asking = None;
                    m.known = Some((id, moves));
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        false
    }
}

/// Turns "Animated backgrounds" or "Animated covers" on, as its switch in
/// Settings does.
pub fn turn_on(app: &AppPaths, what: Moving, cx: &mut App) {
    set(app, what, true, cx);
}

/// Turns "Animated backgrounds" or "Animated covers" on or off and saves it,
/// as its switch in Settings does.
pub fn set(app: &AppPaths, what: Moving, on: bool, cx: &mut App) {
    let mut a = theme::appearance();
    match what {
        Moving::Background => a.animated_backgrounds = on,
        Moving::Cover => a.animated_covers = on,
    }
    theme::set_appearance(a);
    let (a, app) = (theme::appearance(), app.clone());
    cx.background_spawn(async move {
        if let Err(err) = a.save(&app) {
            log::warn!("saving appearance.json: {err:#}");
        }
    })
    .detach();
    cx.refresh_windows();
}

/// "Animated" over the corner of a picture that moves.
pub fn badge() -> Div {
    div()
        .absolute()
        .top(px(6.))
        .left(px(6.))
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(6.))
        .py(px(2.))
        .rounded_full()
        .bg(gpui_kit::black().opacity(0.62))
        .text_size(px(11.))
        .text_color(gpui_kit::white())
        .child(icon(Icon::Animation, px(12.), gpui_kit::white()))
        .child(tr!("Animated"))
}

/// A picture with [`badge`] over it when `animated`.
pub fn marked(picture: impl IntoElement, animated: bool) -> Div {
    div().relative().child(picture).when(animated, |d| d.child(badge()))
}

/// The line under a picker's pictures while the picture picked moves
/// (`picked_animated`) and the setting that plays it is off: it will show
/// still, with "Turn on". `None` otherwise: the marks on the pictures say
/// enough.
pub fn hint<V: 'static>(
    id: &str,
    what: Moving,
    picked_animated: bool,
    cx: &mut Context<V>,
    turn_on: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Option<Div> {
    if !picked_animated || what.on() {
        return None;
    }
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(theme::R_INPUT))
            .bg(theme::ink_a(0.04))
            .child(icon(Icon::Animation, px(16.), theme::accent()))
            .child(div().flex_1().min_w_0().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_muted()).child(match what {
                Moving::Background => tr!("This background moves, but Animated backgrounds is off: it will show still."),
                Moving::Cover => tr!("This cover moves, but Animated covers is off: it will show still."),
            }))
            .child(
                div()
                    .id(SharedString::from(format!("{id}-turn-on")))
                    .flex_none()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded_full()
                    .border_1()
                    .border_color(theme::accent_tint_border())
                    .bg(theme::accent_tint())
                    .text_size(px(12.))
                    .text_color(theme::text_primary())
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::ink_a(0.08)))
                    .child(tr!("Turn on"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        turn_on(this, cx);
                        cx.notify();
                    })),
            ),
    )
}
