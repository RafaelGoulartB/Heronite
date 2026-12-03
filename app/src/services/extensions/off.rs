//! Whether the general extensions are off for this run, and why. Decided
//! once at startup ([`set_off_for_this_run`], in `main`) and read by
//! everything that could start or run one: the service (installed
//! extensions, `--ext-dev` folders, events, schedules, the launch hook,
//! surfaces and widgets), the Collection's moments and the library sync.
//!
//! Off for the run means nothing of theirs runs. What is installed stays
//! installed and keeps whether it is on: the next normal start runs them
//! again. The Extensions window can still turn one on or off for then
//! ([`ExtensionsService::off_list`](super::ExtensionsService::off_list)).

use std::path::Path;
use std::sync::OnceLock;

use heronite_ext::store::PACKAGES_DIR;
use heronite_ext::ExtStore;
use heronite_i18n::tr;

/// The environment switch that turns them off (tests, screenshot captures).
pub const DISABLE_ENV: &str = "HERONITE_DISABLE_EXTENSIONS";

/// Why the extensions are off for this run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffReason {
    /// [`DISABLE_ENV`] is set.
    Env,
    /// Started with `--safe-mode`.
    SafeMode,
    /// The previous start did not stay up while extensions were on
    /// (`system::start_guard`).
    PreviousStartFailed,
}

impl OffReason {
    /// The reason for a run, when there is one. When several apply, the
    /// environment wins (a test or capture setup, not the user's run), then
    /// `--safe-mode` (what the user asked for), then the start guard.
    pub fn choose(env: bool, safe_mode: bool, previous_start_failed: bool) -> Option<Self> {
        if env {
            Some(Self::Env)
        } else if safe_mode {
            Some(Self::SafeMode)
        } else if previous_start_failed {
            Some(Self::PreviousStartFailed)
        } else {
            None
        }
    }

    /// For the log.
    pub fn log_text(self) -> &'static str {
        match self {
            Self::Env => DISABLE_ENV,
            Self::SafeMode => "--safe-mode",
            Self::PreviousStartFailed => "the previous start did not stay up",
        }
    }

    /// What the Extensions window and Settings say.
    pub fn text(self) -> &'static str {
        match self {
            Self::Env => tr!("Extensions are disabled for this session."),
            Self::SafeMode => tr!("Heronite started in safe mode: extensions are off for this run."),
            Self::PreviousStartFailed => tr!("Heronite did not open properly last time, so extensions are off for this run."),
        }
    }
}

static OFF: OnceLock<Option<OffReason>> = OnceLock::new();

/// Sets why the extensions are off for this run (`None`: they run). Once,
/// before anything reads it.
pub fn set_off_for_this_run(reason: Option<OffReason>) {
    if OFF.set(reason).is_err() {
        log::warn!("extensions: whether they run was already decided; {reason:?} is ignored");
    }
    if let Some(reason) = reason {
        log::info!("general extensions are off for this run ({})", reason.log_text());
    }
}

/// Why the extensions are off for this run, if they are. Before `main`
/// decides (tests), only [`DISABLE_ENV`] counts.
pub fn off_for_this_run() -> Option<OffReason> {
    *OFF.get_or_init(|| OffReason::choose(crate::env::flag(DISABLE_ENV), false, false))
}

/// Whether an installed extension under the data folder `root` is on (and
/// not stopped by its failures). Reads only their install records: cheap
/// enough for the start.
pub fn any_enabled(root: &Path) -> bool {
    let store = ExtStore::new(root);
    heronite_package::store::folders(&root.join(PACKAGES_DIR))
        .into_iter()
        .any(|(id, _)| store.read_record(&id).is_some_and(|r| r.enabled && r.stopped_reason.is_none()))
}

/// An installed extension as the Extensions window lists it while they are
/// off for the run: read from disk, nothing started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OffExt {
    pub id: String,
    pub name: String,
    pub version: String,
    /// On for the next start.
    pub enabled: bool,
}

/// The installed extensions under `root`, by id. Blocking.
pub(super) fn read_off_list(root: &Path) -> Vec<OffExt> {
    let store = ExtStore::new(root);
    heronite_package::store::folders(&store.packages_dir())
        .into_iter()
        .map(|(id, _)| {
            let record = store.read_record(&id);
            let manifest = store.read_installed_manifest(&id);
            OffExt {
                name: manifest.as_ref().map_or_else(|| id.clone(), |m| m.name.clone()),
                version: manifest.map(|m| m.version.to_string()).or_else(|| record.as_ref().map(|r| r.version.clone())).unwrap_or_default(),
                enabled: record.is_some_and(|r| r.enabled && r.stopped_reason.is_none()),
                id,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_wins_then_safe_mode_then_the_guard() {
        assert_eq!(OffReason::choose(false, false, false), None);
        assert_eq!(OffReason::choose(true, false, false), Some(OffReason::Env));
        assert_eq!(OffReason::choose(true, true, true), Some(OffReason::Env));
        assert_eq!(OffReason::choose(false, true, false), Some(OffReason::SafeMode));
        assert_eq!(OffReason::choose(false, true, true), Some(OffReason::SafeMode));
        assert_eq!(OffReason::choose(false, false, true), Some(OffReason::PreviousStartFailed));
    }

    fn install(root: &Path, id: &str, record: serde_json::Value) {
        let dir = root.join(PACKAGES_DIR).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("install.json"), record.to_string()).unwrap();
    }

    fn record(enabled: bool, stopped: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "installedAt": "", "from": "", "origin": { "kind": "file" }, "sha256": "", "contentSha256": "",
            "version": "1.0.0", "author": "", "permissionsDigest": "", "enabled": enabled, "stoppedReason": stopped,
        })
    }

    #[test]
    fn only_an_enabled_extension_that_is_not_stopped_counts() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!any_enabled(dir.path()), "nothing installed");
        install(dir.path(), "off-one", record(false, None));
        install(dir.path(), "stopped-one", record(true, Some("failed 5 times")));
        assert!(!any_enabled(dir.path()));
        install(dir.path(), "on-one", record(true, None));
        assert!(any_enabled(dir.path()));

        let list = read_off_list(dir.path());
        let on: Vec<(&str, bool)> = list.iter().map(|e| (e.id.as_str(), e.enabled)).collect();
        assert_eq!(on, [("off-one", false), ("on-one", true), ("stopped-one", false)]);
        // No manifest to read: named by its id, the version from its record.
        assert_eq!((list[1].name.as_str(), list[1].version.as_str()), ("on-one", "1.0.0"));
    }
}
