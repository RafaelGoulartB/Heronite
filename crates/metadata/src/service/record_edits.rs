//! Changes to a stored record the user makes without asking any source:
//! its locks and the links taken away. None creates a record.

use anyhow::Result;
use heronite_data::json_store;
use heronite_data::library::metadata_key;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use indexmap::IndexMap;

use super::MetadataService;
use crate::record;
use crate::store::as_runner;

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
