//! A store extension's games one of the user's emulators starts (`launch: { kind: "emulator" }` in
//! `store.sync`), and the emulators an extension may name (`emulators.list`).

use std::path::Path;

use heronite_data::models::{LocalGameMeta, LocalGameRom};
use heronite_emulation::import::{emulated_entry, EmulatedEntry, EmulatedGame};
use heronite_ext::library_host::{EmulatorInfo, EmulatorProfileInfo};
use heronite_ext::store_sync::{NotPlayable, StoreGameEntry, StoreLaunchKind};
use heronite_launch::emulators::{UserEmulator, UserEmulatorProfile};
use serde_json::{json, Value};

/// The key of a store game's overlay entry that keeps its `emulator` launch as the extension gave
/// it (`emulatorId`, `profileId`, `handleId`, `romPath`), and `missing` (`emulator` or `profile`)
/// while the user has no such emulator or profile: what tells a profile the user picked from the
/// store's, and where the ROM goes while it is not downloaded.
pub const EXT_LAUNCH_KEY: &str = "extLaunch";

/// How an `emulator` entry of `store.sync` is written.
pub(super) enum EmulatedStoreGame {
    /// Started by its emulator (`installed` while the ROM is in the folder).
    Ready { entry: Box<EmulatedEntry>, installed: bool },
    /// The user has no such emulator or profile: listed, installed while its ROM (`rom`) is in the
    /// folder, and Play says what is missing.
    Missing { why: NotPlayable, installed: bool, rom: LocalGameRom },
}

/// The emulator entry `entry` (its ROM checked by the broker) as the library writes it: `existing`
/// is the game's overlay entry when it is there already, `store` the store it is listed by.
pub(super) fn emulated_store_game(
    entry: &StoreGameEntry,
    app_name: &str,
    store: &str,
    emulators: &[UserEmulator],
    existing: Option<&LocalGameMeta>,
    not_played: &str,
) -> Result<EmulatedStoreGame, String> {
    let StoreLaunchKind::Emulator { emulator_id, profile_id, rom_file, .. } = &entry.launch else {
        return Err("not an emulator game".into());
    };
    let rom = rom_file.as_deref().ok_or_else(|| format!("game \"{}\": the ROM's place was not checked", entry.store_game_id))?;
    let installed = rom.exists();
    let rom = LocalGameRom { name: None, path: rom.to_string_lossy().into_owned(), extra: Default::default() };
    let missing = |missing: &str, message: String| EmulatedStoreGame::Missing {
        why: NotPlayable { store_game_id: entry.store_game_id.clone(), missing: missing.into(), message },
        installed,
        rom: rom.clone(),
    };
    let Some(emulator) = emulators.iter().find(|e| e.id == *emulator_id) else {
        return Ok(missing("emulator", format!("no emulator \"{emulator_id}\"")));
    };
    let Some(profile) = chosen_profile(emulator, profile_id, existing) else {
        return Ok(missing("profile", format!("{} has no profile \"{profile_id}\"", emulator.name)));
    };
    let source = format!("ext:{store}");
    let game = EmulatedGame { app_name, title: entry.title.trim(), source: &source, roms: vec![rom], existing: existing.cloned() };
    let mut made = emulated_entry(emulator, profile, game, not_played);
    // A profile for no system in particular (a custom one): the store's says which.
    if made.meta.platform_id.as_deref().is_none_or(|p| p.is_empty() || p == "other") {
        if let Some(p) = entry.platform.as_deref().and_then(|p| heronite_metadata::platforms::by_id(&p.trim().to_ascii_lowercase())) {
            made.meta.platform_id = Some(p.id.to_owned());
            made.platform_name = Some(p.name.to_owned());
        }
    }
    // Installed while its ROM is there, whatever its emulator: Play says when that is not.
    made.game["is_installed"] = json!(installed);
    if let Some(cover) = public_cover(entry) {
        made.game["art_square"] = json!(cover);
    }
    Ok(EmulatedStoreGame::Ready { entry: Box::new(made), installed })
}

/// `entry`'s `coverUrl` as the game's art keeps it: a public `https://` picture, marked as an
/// extension's so the image loader fetches it from a public address only; none when the entry has
/// a `cover` (Heronite fetches that one from the extension's server, [`super::store_covers`]).
pub(super) fn public_cover(entry: &StoreGameEntry) -> Option<String> {
    if entry.cover.is_some() {
        return None;
    }
    entry.cover_url.as_deref().filter(|u| u.starts_with("https://")).map(heronite_images::public::marked)
}

