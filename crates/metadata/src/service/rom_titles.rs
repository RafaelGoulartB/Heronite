//! Display titles for scanned ROMs. The local entry keeps the scanner's
//! name for lookups, version selection and falling back after undo.

use anyhow::{bail, Result};
use heronite_data::json_store;
use heronite_data::library::metadata_key;
use heronite_data::models::{CollectionGameMetadata, LocalGameMeta, MetadataFile, MetadataSettings};
use heronite_data::text::rom_article_first;
use heronite_i18n::tr;
use indexmap::IndexMap;

use super::fetch::{decide, is_picture_source, Decision};
use super::MetadataService;
use crate::record;
use crate::rom_names::{strip_extension, untagged};
use crate::sources::{extra_fields::ROM_TITLE, is_field_on, is_on, SourceDescriptor, SourceKind, SourceRegistry, STORE};
use crate::store::{tidy, upsert_game_metadata};
use crate::types::{MatchedBy, MetadataApplyArgs, MetadataCandidate};
use crate::util::blank_metadata;
use crate::{launchbox, platforms};

pub(super) fn only(fields: Option<&[String]>) -> bool {
    matches!(fields, Some([field]) if field == ROM_TITLE)
}

pub(super) fn scanned(meta: &LocalGameMeta) -> bool {
    meta.source == "emulator" && meta.runner == "sideload" && meta.roms.as_ref().is_some_and(|r| !r.is_empty())
}

/// Versions on the same system need distinct names. A port on a
/// different console should keep the catalogue title without dump tags.
fn same_system(a: &LocalGameMeta, b: &LocalGameMeta) -> bool {
    match (platforms::resolve(a, &[]), platforms::resolve(b, &[])) {
        (Some(left), Some(right)) => left == right,
        (None, None) => {
            let same = |l: &Option<String>, r: &Option<String>| l.as_deref().is_some_and(|s| !s.trim().is_empty()) && l == r;
            same(&a.emulator_id, &b.emulator_id) && same(&a.emulator_profile_id, &b.emulator_profile_id)
        }
        _ => false,
    }
}

/// Store reflects the local filename for sideloaded games. A pictures
/// source's match name only identifies its art.
pub(super) fn offers_title(d: &SourceDescriptor) -> bool {
    d.kind == SourceKind::Details && d.id != STORE && d.id != "playnite"
}

/// Old records have no title source. The details editor also mirrored hand
/// edits into the overlay, so equality with the overlay alone isn't proof.
fn from_scan(meta: &LocalGameMeta, title: &str) -> bool {
    let Some(rom) = meta.roms.iter().flatten().next() else { return false };
    let file = rom.path.rsplit(['/', '\\']).next().unwrap_or_default();
    let stem = strip_extension(file);
    // Compare literal scan names. A user's correction can normalize to the
    // same search key as the ROM and still be a deliberate choice.
    rom.name.as_deref() == Some(title)
        || title == stem
        || title == untagged(&stem.replace('_', " "))
        || (stem.contains(['(', '[']) && title == rom_article_first(stem))
}

impl MetadataService {
    pub(super) fn can_update_rom(&self, meta: &LocalGameMeta, current: Option<&CollectionGameMetadata>, overwrite: bool) -> bool {
        if current.is_some_and(|md| md.field_sources.get(ROM_TITLE).is_some_and(|s| s == "manual")) {
            return false;
        }
        let title = current.and_then(|m| m.title.as_deref()).map(str::trim).filter(|t| !t.is_empty());
        let (Some(md), Some(title)) = (current, title) else {
            // With no metadata title, a Heroic title override takes precedence over the scan name.
            return super::gather::library_file(&self.paths.game_overrides(), &self.overrides)
                .is_some_and(|file| file.overrides.get(&meta.app_name).and_then(|o| o.title.as_deref()).is_none_or(str::is_empty));
        };
        match md.field_sources.get(ROM_TITLE) {
            Some(_) => overwrite,
            // The library retains the imported name even when the editor has
            // mirrored a hand edit into the overlay. It also covers folder
            // imports and games whose ROM names are just disc labels.
            None => {
                // A filename without its region may itself be a manual edit.
                // Only infer a scan name when the original entry is unavailable.
                let imported = self.stores.find(&self.paths, "sideload", &meta.app_name);
                imported.map_or_else(|| from_scan(meta, title), |g| g.title == title)
                    || (title != meta.title
                        && record::source_matches(md).values().any(|m| m.is_sure() && m.title.as_deref() == Some(title)))
            }
        }
    }

