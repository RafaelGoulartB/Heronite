use gpui_kit::App;
use heronite_data::ratings::{set_scale, Scale};
use heronite_data::AppPaths;

/// Before the first window: how the user's ratings are shown.
pub fn init(app_paths: &AppPaths) {
    set_scale(Scale::load(app_paths));
}

/// Saves `scale` and redraws every rating in it.
pub fn choose(app_paths: &AppPaths, scale: Scale, cx: &mut App) {
    if let Err(e) = scale.save(app_paths) {
        log::warn!("could not save the rating scale: {e:#}");
    }
    set_scale(scale);
    cx.refresh_windows();
}
