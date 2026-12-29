pub mod achievements;
pub mod add_game;
mod addon_parts;
pub mod animated_art;
pub mod art_images;
pub mod batch_edit;
pub mod client_settings;
mod colour_swatches;
pub mod covers;
pub mod custom_fields;
pub mod detail_rows;
pub mod edit_description;
pub mod emulator_confirm;
pub mod emulator_detect;
pub mod emulator_edit;
pub mod emulator_install;
pub mod epic_confirm;
pub mod epic_import;
pub mod epic_install;
pub mod epic_modify;
pub mod extensions;
pub mod extensions_manager;
pub mod game_links;
pub mod game_settings;
pub mod hidden_pin;
pub mod hltb_match;
mod install_form;
pub mod itch_files;
pub mod launch_problem;
pub mod launch_state;
pub mod list_columns;
pub mod log_viewer;
pub mod ludusavi_backup;
pub mod manage_categories;
pub mod manage_fields;
pub mod manage_statuses;
pub mod memory_cards;
pub mod merge_versions;
pub mod metadata;
pub mod metadata_review;
pub mod metadata_update;
pub mod mod_installer;
pub mod mod_link_game;
pub mod mods;
pub mod onboarding;
pub mod pick_rom;
pub mod play_choice;
pub mod quit_confirm;
pub mod remove_game;
pub mod restore_removed;
pub mod rom_folder;
pub mod save_backups;
pub mod scan_folder;
pub mod scan_roms;
pub mod screenshot_art;
pub mod script_install;
pub mod settings_panel;
pub mod shortcuts;
pub mod smart_group;
pub mod software_edit;
pub mod srm_import;
pub mod steam_dlc;
pub mod steamgrid_styles;
pub mod store_import;
pub mod store_install;
pub mod system_picker;
pub mod themes;
pub mod web_image;
pub mod whats_new;

pub use metadata_update::hub as metadata_wizard;

use std::sync::Arc;

use gpui_kit::base::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{AppPaths, DataPaths, Library};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogEvent {
    Close,
    Changed,
    ChangedAndClose,
}

/// Esc, offered to the open dialog before the host closes it. True when the
/// dialog used the key: it closed something inside itself (an image picker,
/// a question) or asked before throwing away what was typed.
pub fn handle_escape(view: &AnyView, window: &mut Window, cx: &mut App) -> bool {
    if let Ok(d) = view.clone().downcast::<achievements::AchievementsDialog>() {
        d.update(cx, |d, cx| d.on_escape(window, cx));
        return true;
    }
    if let Ok(d) = view.clone().downcast::<extensions_manager::ExtQuestionDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<hidden_pin::HiddenPinDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<add_game::AddGameDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<memory_cards::MemoryCardsDialog>() {
        return d.update(cx, |d, cx| d.back(cx));
    }
    if let Ok(d) = view.clone().downcast::<emulator_install::EmulatorInstallDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<scan_folder::ScanFolderDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<manage_statuses::ManageStatusesDialog>() {
        return d.update(cx, |d, cx| d.on_escape(window, cx));
    }
    if let Ok(d) = view.clone().downcast::<edit_description::EditDescriptionDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<custom_fields::CustomFieldsDialog>() {
        d.update(cx, |d, cx| d.on_escape(window, cx));
        return true;
    }
    if let Ok(d) = view.clone().downcast::<manage_categories::ManageCategoriesDialog>() {
        return d.update(cx, |d, cx| d.on_escape(window, cx));
    }
    if let Ok(d) = view.clone().downcast::<smart_group::SmartGroupDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<batch_edit::BatchEditDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<mods::ModsDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<mod_installer::ModInstallerDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<mod_link_game::ModLinkGameDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<game_settings::GameSettingsDialog>() {
        return d.update(cx, |d, cx| d.on_escape(window, cx));
    }
    if let Ok(d) = view.clone().downcast::<client_settings::ClientSettingsDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<metadata_update::MetadataUpdate>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<metadata::MetadataDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<covers::CoversDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<extensions::ExtensionsDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<extensions_manager::ExtensionsManagerDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    if let Ok(d) = view.clone().downcast::<themes::ThemesDialog>() {
        return d.update(cx, |d, cx| d.on_escape(cx));
    }
    false
}