    fn wants_rom_title(&self, args: &MetadataApplyArgs, current: Option<&CollectionGameMetadata>) -> bool {
        if args.runner != "sideload" || current.is_some_and(|m| record::is_by_hand(m, ROM_TITLE)) {
            return false;
        }
        let Some(file) = self.local_meta_file() else { return false };
        let Some(meta) = file.games.get(&args.app_name).filter(|m| scanned(m)) else { return false };
        let wanted =
            args.only_fields.as_ref().map_or_else(|| self.metadata_settings().use_rom_titles, |f| f.iter().any(|s| s == ROM_TITLE));
        wanted && self.can_update_rom(meta, current, args.overwrite_existing != Some(false))
    }

    /// The sideload store merely echoes the scan name. It may still supply
    /// other fields, but cannot vouch for a catalogue's guess about a ROM.
    pub(super) fn decide_game(
        &self,
        sources: &SourceRegistry,
        args: &MetadataApplyArgs,
        candidates: &[MetadataCandidate],
        current: Option<&CollectionGameMetadata>,
    ) -> Decision {
        let title =
            candidates.iter().any(|c| c.matched_by == Some(MatchedBy::FuzzyTitle) && sources.get(&c.source).is_some_and(offers_title))
                && self.wants_rom_title(args, current);
        decide(candidates, current, &|s| is_picture_source(sources, s) || (title && s == STORE))
    }
}

/// Split only trailing sets of tags. Brackets may be nested in a folder name.
fn tagged(name: &str) -> (&str, &str) {
    let name = name.trim_end();
    let mut base = name;
    while base.ends_with([')', ']']) {
        let mut depth = 0;
        let start = base.char_indices().rev().find_map(|(i, c)| {
            match c {
                ')' | ']' => depth += 1,
                '(' | '[' => depth -= 1,
                _ => {}
            }
            (depth == 0).then_some(i)
        });
        let Some(i) = start.filter(|i| *i > 0) else { break };
        base = base[..i].trim_end();
    }
    (base, name[base.len()..].trim())
}

