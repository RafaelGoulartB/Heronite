//! Changes to a stored record the user makes without asking any source:
//! its locks, the links taken away and the fields emptied. None creates a
//! record.

use anyhow::Result;
use heronite_data::json_store;
use heronite_data::library::metadata_key;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use heronite_data::settings::ALL_FIELDS;
use indexmap::IndexMap;

use super::MetadataService;
use crate::images::remove_metadata_art_of;
use crate::merge::clear_field;
use crate::record;
use crate::store::as_runner;
use crate::types::ArtKind;

impl MetadataService {
    /// Locks or unlocks fields of a stored record (`field -> locked`).
    pub fn set_field_locks(&self, runner: &str, app_name: &str, locks: &IndexMap<String, bool>) -> Result<Option<CollectionGameMetadata>> {
        self.edit_record(runner, app_name, |md| {
            for (field, locked) in locks {
                record::set_locked(md, field, *locked);
            }
        })
    }

    /// Takes away the links of a stored record to `sources` (the games the
    /// user linked it to by hand). The fields the sources gave stay.
    pub fn unlink_sources(&self, runner: &str, app_name: &str, sources: &[String]) -> Result<Option<CollectionGameMetadata>> {
        self.edit_record(runner, app_name, |md| {
            for source in sources {
                record::unlink(md, source);
            }
        })
    }

    /// Empties `fields` of a stored record, as a [`CLEAR`](crate::merge::CLEAR)
    /// pick does: the user's value, so an update that keeps the user's
    /// values leaves them empty. Locked fields are left untouched. A cleared
    /// picture's kept copy goes too.
    pub fn clear_fields(&self, runner: &str, app_name: &str, fields: &[String]) -> Result<Option<CollectionGameMetadata>> {
        let fields: Vec<&str> = fields.iter().map(String::as_str).filter(|f| ALL_FIELDS.contains(f)).collect();
        let saved = self.edit_record(runner, app_name, |md| {
            for field in &fields {
                if record::is_locked(md, field) {
                    continue;
                }
                clear_field(md, field);
                md.field_sources.insert(field.to_string(), "manual".into());
            }
        })?;
        if let Some(md) = &saved {
            self.remove_cleared_art(md, fields.iter().copied());
        }
        Ok(saved)
    }

    /// Removes the kept copies of the pictures among `fields` that `saved`
    /// has none of (a locked one may have kept its picture).
    pub(super) fn remove_cleared_art<'a>(&self, saved: &CollectionGameMetadata, fields: impl Iterator<Item = &'a str>) {
        for kind in fields.filter_map(ArtKind::from_field) {
            if kind.of_record(saved).is_none_or(str::is_empty) {
                remove_metadata_art_of(&self.paths, &saved.runner, &saved.app_name, kind);
            }
        }
    }

    /// Runs `edit` on the stored record of the game, if it has one, and saves it.
    fn edit_record(
        &self,
        runner: &str,
        app_name: &str,
        edit: impl FnOnce(&mut CollectionGameMetadata),
    ) -> Result<Option<CollectionGameMetadata>> {
        let key = metadata_key(as_runner(runner), app_name);
        json_store::update::<MetadataFile, _>(&self.paths.metadata(), |file| {
            let Some(md) = file.games.get_mut(&key) else { return Ok(None) };
            edit(md);
            Ok(Some(md.clone()))
        })
    }
}
