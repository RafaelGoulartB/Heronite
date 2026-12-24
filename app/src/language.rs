use gpui_kit::App;
use heronite_data::{language, AppPaths};
use heronite_i18n::Preference;

/// Before the first window: the language every view starts with.
pub fn init(app_paths: &AppPaths) {
    apply(language::load(app_paths));
}

fn apply(pref: Preference) {
    heronite_i18n::set(pref.resolve());
    heronite_data::text::DateLocale::follow_system(pref == Preference::System);
}

/// Saves `pref` and redraws everything in the new language.
pub fn choose(app_paths: &AppPaths, pref: Preference, cx: &mut App) {
    if let Err(e) = language::save(app_paths, pref) {
        log::warn!("could not save the interface language: {e:#}");
    }
    let before = heronite_i18n::current();
    apply(pref);
    if heronite_i18n::current() != before {
        crate::services::achievements::on_language_changed(cx);
        crate::services::extensions::on_language_changed(cx);
    }
    crate::system::refresh_tray(cx);
    cx.refresh_windows();
}