fn display_name(meta: &LocalGameMeta, title: &str, collision: bool) -> String {
    // The scanner keeps tags when versions would otherwise look alike.
    let (_, mut suffix) = tagged(&meta.title);
    if suffix.is_empty() && collision {
        // Two different scan names can point at the same catalogue game.
        if let Some(rom) = meta.roms.iter().flatten().next() {
            let file = rom.path.rsplit(['/', '\\']).next().unwrap_or_default();
            suffix = tagged(strip_extension(file)).1;
        }
        if suffix.is_empty() && !meta.title.is_empty() && meta.title != title {
            return format!("{title} ({})", meta.title);
        }
    }
    if suffix.is_empty() || title.ends_with(suffix) {
        title.to_owned()
    } else {
        format!("{title} {suffix}")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Confidence {
    Pinned,
    Sure,
}

fn confidence(args: &MetadataApplyArgs, md: Option<&CollectionGameMetadata>, c: &MetadataCandidate) -> Option<Confidence> {
    let id = c.match_id.as_deref();
    let old = md.and_then(|m| record::source_match(m, &c.source)).filter(|m| Some(m.id.as_str()) == id);
    let pinned = match args.pins.as_ref().and_then(|p| p.get(&c.source)) {
        Some(pin) => pin.is_some() && pin.as_deref() == id,
        None => old.as_ref().is_some_and(|m| m.pinned),
    };
    // A lookup by a previously guessed id does not upgrade that guess.
    let guessed = c.matched_by == Some(MatchedBy::SourceId) && old.is_some_and(|m| m.matched_by == Some(MatchedBy::FuzzyTitle));
    if pinned {
        Some(Confidence::Pinned)
    } else if !guessed && c.matched_by.is_some_and(MatchedBy::is_sure) {
        Some(Confidence::Sure)
    } else {
        None
    }
}

impl MetadataService {
    /// Return the actual before/after pair for the report and undo log.
    /// The user may have edited the game during a network or image fetch.
    pub(super) fn save_fetched(
        &self,
        before: Option<CollectionGameMetadata>,
        mut md: CollectionGameMetadata,
    ) -> Result<(Option<CollectionGameMetadata>, CollectionGameMetadata)> {
        let overlay = (md.runner == "sideload").then(|| self.local_meta_file()).flatten();
        let Some(meta) = overlay.as_ref().and_then(|f| f.games.get(&md.app_name)).filter(|m| scanned(m)) else {
            return Ok((before, upsert_game_metadata(&self.paths, md)?));
        };
        json_store::update::<MetadataFile, _>(&self.paths.metadata(), |file| {
            let key = metadata_key(&md.runner, &md.app_name);
            let latest = file.games.get(&key).cloned().map(tidy);
            if let Some(now) = &latest {
                let original = before.unwrap_or_else(|| blank_metadata(&md.app_name, &md.runner));
                md = super::undo::apply_fetched(&original, &md, now)?;
            } else if before.is_some() {
                bail!(tr!("The game changed during the update. Try again."));
            }

            // Two aliases can converge on a third name in the same batch.
            // Check the saved names as well as the scan names at commit time.
            if let Some(title) = md.title.as_deref().filter(|t| {
                latest.as_ref().and_then(|m| m.title.as_deref()) != Some(*t)
                    && md.field_sources.get(ROM_TITLE).is_some_and(|s| s != "manual")
            }) {
                let collision = file.games.values().any(|other| {
                    other.runner == md.runner
                        && other.app_name != md.app_name
                        && other.title.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(title))
                        && overlay.as_ref().and_then(|f| f.games.get(&other.app_name)).is_some_and(|m| scanned(m) && same_system(meta, m))
                });
                if collision {
                    md.title = Some(display_name(meta, title, true));
                }
            }
            file.games.insert(key, md.clone());
            Ok((latest, md))
        })
    }

    pub(super) fn scanned_rom(&self, runner: &str, app_name: &str) -> bool {
        runner == "sideload" && self.local_meta_file().as_ref().and_then(|f| f.games.get(app_name)).is_some_and(scanned)
    }

    /// None for games outside the scanner. An empty list keeps a ROM's
    /// current name, including when no reliable title was found.
    pub(super) fn rom_titles(
        &self,
        sources: &SourceRegistry,
        settings: &MetadataSettings,
        args: &MetadataApplyArgs,
        current: Option<&CollectionGameMetadata>,
        candidates: &[MetadataCandidate],
    ) -> Option<IndexMap<String, String>> {
        if args.runner != "sideload" {
            return None;
        }
        let file = self.local_meta_file()?;
        let meta = file.games.get(&args.app_name).filter(|m| scanned(m))?;
        let mut titles = IndexMap::new();
        if !self.can_update_rom(meta, current, args.overwrite_existing != Some(false)) {
            return Some(titles);
        }
        let details = sources.ordered(settings, SourceKind::Details);
        let prefer_launchbox =
            details.iter().filter(|d| offers_title(d)).map(|d| &d.id).eq(sources.descriptors().filter(|d| offers_title(d)).map(|d| &d.id));
        let mut choices = Vec::new();
        for d in details {
            if !offers_title(d) || !is_on(settings, &d.id) || !is_field_on(settings, &d.id, ROM_TITLE) {
                continue;
            }
            let Some(c) = candidates.iter().find(|c| c.source == d.id) else { continue };
            let Some(confidence) = confidence(args, current, c) else { continue };
            let Some(title) = c.metadata.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) else { continue };
            let order = (args.source.as_ref() != Some(&d.id), confidence, prefer_launchbox && d.id != launchbox::SOURCE);
            let collision = title != meta.title
                && file.games.values().any(|other| {
                    other.app_name != args.app_name && other.title.eq_ignore_ascii_case(title) && scanned(other) && same_system(meta, other)
                });
            choices.push((order, d.id.clone(), display_name(meta, title, collision)));
        }
        choices.sort_by_key(|c| c.0);
        titles.extend(choices.into_iter().map(|(_, id, title)| (id, title)));
        Some(titles)
    }
}

pub(super) fn apply(
    proposed: &mut CollectionGameMetadata,
    args: &MetadataApplyArgs,
    settings: &MetadataSettings,
    titles: &IndexMap<String, String>,
) {
    if record::is_locked(proposed, ROM_TITLE) && !args.locks.as_ref().is_some_and(|locks| locks.contains_key(ROM_TITLE)) {
        return;
    }
    let requested = args.only_fields.as_ref().map_or(settings.use_rom_titles, |f| f.iter().any(|s| s == ROM_TITLE));
    let choice = match args.field_picks.as_ref().and_then(|p| p.get(ROM_TITLE)) {
        Some(id) => titles.get_key_value(id),
        None if args.field_picks.is_none() && requested => titles.first(),
        // Fix matches follows an explicit correction to the source which
        // already owns this title, even after a one-time title update.
        None if args.field_picks.is_none() && args.only_fields.is_none() => proposed
            .field_sources
            .get(ROM_TITLE)
            .filter(|id| args.pins.as_ref().and_then(|p| p.get(*id)).is_some_and(Option::is_some))
            .and_then(|id| titles.get_key_value(id)),
        _ => None,
    };
    if let Some((source, name)) = choice {
        proposed.title = Some(name.clone());
        proposed.field_sources.insert(ROM_TITLE.into(), source.clone());
    }
}