/// A key other than Esc, offered to the open dialog before the Collection
/// sees it. True when the dialog used it ("Review matches": ↑ ↓, Enter, S;
/// "Choose how to start the game": ↑ ↓, Enter, 1–9; Game settings: Ctrl F;
/// "What's new": ↑ ↓).
pub fn handle_key(view: &AnyView, ev: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
    if let Ok(d) = view.clone().downcast::<achievements::AchievementsDialog>() {
        return d.update(cx, |d, cx| d.on_key(ev, window, cx));
    }
    if let Ok(d) = view.clone().downcast::<hidden_pin::HiddenPinDialog>() {
        return d.update(cx, |d, cx| d.on_key(ev, cx));
    }
    if let Ok(d) = view.clone().downcast::<metadata_review::MetadataReview>() {
        return d.update(cx, |d, cx| d.on_key(ev, window, cx));
    }
    if let Ok(d) = view.clone().downcast::<game_settings::GameSettingsDialog>() {
        return d.update(cx, |d, cx| d.on_key(ev, window, cx));
    }
    if let Ok(d) = view.clone().downcast::<play_choice::PlayChoiceDialog>() {
        return d.update(cx, |d, cx| d.on_key(ev, cx));
    }
    if let Ok(d) = view.clone().downcast::<whats_new::WhatsNewDialog>() {
        return d.update(cx, |d, cx| d.on_key(ev, cx));
    }
    if let Ok(d) = view.clone().downcast::<extensions_manager::ExtQuestionDialog>() {
        return d.update(cx, |d, cx| d.on_key(ev, cx));
    }
    false
}

#[derive(Clone)]
pub struct DialogCtx {
    pub data_paths: DataPaths,
    pub app: AppPaths,
    pub lib: Arc<Library>,
    /// Where keyboard events go when a dialog leaves one of its fields.
    pub host_focus: FocusHandle,
}

/// What the stores' dialogs say when they import a game instead of installing it.
fn import_folder_text() -> &'static str {
    heronite_i18n::tr!("Choose the folder where the game is already installed (the folder that holds the game files).")
}

fn no_wine_text(cx: &App) -> String {
    use crate::services::proton_setup::Setup;
    match crate::services::proton_setup::state(cx) {
        Setup::Looking => heronite_i18n::tr!("Looking for the newest GE-Proton\u{2026}").into(),
        Setup::Downloading { version, percentage } => {
            heronite_i18n::tr!("Downloading {version}\u{2026} {percent}%", version = &version, percent = percentage.round())
        }
        Setup::Unzipping { version } => heronite_i18n::tr!("Unpacking {version}\u{2026}", version = &version),
        // Until the dialog has read its list again.
        Setup::Ready { version } => version,
        _ => heronite_i18n::tr!("No Wine or Proton found").into(),
    }
}

fn no_proton_note(cx: &App) -> Div {
    use crate::services::proton_setup::Setup;
    let note = |text: String, error: bool| {
        div()
            .mt(px(-4.))
            .text_size(px(12.5))
            .line_height(px(17.))
            .text_color(if error { crate::theme::danger_text() } else { crate::theme::text_muted() })
            .child(text)
    };
    let state = crate::services::proton_setup::state(cx);
    let percent = match &state {
        Setup::Downloading { percentage, .. } => Some(*percentage as f32 / 100.),
        Setup::Unzipping { .. } => Some(1.),
        _ => None,
    };
    match state {
        Setup::Looking | Setup::Downloading { .. } | Setup::Unzipping { .. } => div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(percent.map(|p| {
                div()
                    .h(px(4.))
                    .w_full()
                    .rounded_full()
                    .bg(crate::theme::white_a(0.1))
                    .child(div().h_full().w(relative(p.clamp(0., 1.))).rounded_full().bg(crate::theme::accent()))
            }))
            .child(note(
                heronite_i18n::tr!(
                    "No Wine or Proton on this PC: the newest GE-Proton is downloading and will run your Windows games. You can install now."
                )
                .into(),
                false,
            )),
        Setup::Ready { version } => note(heronite_i18n::tr!("{version} is installed: your Windows games will run with it.", version = &version), false),
        Setup::Failed(why) => note(
            heronite_i18n::tr!(
                "GE-Proton could not be downloaded ({why}). You can install now, but Windows games need Proton to run. Download it from Wine Manager in the menu (\u{2630}).",
                why = &why
            )
            ,
            true,
        ),
        _ => note(
            heronite_i18n::tr!(
                "You can install now, but Windows games need Proton to run. Download it from Wine Manager in the menu (\u{2630})."
            )
            .into(),
            true,
        ),
    }
}

/// One of a few choices, each a tile to pick.
fn choice_tile(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    use crate::theme;
    div()
        .id(id)
        .rounded(px(theme::R_TILE))
        .border_1()
        .cursor_pointer()
        .when(on, |d| d.bg(theme::accent_tint()).border_color(theme::accent_tint_border()))
        .when(!on, |d| d.bg(theme::card_fill()).border_color(theme::card_border()).hover(|s| s.bg(theme::ink_a(0.06))))
}

fn auto_proton<T: 'static>(cx: &mut Context<T>, reload: fn(&mut T, &mut Context<T>)) {
    use crate::services::proton_setup::{self, Setup};
    if !cfg!(target_os = "linux") {
        return;
    }
    let setup = proton_setup::get(cx);
    cx.observe(&setup, move |this, setup, cx| {
        if matches!(setup.read(cx).state(), Setup::Ready { .. }) {
            reload(this, cx);
        }
        cx.notify();
    })
    .detach();
    proton_setup::ensure(cx);
}

fn text_of(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_string()
}
