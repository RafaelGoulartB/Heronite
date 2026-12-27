//! Staging, registration and recovery for local itch.io archives.

#[cfg(unix)]
use std::fs::File;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};
use heronite_data::{json_store, proc::Cancel, DataPaths};
use heronite_epic::progress::Progress;
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::archive::{self, LocalZip};
use crate::butler::Butler;
use crate::provenance::{self, LocalProgram};
use crate::{db, files, user};

const FINALIZE_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Serialize, Deserialize)]
struct Pending {
    folder: PathBuf,
    source: LocalZip,
    windows: bool,
    ready: bool,
}

/// The error contains a folder that needs recovery. Keep it in the queue
/// history even if the user requested cancellation during registration.
#[derive(Debug)]
pub(crate) struct Recovery(String);

impl std::fmt::Display for Recovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Recovery {}

fn recovery(folder: &Path, error: impl std::fmt::Display) -> anyhow::Error {
    Recovery(format!("{}: {error}", tr!("The extracted files are at {path}", path = folder.display()))).into()
}

pub(crate) fn install(
    paths: &DataPaths,
    butler: &Butler,
    game_id: i64,
    upload: i64,
    source: &LocalZip,
    base: &Path,
    windows: bool,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Progress),
) -> Result<()> {
    ensure!(cfg!(target_os = "linux"), "installing from a local itch.io ZIP is supported on Linux");
    ensure!(source.path.is_absolute() && base.is_absolute(), "the ZIP and installation paths must be absolute");
    let expected = source.source.as_ref().context(tr!("Choose the ZIP file again to verify its contents."))?;
    check_account(paths, source)?;
    let base = checked_location(base)?;
    let parent = paths.itch_db().with_file_name("zip-installs");
    fs::create_dir_all(&parent)?;
    let lock = OpenOptions::new().write(true).create(true).truncate(false).open(parent.join(format!("{game_id}-{upload}.lock")))?;
    let _job = user::lock_until(lock, Instant::now() + FINALIZE_TIMEOUT, cancel)?;
    let journal = parent.join(format!("{game_id}-{upload}.json"));
    let pending = json_store::read_value(&journal)?;
    let previous = if pending.is_null() { None } else { Some(serde_json::from_value::<Pending>(pending)?) };
    let prefix = format!("itch-{game_id}-");
    let caves = files::caves_of(paths, game_id)?;
    let existing = caves.iter().find(|cave| cave.upload_id == upload);

    let extracted = if let Some(previous) = previous {
        ensure!(
            previous.folder.parent() == Some(base.as_path())
                && previous.folder.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(prefix.as_bytes())),
            "the pending ZIP is at a different installation location"
        );
        if let Some(cave) = existing {
            return complete(paths, &journal, &previous, cave);
        }
        if previous.folder.try_exists()? {
            check_private(&previous.folder)?;
            if previous.ready {
                if &previous.source != source || previous.windows != windows || provenance::receipt_path(&previous.folder).try_exists()? {
                    return Err(recovery(&previous.folder, "finish recovering the previous ZIP installation before retrying"));
                }
                previous.folder
            } else {
                fs::remove_dir_all(&previous.folder)?;
                prepare(butler, &base, &prefix, &journal, game_id, upload, source, windows, expected.workspace_bytes(), cancel, progress)?
            }
        } else {
            prepare(butler, &base, &prefix, &journal, game_id, upload, source, windows, expected.workspace_bytes(), cancel, progress)?
        }
    } else {
        ensure!(existing.is_none(), tr!("This file is already installed"));
        prepare(butler, &base, &prefix, &journal, game_id, upload, source, windows, expected.workspace_bytes(), cancel, progress)?
    };

    let pending = Pending { folder: extracted, source: source.clone(), windows, ready: true };
    let result = register(paths, butler, game_id, upload, &base, &pending, cancel);
    // register has stopped its daemon. Use the database and receipt even when
    // the connection closed before Butler could send a successful response.
    let caves = files::caves_of(paths, game_id).map_err(|err| recovery(&pending.folder, err))?;
    if let Some(cave) = caves.iter().find(|cave| cave.upload_id == upload && cave.folder == pending.folder) {
        return complete(paths, &journal, &pending, cave);
    }
    Err(recovery(&pending.folder, result.err().unwrap_or_else(|| anyhow::anyhow!("Butler did not register the extracted folder"))))
}