#[cfg(test)]
mod tests {
    use heronite_data::models::{LocalGameRom, LocalMetaFile};
    use heronite_data::DataPaths;

    use super::*;
    use crate::record::SourceMatch;

    fn rom() -> LocalGameMeta {
        LocalGameMeta {
            app_name: "game".into(),
            runner: "sideload".into(),
            source: "emulator".into(),
            title: "Legend, The (USA) [Rev 2]".into(),
            roms: Some(vec![LocalGameRom {
                name: Some("Legend, The".into()),
                path: "Legend, The (USA) [Rev 2].nes".into(),
                extra: Default::default(),
            }]),
            ..Default::default()
        }
    }

    fn candidate(id: &str, title: &str, by: MatchedBy) -> MetadataCandidate {
        let mut md = blank_metadata("game", "sideload");
        md.title = Some(title.into());
        MetadataCandidate::new(id, md, Some(by)).with_id(Some("1".into()))
    }

    #[test]
    fn preserves_version_tags_without_adding_them_to_a_single_copy() {
        let mut m = rom();
        assert_eq!(display_name(&m, "The Legend", false), "The Legend (USA) [Rev 2]");
        assert_eq!(display_name(&m, "The Legend (USA) [Rev 2]", false), "The Legend (USA) [Rev 2]");
        m.title = "Legend, The".into();
        assert_eq!(display_name(&m, "The Legend", false), "The Legend");
        assert_eq!(display_name(&m, "The Legend", true), "The Legend (USA) [Rev 2]");
        m.title = "Demon's Souls (Demon's Souls (USA))".into();
        assert_eq!(display_name(&m, "Demon's Souls", false), m.title);
        m.title = "A (Very) Long Story".into();
        assert_eq!(display_name(&m, "A Long Story", false), "A Long Story");
    }

    #[test]
    fn keeps_unattributed_hand_edits_and_ignores_non_scanner_imports() {
        let dir = tempfile::tempdir().unwrap();
        let svc = service(&dir);
        let mut m = rom();
        let mut md = blank_metadata("game", "sideload");
        md.title = Some("Legend, The".into());
        assert!(svc.can_update_rom(&m, Some(&md), false));
        md.title = Some("The Legend".into());
        m.title = "The Legend".into();
        assert!(!svc.can_update_rom(&m, Some(&md), true));
        m.source = "ext:romm".into();
        assert!(!scanned(&m));
        m.source = "manual".into();
        assert!(!scanned(&m));
    }

    #[test]
    fn old_multidisc_imports_and_provider_titles_are_not_hand_edits() {
        let dir = tempfile::tempdir().unwrap();
        let svc = service(&dir);
        let mut m = rom();
        m.title = "Final Fantasy VII (USA)".into();
        let disc = &mut m.roms.as_mut().unwrap()[0];
        disc.path = "Final Fantasy VII (USA) (Disc 1).chd".into();
        disc.name = Some("Disc 1".into());
        let library = serde_json::json!({"games":[{"runner":"sideload","app_name":"game","title":m.title}]});
        json_store::write(&svc.paths.sideload_library(), &library).unwrap();
        let mut md = blank_metadata("game", "sideload");
        md.title = Some(m.title.clone());
        assert!(svc.can_update_rom(&m, Some(&md), false));
        md.title = Some("Final Fantasy VII".into());
        let old = SourceMatch { id: "2".into(), title: md.title.clone(), matched_by: Some(MatchedBy::ExactTitle), ..Default::default() };
        record::set_source_match(&mut md, "igdb", old, None);
        assert!(svc.can_update_rom(&m, Some(&md), false));
        // An old manual edit changes the overlay too.
        m.title = md.title.clone().unwrap();
        assert!(!svc.can_update_rom(&m, Some(&md), true));
    }

