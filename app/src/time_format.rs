use gpui_kit::App;
use heronite_data::{time_format, AppPaths};
use heronite_i18n::TimeFormat;

/// Before the first window: the clock every time is written with.
pub fn init(app_paths: &AppPaths) {
    if let Err(e) = time_format::carry_over_console_clock(app_paths) {
        log::warn!("could not keep the console clock's format: {e:#}");
    }
    apply(time_format::load(app_paths));
}

/// Saves `format` and redraws every time with it.
pub fn choose(app_paths: &AppPaths, format: TimeFormat, cx: &mut App) {
    if let Err(e) = time_format::save(app_paths, format) {
        log::warn!("could not save the time format: {e:#}");
    }
    apply(format);
    cx.refresh_windows();
}

fn apply(format: TimeFormat) {
    let h24 = match format {
        TimeFormat::Auto => heronite_platform::locale::clock_24h(),
        fixed => Some(fixed.is_24h(None)),
    };
    heronite_i18n::set_clock_24h(h24);
}