fn check_account(paths: &DataPaths, source: &LocalZip) -> Result<()> {
    ensure!(
        db::account(paths).is_some_and(|account| account.profile_id == source.profile_id),
        tr!("The itch.io sign-in changed. Choose the file again.")
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn prepare(
    butler: &Butler,
    base: &Path,
    prefix: &str,
    journal: &Path,
    game_id: i64,
    upload: i64,
    source: &LocalZip,
    windows: bool,
    required: u64,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf> {
    let space = heronite_epic::disk::check(base.to_str().context("the installation path is not Unicode")?)
        .context("could not check available space for the ZIP installation")?;
    ensure!(space.writable && space.free >= required, tr!("There is not enough writable space to install the ZIP."));
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let folder = builder.tempdir_in(base)?;
    check_private(folder.path())?;
    let mut pending = Pending { folder: folder.path().into(), source: source.clone(), windows, ready: false };
    save_pending(journal, &pending)?;
    archive::extract(source, folder.path(), cancel, |written, total| {
        progress(Progress { percent: written as f64 * 100. / total as f64, ..Default::default() });
    })?;
    let verdict = butler.configure_zip(folder.path(), windows, cancel)?;
    let program = db::zip_program(&verdict, windows, source.program.as_deref())
        .context(tr!("No usable launch program was found for the selected platform."))?;
    let relative = archive::safe_relative(&program)?;
    ensure!(folder.path().join(&relative).is_file(), tr!("The selected program is missing from the ZIP"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        File::open(folder.path().join(&relative))?.set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    provenance::write_local(folder.path(), game_id, upload, &LocalProgram { relative: Some(relative), windows })?;
    pending.ready = true;
    save_pending(journal, &pending)?;
    Ok(folder.keep())
}

fn save_pending(path: &Path, pending: &Pending) -> Result<()> {
    let bytes = json_store::to_electron_store_bytes(pending)?;
    heronite_data::temps::write_atomic(path, &bytes, Some(0o600))?;
    #[cfg(unix)]
    File::open(path.parent().context("the ZIP recovery record has no parent directory")?)?.sync_all()?;
    Ok(())
}

fn register(paths: &DataPaths, butler: &Butler, game_id: i64, upload: i64, base: &Path, pending: &Pending, cancel: &Cancel) -> Result<()> {
    let deadline = Instant::now() + FINALIZE_TIMEOUT;
    let _profile = user::profile_lock_until(paths, deadline, cancel)?;
    check_account(paths, &pending.source)?;
    let profile_id = pending.source.profile_id;
    let mut daemon = butler.start_bounded(paths, deadline)?;
    let result = daemon.call_bounded("Profile.UseSavedLogin", json!({ "profileId": profile_id }), deadline)?;
    ensure!(
        result.pointer("/profile/id").and_then(serde_json::Value::as_i64) == Some(profile_id)
            && user::profile_ids(daemon.call_bounded("Profile.List", json!({}), deadline)?)? == [profile_id]
            && db::only_profile(paths, profile_id)?,
        tr!("The itch.io sign-in changed. Choose the file again.")
    );
    let location = crate::ops::install_location_with(base, |method, params| daemon.call_bounded(method, params, deadline))?;
    ensure!(!cancel.is_requested(), "the installation was canceled");
    daemon.call_bounded(
        "Install.Adopt",
        json!({
            "gameId": game_id,
            "uploadId": upload,
            "installLocationId": location,
            "installFolderName": pending.folder.file_name().and_then(|name| name.to_str()).context("missing installation folder name")?,
            "profileId": profile_id
        }),
        deadline,
    )?;
    Ok(())
}

fn complete(paths: &DataPaths, journal: &Path, pending: &Pending, cave: &db::Cave) -> Result<()> {
    let result = (|| {
        ensure!(cave.folder == pending.folder && provenance::is_adopted(cave), "Butler registration needs reconciliation");
        ensure!(provenance::local_program(cave).is_some(), "the ZIP launch record could not be read");
        files::pick(paths, cave.game_id, &cave.id, true, false)?;
        fs::remove_file(journal)?;
        Ok(())
    })();
    result.map_err(|err: anyhow::Error| recovery(&pending.folder, err))
}

fn checked_location(base: &Path) -> Result<PathBuf> {
    let ancestor = base.ancestors().find(|p| p.is_dir()).context("the installation path has no existing parent")?;
    let relative = base.strip_prefix(ancestor)?;
    ensure!(relative.components().all(|part| matches!(part, std::path::Component::Normal(_))), "invalid ZIP installation path");
    let existing = ancestor.canonicalize()?;
    check_ancestors(&existing, !relative.as_os_str().is_empty())?;
    let base = existing.join(relative);
    fs::create_dir_all(&base)?;
    let base = base.canonicalize()?;
    check_ancestors(&base, false)?;
    Ok(base)
}

#[cfg(target_os = "linux")]
fn check_ancestors(path: &Path, allow_sticky_first: bool) -> Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    // SAFETY: geteuid takes no arguments and returns the current process's effective UID.
    let uid = unsafe { libc::geteuid() };
    for (index, parent) in path.ancestors().enumerate() {
        let info = parent.metadata()?;
        let sticky = info.mode() & 0o1000 != 0 && (index != 0 || allow_sticky_first);
        ensure!(
            (info.uid() == uid || info.uid() == 0) && (info.mode() & 0o022 == 0 || sticky),
            "choose a ZIP install location protected from writes by other users"
        );
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn check_ancestors(_path: &Path, _allow_sticky_first: bool) -> Result<()> {
    anyhow::bail!("installing from a local itch.io ZIP is supported on Linux")
}

fn check_private(folder: &Path) -> Result<()> {
    let info = fs::symlink_metadata(folder)?;
    ensure!(info.is_dir(), "the ZIP staging directory is missing");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        ensure!(info.mode() & 0o077 == 0, "the ZIP staging directory is accessible to other users");
    }
    check_ancestors(folder, false)
}