    #[test]
    fn a_saved_guess_is_not_evidence_until_pinned() {
        let mut md = blank_metadata("game", "sideload");
        let guessed = SourceMatch { id: "1".into(), matched_by: Some(MatchedBy::FuzzyTitle), ..Default::default() };
        record::set_source_match(&mut md, "launchbox", guessed, None);
        let c = candidate("launchbox", "Name", MatchedBy::SourceId);
        let mut args = MetadataApplyArgs::default();
        assert!(confidence(&args, Some(&md), &c).is_none());
        args.pins = Some([("launchbox".into(), Some("1".into()))].into());
        assert!(matches!(confidence(&args, Some(&md), &c), Some(Confidence::Pinned)));
    }

    fn service(dir: &tempfile::TempDir) -> MetadataService {
        let paths = DataPaths::at(dir.path());
        let mut overlay = LocalMetaFile::default();
        overlay.games.insert("game".into(), rom());
        json_store::write(&paths.local_meta(), &overlay).unwrap();
        MetadataService::new(paths)
    }

    #[test]
    fn automatic_titles_prefer_launchbox_then_follow_custom_source_order_and_pins() {
        let dir = tempfile::tempdir().unwrap();
        let svc = service(&dir);
        let mut args = MetadataApplyArgs { runner: "sideload".into(), app_name: "game".into(), ..Default::default() };
        let candidates = [
            candidate("store", "Local name", MatchedBy::Game),
            candidate("lutris", "Lutris name", MatchedBy::ExactTitle),
            candidate("launchbox", "LaunchBox name", MatchedBy::ExactTitle),
            candidate("igdb", "Guess", MatchedBy::FuzzyTitle),
        ];
        let mut m = svc.metadata_settings();
        let choices = |args: &MetadataApplyArgs, m: &MetadataSettings| svc.rom_titles(&svc.sources(), m, args, None, &candidates).unwrap();
        let titles = choices(&args, &m);
        assert_eq!(titles.keys().map(String::as_str).collect::<Vec<_>>(), ["launchbox", "lutris"]);
        assert_eq!(titles["launchbox"], "LaunchBox name (USA) [Rev 2]");
        m.source_order = vec!["steamgriddb".into()];
        assert_eq!(choices(&args, &m).first().unwrap().0, "launchbox");
        m.source_order = vec!["lutris".into(), "launchbox".into()];
        assert_eq!(choices(&args, &m).first().unwrap().0, "lutris");
        args.pins = Some([("launchbox".into(), Some("1".into()))].into());
        assert_eq!(choices(&args, &m).first().unwrap().0, "launchbox");
        heronite_data::source_prefs::set_on(&mut m, "launchbox", false);
        assert_eq!(choices(&args, &m).first().unwrap().0, "lutris");
    }

    #[test]
    fn a_lock_added_while_fetching_also_protects_an_unedited_name() {
        let dir = tempfile::tempdir().unwrap();
        let svc = service(&dir);
        let original = blank_metadata("game", "sideload");
        let mut locked = original.clone();
        record::set_locked(&mut locked, ROM_TITLE, true);
        upsert_game_metadata(&svc.paths, locked).unwrap();
        let mut fetched = candidate("launchbox", "From the database", MatchedBy::ExactTitle).metadata;
        fetched.field_sources.insert(ROM_TITLE.into(), "launchbox".into());
        let (_, saved) = svc.save_fetched(Some(original), fetched).unwrap();
        assert!(saved.title.is_none() && !saved.field_sources.contains_key(ROM_TITLE));
        assert!(record::is_locked(&saved, ROM_TITLE));
    }

    #[test]
    fn saving_a_fetch_cannot_erase_an_edit_made_during_the_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let svc = service(&dir);
        let mut md = blank_metadata("game", "sideload");
        md.title = Some("Personal title".into());
        md.field_sources.insert(ROM_TITLE.into(), "manual".into());
        upsert_game_metadata(&svc.paths, md).unwrap();
        let mut fetched = candidate("launchbox", "From the database", MatchedBy::ExactTitle).metadata;
        fetched.field_sources.insert(ROM_TITLE.into(), "launchbox".into());
        fetched.description = Some("New description".into());
        let (latest, saved) = svc.save_fetched(None, fetched).unwrap();
        assert_eq!(latest.unwrap().title.as_deref(), Some("Personal title"));
        assert_eq!(saved.title.as_deref(), Some("Personal title"));
        assert_eq!(saved.field_sources[ROM_TITLE], "manual");
        assert_eq!(saved.description.as_deref(), Some("New description"));
    }
}
