use gpui_kit::AnyView;

use super::PadHook;

pub fn hook_for(view: &AnyView) -> Option<PadHook> {
    macro_rules! try_as {
        ($($t:ty),* $(,)?) => {
            $(
                if let Ok(e) = view.clone().downcast::<$t>() {
                    return Some(PadHook::new(&e));
                }
            )*
        };
    }
    try_as!(
        crate::dialogs::epic_confirm::EpicConfirmDialog,
        crate::dialogs::epic_install::EpicInstallDialog,
        crate::dialogs::store_install::StoreInstallDialog,
        crate::dialogs::remove_game::RemoveGameDialog,
        crate::dialogs::restore_removed::RestoreRemovedDialog,
        crate::dialogs::quit_confirm::QuitConfirmDialog,
        crate::dialogs::hidden_pin::HiddenPinDialog,
        crate::dialogs::ludusavi_backup::LudusaviBackupDialog,
        crate::dialogs::epic_import::EpicImportPicker,
        crate::dialogs::store_import::StoreImportPicker,
        crate::dialogs::epic_modify::EpicModifyDialog,
        crate::dialogs::itch_files::ItchFilesDialog,
        crate::dialogs::game_settings::GameSettingsDialog,
        crate::dialogs::covers::CoversDialog,
        crate::dialogs::client_settings::ClientSettingsDialog,
        crate::dialogs::add_game::AddGameDialog,
        crate::dialogs::emulator_edit::EmulatorEditDialog,
        crate::dialogs::emulator_detect::DetectEmulatorsDialog,
        crate::dialogs::emulator_install::EmulatorInstallDialog,
        crate::dialogs::emulator_confirm::EmulatorConfirmDialog,
        crate::dialogs::memory_cards::MemoryCardsDialog,
        crate::dialogs::rom_folder::RomFolderDialog,
        crate::dialogs::scan_roms::ScanRomsDialog,
        crate::dialogs::srm_import::SrmImportDialog,
        crate::dialogs::pick_rom::PickRomDialog,
        crate::dialogs::cloud_saves::CloudDialog,
        crate::dialogs::play_choice::PlayChoiceDialog,
        crate::dialogs::launch_state::LaunchStateDialog,
        crate::dialogs::launch_problem::LaunchProblemDialog,
        crate::console::ext_surface::ExtSurfaceView,
        crate::console::ext_settings::ExtensionsConsole,
        crate::dialogs::extensions_manager::PermissionPromptDialog,
        crate::dialogs::extensions_manager::ExtQuestionDialog,
    );
    None
}