/// The profile of `emulator` a store game runs with: the one the user picked for it (another than
/// the store last asked for, still there), else `wanted` (an id, or a catalog profile id such as
/// `snes`); `None` when the emulator has no such profile.
fn chosen_profile<'a>(emulator: &'a UserEmulator, wanted: &str, existing: Option<&LocalGameMeta>) -> Option<&'a UserEmulatorProfile> {
    let by_id = |id: &str| emulator.profiles.iter().find(|p| p.id == id);
    let picked = existing.filter(|m| m.launch_kind == "emulator" && m.emulator_id.as_deref() == Some(emulator.id.as_str())).and_then(|m| {
        let current = m.emulator_profile_id.as_deref()?;
        let asked = m.extra.get(EXT_LAUNCH_KEY).and_then(|r| r.get("profileId")).and_then(Value::as_str);
        (Some(current) != asked).then(|| by_id(current)).flatten()
    });
    picked.or_else(|| by_id(wanted)).or_else(|| emulator.profiles.iter().find(|p| p.definition_profile_id.as_deref() == Some(wanted)))
}

/// What [`EXT_LAUNCH_KEY`] keeps of `entry`'s launch; `None` for another kind than `emulator`.
pub(super) fn launch_record(entry: &StoreGameEntry, missing: Option<&NotPlayable>, emulators: &[UserEmulator]) -> Option<Value> {
    let StoreLaunchKind::Emulator { emulator_id, profile_id, handle_id, rom_path, .. } = &entry.launch else { return None };
    let mut record = json!({ "emulatorId": emulator_id, "profileId": profile_id, "handleId": handle_id, "romPath": rom_path });
    if let Some(why) = missing {
        record["missing"] = json!(why.missing);
        if let Some(e) = emulators.iter().find(|e| e.id == *emulator_id) {
            record["emulatorName"] = json!(e.name);
        }
    }
    Some(record)
}

/// What is missing for a store game listed for an emulator or profile the user does not have:
/// `(missing, emulator, profile)` from its [`EXT_LAUNCH_KEY`] record, the emulator by name when
/// the user has it.
pub(crate) fn missing_emulator(meta: &LocalGameMeta) -> Option<(&str, &str, &str)> {
    let record = meta.extra.get(EXT_LAUNCH_KEY)?;
    let text = |key: &str| record.get(key).and_then(Value::as_str);
    let missing = text("missing")?;
    let emulator = text("emulatorName").or_else(|| text("emulatorId")).unwrap_or_default();
    Some((missing, emulator, text("profileId").unwrap_or_default()))
}

/// Whether the ROM of a store extension's emulated game is in its folder (`None`: not such a game).
pub(crate) fn store_rom_present(meta: &LocalGameMeta) -> Option<bool> {
    if !meta.source.starts_with("ext:") || meta.launch_kind != "emulator" {
        return None;
    }
    Some(meta.roms.iter().flatten().any(|r| Path::new(&r.path).exists()))
}

/// `emulators.list`: the emulators the user has (`local_library/emulators.json`: those Heronite
/// found installed and those added by hand), each with its profiles; never where they are.
pub(super) fn list_emulators(paths: &heronite_data::DataPaths) -> Result<Vec<EmulatorInfo>, String> {
    let emulators = heronite_emulation::store::list_user_emulators(paths).map_err(|e| format!("{e:#}"))?;
    Ok(emulators.iter().map(emulator_info).collect())
}

fn emulator_info(e: &UserEmulator) -> EmulatorInfo {
    EmulatorInfo {
        id: e.id.clone(),
        name: e.name.clone(),
        definition_id: e.definition_id.clone(),
        profiles: e
            .profiles
            .iter()
            .map(|p| {
                let template = heronite_emulation::store::resolve_template(e, p);
                let extensions = template.extensions.iter().map(|x| x.trim_start_matches('.').to_ascii_lowercase()).collect();
                EmulatorProfileInfo {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    platform_id: template.platform_id.filter(|id| !id.is_empty()),
                    platform_name: template.platform_name.filter(|n| !n.is_empty()),
                    extensions,
                }
            })
            .collect(),
    }
}

#[cfg(test)]
#[path = "store_emulated_tests.rs"]
mod tests;
