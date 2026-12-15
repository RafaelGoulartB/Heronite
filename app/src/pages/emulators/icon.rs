use heronite_emulation::catalog::guess_definition_id;
use heronite_launch::emulators::UserEmulator;

use crate::icons::Icon;

/// The icon of the catalog emulator `definition_id`; a gamepad for a custom
/// one.
pub fn of_definition(definition_id: &str) -> Icon {
    match definition_id {
        "dolphin" => Icon::BrandDolphin,
        "retroarch" => Icon::BrandRetroArch,
        "pcsx2" => Icon::EmuPcsx2,
        "duckstation" => Icon::EmuDuckStation,
        "ppsspp" => Icon::EmuPpsspp,
        "rpcs3" => Icon::EmuRpcs3,
        "cemu" => Icon::EmuCemu,
        "ryujinx" => Icon::EmuRyujinx,
        "eden" => Icon::EmuEden,
        "xemu" => Icon::EmuXemu,
        "xenia" => Icon::EmuXenia,
        "melonds" => Icon::EmuMelonDs,
        "mgba" => Icon::EmuMgba,
        "flycast" => Icon::EmuFlycast,
        "mame" => Icon::EmuMame,
        "scummvm" => Icon::EmuScummVm,
        "vita3k" => Icon::EmuVita3k,
        "shadps4" => Icon::EmuShadPs4,
        "azahar" => Icon::EmuAzahar,
        "mupen64plus" => Icon::EmuMupen64Plus,
        "m64py" => Icon::EmuM64Py,
        "gopher64" => Icon::EmuGopher64,
        "epsxe" => Icon::EmuEpsxe,
        "desmume" => Icon::EmuDesmume,
        _ => Icon::SportsEsports,
    }
}

/// The icon of `e`: its catalog emulator's, or, for one added by hand, the
/// one its name points at ("PCSX2 Nightly" is PCSX2).
pub fn of(e: &UserEmulator) -> Icon {
    let id = if e.definition_id.is_empty() || e.definition_id == "custom" {
        guess_definition_id(Some(&e.name))
    } else {
        e.definition_id.clone()
    };
    of_definition(&id)
}
