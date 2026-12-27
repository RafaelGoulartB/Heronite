//! Optional library-wide ProtonDB ratings. The cache is independent of library
//! metadata, so bulk jobs need not wait for the last in-flight requests.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use heronite_data::library::Library;
use heronite_data::source_prefs::protondb_library_on;
use parking_lot::Mutex;

use super::MetadataService;
use crate::protondb::{self, LibraryRefresh, ProtonDbProgress, ProtonDbStats};

static RUNNING: AtomicBool = AtomicBool::new(false);

struct Running<'a>(&'a Mutex<ProtonDbProgress>);

impl<'a> Running<'a> {
    fn take(progress: &'a Mutex<ProtonDbProgress>) -> Option<Self> {
        (!RUNNING.swap(true, Ordering::SeqCst)).then(|| Self(progress))
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.lock().running = false;
        RUNNING.store(false, Ordering::SeqCst);
    }
}

fn library_ids(library: &Library) -> Vec<String> {
    let mut installed = Vec::new();
    let mut others = Vec::new();
    for g in &library.games {
        if g.launch_kind.as_deref() == Some("emulator")
            || g.meta.as_deref().is_some_and(|m| {
                m.source.starts_with("ext:") && m.platform_id.as_deref().is_some_and(|p| !p.trim().is_empty() && p != "other")
            })
        {
            continue;
        }
        if let Some(id) = g.tag_steam_id() {
            let ids = if g.installed { &mut installed } else { &mut others };
            ids.push(id.to_owned());
        }
    }
    installed.extend(others);
    installed
}

impl MetadataService {
    pub fn protondb_progress(&self) -> ProtonDbProgress {
        *self.protondb_progress.lock()
    }

    pub fn cancel_protondb(&self) {
        self.protondb_cancel.store(true, Ordering::SeqCst);
    }

    pub fn protondb_cache_stats(&self) -> ProtonDbStats {
        protondb::cache_stats(&self.paths)
    }

    pub fn clear_protondb_cache(&self) -> Result<()> {
        let mut progress = self.protondb_progress.lock();
        self.cancel_protondb();
        match std::fs::remove_file(self.paths.protondb()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        *progress = ProtonDbProgress::default();
        Ok(())
    }

    /// Refresh installed PC games first. Give way as soon as a bulk job is pending.
    pub fn refresh_protondb_while(&self, force_all: bool, should_stop: &dyn Fn() -> bool, on_batch: &dyn Fn()) -> Result<LibraryRefresh> {
        if !protondb_library_on(&self.metadata_settings()) {
            return Ok(LibraryRefresh::default());
        }
        let mut progress = self.protondb_progress.lock();
        let Some(_running) = Running::take(&self.protondb_progress) else { return Ok(LibraryRefresh::default()) };
        self.protondb_cancel.store(false, Ordering::SeqCst);
        *progress = ProtonDbProgress { running: true, ..Default::default() };
        drop(progress);
        if self.job_pending() {
            return Ok(LibraryRefresh::default());
        }
        // Release the library snapshot before the first HTTP request.
        let ids = library_ids(&Library::load(&self.paths)?);
        let refresh = if force_all { protondb::refresh_library_all } else { protondb::refresh_library };
        let saved_after_clear = Cell::new(false);
        let result = refresh(
            &self.paths,
            &self.http,
            &ids,
            protondb::LIBRARY_GAP,
            protondb::LIBRARY_WORKERS,
            &|| should_stop() || self.protondb_cancel.load(Ordering::SeqCst) || self.job_pending(),
            &|p| {
                let mut progress = self.protondb_progress.lock();
                if progress.running {
                    *progress = p;
                }
            },
            &|| {
                if self.protondb_progress().running {
                    on_batch();
                } else {
                    saved_after_clear.set(true);
                }
            },
        );
        // Ordinary cancellation keeps partial results. A clear resets progress
        // as well, and must also remove any batch still in flight at the time.
        if saved_after_clear.get() {
            self.clear_protondb_cache()?;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::paths::DataPaths;

    #[test]
    fn panic_releases_the_refresh_and_resets_progress() {
        let progress = Mutex::new(ProtonDbProgress { running: true, ..Default::default() });
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _running = Running::take(&progress).unwrap();
            panic!("refresh failed");
        }));
        assert!(panicked.is_err());
        assert!(!progress.lock().running);
        let running = Running::take(&progress).unwrap();
        assert!(Running::take(&progress).is_none());
        assert!(Running::take(&progress).is_none());
        drop(running);
        assert!(Running::take(&progress).is_some());
    }

    #[test]
    fn disabled_by_default_even_for_forced_refreshes() {
        let dir = tempfile::tempdir().unwrap();
        let service = MetadataService::new(DataPaths::at(dir.path()));
        // Reading the library would fail.
        std::fs::create_dir_all(service.paths.sideload_library()).unwrap();
        for force in [false, true] {
            let result = service.refresh_protondb_while(force, &|| panic!("unexpected work"), &|| panic!("unexpected save")).unwrap();
            assert_eq!(result, LibraryRefresh::default());
        }
        assert_eq!(service.protondb_progress(), ProtonDbProgress::default());
        assert!(!service.paths.collection_settings().exists());
        assert!(!service.paths.protondb().exists());
    }
}
