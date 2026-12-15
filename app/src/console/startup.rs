use heronite_data::console_theme::{AutoConsole, ConsoleButton, OpenIn};
use heronite_data::paths::AppPaths;
use heronite_data::ui_state;

pub fn set_open_in(app: &AppPaths, v: OpenIn) {
    super::themes::update(app, |p| p.open_in = v);
    if let Err(e) = ui_state::set_console_open_in(app, v) {
        log::warn!("mirroring openIn: {e:#}");
    }
}

pub fn set_auto_console(app: &AppPaths, v: AutoConsole) {
    super::themes::update(app, |p| p.auto_console = v);
    if let Err(e) = ui_state::set_console_auto(app, v) {
        log::warn!("mirroring autoConsole: {e:#}");
    }
}

pub fn set_console_button(app: &AppPaths, v: ConsoleButton) {
    super::themes::update(app, |p| p.console_button = v);
    if let Err(e) = ui_state::set_console_button(app, v) {
        log::warn!("mirroring consoleButton: {e:#}");
    }
}

pub fn set_fullscreen(app: &AppPaths, v: bool) {
    super::themes::update(app, |p| p.fullscreen = v);
    if let Err(e) = ui_state::set_console_fullscreen(app, v) {
        log::warn!("mirroring fullscreen: {e:#}");
    }
}

/// Whether a window opening now opens fullscreen for console mode: the option is on and the app opens in console mode (`console`: it was asked to).
pub fn opens_fullscreen(app: &AppPaths, console: bool) -> bool {
    let ui = ui_state::UiState::load(app);
    ui.console_fullscreen && (console || opens_in_console(ui.console_open_in, ui.console_mode))
}

/// Whether the app starts in console mode: `Last` repeats how it was left.
pub fn opens_in_console(open_in: OpenIn, left_in_console: bool) -> bool {
    match open_in {
        OpenIn::Last => left_in_console,
        OpenIn::Console => true,
        OpenIn::Desktop => false,
    }
}
