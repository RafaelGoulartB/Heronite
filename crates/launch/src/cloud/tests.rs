use super::*;
use std::cell::{Cell, RefCell};
use std::fs;
use std::io::Read;
use std::path::PathBuf;

#[derive(Default)]
struct Store {
    files: RefCell<BTreeMap<String, String>>,
    uploads: Cell<usize>,
    offline: Cell<bool>,
    partial: Cell<bool>,
    corrupt: Cell<bool>,
}

impl Provider for &Store {
    fn revision(&mut self) -> Result<String> {
        ensure!(!self.offline.get(), "offline");
        fingerprint(&*self.files.borrow())
    }

    fn download(&self, vault: &Vault, _: &dyn Fn() -> Result<()>) -> Result<Files> {
        self.files.borrow().iter().map(|(k, v)| Ok((k.clone(), vault.put(v.as_bytes(), Some(1000))?))).collect()
    }

    fn upload(
        &mut self,
        vault: &Vault,
        pc: &Files,
        _: &Files,
        check: &dyn Fn() -> Result<()>,
        commit: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        commit()?;
        self.uploads.set(self.uploads.get() + 1);
        let mut files = self.files.borrow_mut();
        for (name, item) in pc {
            check()?;
            let mut data = String::new();
            vault.open_copy(item)?.read_to_string(&mut data)?;
            if self.corrupt.get() {
                data.push('!');
            }
            files.insert(name.clone(), data);
            ensure!(!self.partial.get(), "second location failed");
        }
        files.retain(|k, _| pc.contains_key(k));
        Ok(())
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    root: PathBuf,
    store: Store,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let root = dir.path().join("game");
        fs::create_dir_all(root.join("slots")).unwrap();
        Self { _dir: dir, paths, root, store: Store::default() }
    }

    fn pc(&self, text: &str) {
        fs::write(self.root.join("slots/a"), text).unwrap();
    }

    fn cloud(&self, text: &str) {
        self.store.files.borrow_mut().insert("slots/a".into(), text.into());
    }

    fn check(&self, pc: &str, cloud: &str) {
        assert_eq!(fs::read_to_string(self.root.join("slots/a")).unwrap(), pc);
        assert_eq!(self.store.files.borrow()["slots/a"], cloud);
    }

    fn game(&self) -> Game<'_> {
        Game {
            paths: &self.paths,
            runner: "gog",
            app: "42",
            account: "player",
            scope: "prefix",
            folders: ["slots", "prefs"].map(|n| (n.to_string(), self.root.join(n))).into(),
            locations_current: &|| true,
            include: &|name| !name.ends_with(".log"),
        }
    }

    fn run(&self, mode: Mode, ask: &dyn Fn(Question) -> Choice) -> Result<Outcome> {
        self.game().run(&Request { session: None, mode, ask, check: &|| Ok(()) }, || {
            assert_ne!(mode, Mode::Restore, "restore must work offline");
            Ok(&self.store)
        })
    }

    fn auto(&self, mode: Mode) -> Outcome {
        self.run(mode, &|_| panic!("unexpected question")).unwrap()
    }

    fn journal(&self) -> PathBuf {
        fs::read_dir(self.paths.root.join("cloud-save-protection"))
            .unwrap()
            .flatten()
            .map(|e| e.path().join("state.json"))
            .find(|p| p.is_file())
            .unwrap()
    }

    fn base(&self) -> serde_json::Value {
        let state: serde_json::Value = serde_json::from_slice(&fs::read(self.journal()).unwrap()).unwrap();
        state["confirmed"].clone()
    }

    fn synced(&self) {
        self.pc("start");
        self.cloud("start");
        assert_eq!(self.auto(Mode::Both), Outcome::Verified);
    }
}

#[test]
fn equal_and_one_sided_changes_use_content_even_at_the_same_timestamp() {
    let r = Rig::new();
    r.synced();
    let mtime = fs::metadata(r.root.join("slots/a")).unwrap().modified().unwrap();
    r.pc("local");
    fs::OpenOptions::new().write(true).open(r.root.join("slots/a")).unwrap().set_modified(mtime).unwrap();
    assert_eq!(r.auto(Mode::BeforePlay), Outcome::Skipped);
    r.check("local", "start");
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Verified);
    r.check("local", "local");
    r.cloud("other");
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Skipped);
    assert_eq!(r.auto(Mode::BeforePlay), Outcome::Verified);
    r.check("other", "other");
    r.pc("other");
    assert_eq!(r.auto(Mode::Both), Outcome::Verified);
    assert_eq!(r.store.uploads.get(), 1);
}

#[test]
fn truncating_a_populated_slot_to_zero_bytes_requires_a_choice_in_either_direction() {
    for (pc, cloud, mode) in [("start", "", Mode::BeforePlay), ("", "start", Mode::AfterPlay)] {
        let r = Rig::new();
        r.synced();
        let base = r.base();
        r.pc(pc);
        r.cloud(cloud);
        assert_eq!(r.run(mode, &|_| Choice::Later).unwrap(), Outcome::Deferred);
        r.check(pc, cloud);
        assert_eq!(r.base(), base);
        assert_eq!(r.store.uploads.get(), 0);
    }
}

#[test]
fn comparison_identifies_which_side_changed_without_using_dates() {
    for (verified, pc, cloud, reason) in [
        (false, "local", "other", Reason::NoBaseline),
        (true, "local", "start", Reason::PcChanged),
        (true, "start", "other", Reason::CloudChanged),
        (true, "local", "other", Reason::BothChanged),
    ] {
        let r = Rig::new();
        if verified {
            r.synced();
        }
        r.pc(pc);
        r.cloud(cloud);
        let defer = |q: Question| {
            assert_eq!(q.reason, reason);
            Choice::Later
        };
        assert_eq!(r.run(Mode::ForceDownload, &defer).unwrap(), Outcome::Deferred);
        r.check(pc, cloud);
    }
}

#[test]
fn first_use_and_absent_directories_never_reverse_the_requested_direction() {
    let r = Rig::new();
    r.cloud("only remote");
    fs::remove_dir(r.root.join("slots")).unwrap();
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Skipped);
    assert_eq!(
        r.run(Mode::ForceUpload, &|q| {
            assert!(q.versions.iter().all(|v| v.choice.is_none()));
            Choice::UsePc
        })
        .unwrap(),
        Outcome::Deferred
    );
    assert!(!r.root.join("slots").exists());
    assert_eq!(r.run(Mode::BeforePlay, &|_| Choice::UseCloud).unwrap(), Outcome::Verified);
    r.check("only remote", "only remote");
    fs::remove_dir_all(r.root.join("slots")).unwrap();
    assert_eq!(r.run(Mode::AfterPlay, &|_| Choice::UsePc).unwrap(), Outcome::Deferred);
    assert_eq!(r.store.uploads.get(), 0);

    let r = Rig::new();
    r.pc("first save");
    assert_eq!(r.auto(Mode::BeforePlay), Outcome::Skipped);
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Verified);
    r.check("first save", "first save");
}

#[test]
fn a_deferred_conflict_survives_exit_restart_and_network_loss() {
    let r = Rig::new();
    r.synced();
    let base = r.base();
    r.pc("mine");
    r.cloud("theirs");
    assert_eq!(
        r.run(Mode::BeforePlay, &|q| {
            assert_eq!(q.versions[0].bytes, 4);
            assert_eq!(q.versions[1].bytes, 6);
            Choice::PlayOffline
        })
        .unwrap(),
        Outcome::PlayOffline
    );
    r.store.offline.set(true);
    assert!(check_launch(&r.paths, "gog", "42", true, None).unwrap_err().is::<Blocked>());
    check_launch(&r.paths, "gog", "42", false, None).unwrap();
    check_launch(&r.paths, "gog", "unrelated", true, None).unwrap();
    r.pc("after offline play");
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
    assert!(r.run(Mode::Both, &|_| unreachable!()).is_err());
    r.store.offline.set(false);
    assert_eq!(r.run(Mode::Both, &|_| Choice::Later).unwrap(), Outcome::Deferred);
    assert_eq!(r.base(), base);
    r.check("after offline play", "theirs");
    assert_eq!(r.store.uploads.get(), 0);
}

#[test]
fn an_old_account_or_prefix_cannot_block_an_unrelated_offline_launch() {
    let r = Rig::new();
    r.pc("mine");
    r.cloud("theirs");
    assert_eq!(r.run(Mode::BeforePlay, &|_| Choice::Later).unwrap(), Outcome::Deferred);
    let active = |account, folders: &Folders| LocalScope::resolve(&r.paths, account, folders).unwrap();
    let first = active(Some("player"), &r.game().folders);
    let logged_out = active(None, &r.game().folders);
    let other_user = active(Some("other"), &r.game().folders);
    for scope in [None, Some(&first), Some(&logged_out)] {
        assert!(check_launch(&r.paths, "gog", "42", true, scope).unwrap_err().is::<Blocked>());
    }
    check_launch(&r.paths, "gog", "42", true, Some(&other_user)).unwrap();
    let folders = [("slots".into(), r.root.join("other-prefix"))].into();
    let second = active(Some("player"), &folders);
    let locks = check_launch(&r.paths, "gog", "42", true, Some(&second)).unwrap();
    let other = Game { app: "different-title", folders, ..r.game() };
    let request = Request { mode: Mode::Both, session: None, ask: &|_| unreachable!(), check: &|| Ok(()) };
    assert!(other.run(&request, || Ok(&r.store)).unwrap_err().is::<Blocked>());
    drop(locks);
    assert_eq!(other.run(&request, || Ok(&r.store)).unwrap(), Outcome::Verified);
    r.check("mine", "theirs");
}

#[test]
fn a_cancelled_first_force_does_not_leave_unreferenced_copies_on_disk() {
    let r = Rig::new();
    r.pc("pc");
    assert_eq!(r.run(Mode::ForceUpload, &|_| Choice::Later).unwrap(), Outcome::Deferred);
    assert!(r.base().is_null());
    let path = r.journal();
    let mut remaining = fs::read_dir(path.parent().unwrap()).unwrap();
    assert!(remaining.all(|entry| matches!(entry.unwrap().file_name().to_str(), Some("state.json" | "recovery.json"))));
    assert!(r.store.files.borrow().is_empty());
    assert_eq!(r.auto(Mode::Both), Outcome::Verified);
    r.check("pc", "pc");
}

#[test]
fn declining_a_forced_transfer_does_not_block_the_next_uncontested_sync() {
    for mode in [Mode::ForceDownload, Mode::ForceUpload] {
        let r = Rig::new();
        r.synced();
        let base = r.base();
        r.pc("new progress");
        assert_eq!(r.run(mode, &|_| Choice::Later).unwrap(), Outcome::Deferred);
        assert_eq!(r.base(), base);
        r.check("new progress", "start");
        check_launch(&r.paths, "gog", "42", true, None).unwrap();
        assert_eq!(r.auto(Mode::BeforePlay), Outcome::Skipped);
        assert_eq!(r.auto(Mode::AfterPlay), Outcome::Verified);
        r.check("new progress", "new progress");
    }
}

#[test]
fn disjoint_gog_locations_can_be_recovered_in_either_direction_without_silently_merging_progress() {
    for (mode, action) in [
        (Mode::ForceDownload, Choice::CopyCloudFolders),
        (Mode::ForceUpload, Choice::CopyPcFolders),
        (Mode::Both, Choice::CopyCloudFolders),
        (Mode::BeforePlay, Choice::CopyPcFolders),
        (Mode::BeforePlay, Choice::CopyCloudFolders),
    ] {
        let r = Rig::new();
        r.synced();
        let original = r.base();
        r.pc("on pc");
        r.store.files.borrow_mut().clear();
        r.store.files.borrow_mut().insert("prefs/bookmark".to_owned(), "online".to_owned());
        let bookmark = r.root.join("prefs/bookmark");
        let copy = |q: Question| {
            let actions: Vec<_> = q.versions.iter().filter_map(|v| v.choice).collect();
            assert_eq!(actions.len(), if matches!(mode, Mode::Both | Mode::BeforePlay) { 2 } else { 1 });
            assert!(actions.contains(&action));
            action
        };
        let session = Session::default();
        let request = Request { mode, ask: &copy, session: Some(&session), check: &|| Ok(()) };
        assert_eq!(r.game().run(&request, || Ok(&r.store)).unwrap(), Outcome::CopiedFolders);
        assert!(!session.verified() && !session.checked());
        assert_eq!(r.base(), original);
        assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
        assert_eq!(fs::read(r.root.join("slots/a")).unwrap(), b"on pc");
        assert_eq!(r.store.files.borrow()["prefs/bookmark"], "online");
        let next = if action == Choice::CopyPcFolders {
            assert!(!bookmark.exists());
            assert_eq!(r.store.files.borrow()["slots/a"], "on pc");
            Choice::UseCloud
        } else {
            assert_eq!(fs::read(&bookmark).unwrap(), b"online");
            assert!(!r.store.files.borrow().contains_key("slots/a"));
            Choice::UsePc
        };
        assert_eq!(r.run(Mode::Both, &|_| next).unwrap(), Outcome::Verified);
        r.check("on pc", "on pc");
        assert_eq!(fs::read(bookmark).unwrap(), b"online");
        assert_eq!(r.store.files.borrow()["prefs/bookmark"], "online");
    }
}

#[test]
fn both_pre_conflict_versions_survive_automatic_upload_and_restore_without_the_store() {
    let r = Rig::new();
    r.pc("one");
    r.cloud("two");
    fs::write(r.root.join("slots/debug.log"), "keep").unwrap();
    assert_eq!(r.run(Mode::Both, &|_| Choice::UseCloud).unwrap(), Outcome::Verified);
    r.check("two", "two");
    r.pc("three");
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Verified);
    let base = r.base();
    r.store.offline.set(true);
    for (source, text) in [(Source::BackupPc, "one"), (Source::BackupCloud, "two"), (Source::BeforeRestore, "one")] {
        let restored = r.run(Mode::Restore, &|q| q.versions.iter().find(|v| v.source == source).unwrap().choice.unwrap()).unwrap();
        assert_eq!(restored, Outcome::Restored);
        r.check(text, "three");
        assert_eq!(r.base(), base);
        assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
    }
    assert_eq!(fs::read_to_string(r.root.join("slots/debug.log")).unwrap(), "keep");
}

#[test]
fn force_is_still_conditional_on_confirmation_and_fresh_copies() {
    for mode in [Mode::ForceUpload, Mode::ForceDownload] {
        for change_pc in [true, false] {
            let r = Rig::new();
            r.synced();
            let base = r.base();
            r.cloud("cloud");
            let result = r.run(mode, &|q| {
                assert_eq!(q.mode, mode);
                assert_eq!(q.versions.iter().filter(|v| v.choice.is_some()).count(), 1);
                if change_pc {
                    r.pc("newer")
                } else {
                    r.cloud("newer")
                }
                q.versions.iter().find_map(|v| v.choice).unwrap()
            });
            assert!(result.is_err());
            assert_eq!(r.base(), base);
            r.check(if change_pc { "newer" } else { "start" }, if change_pc { "cloud" } else { "newer" });
            assert_eq!(r.store.uploads.get(), 0);
        }
    }
}

#[test]
fn partial_and_falsely_successful_uploads_leave_the_whole_previous_base_and_a_recovery_copy() {
    for partial in [true, false] {
        let r = Rig::new();
        r.synced();
        let base = r.base();
        r.pc("local");
        fs::create_dir(r.root.join("prefs")).unwrap();
        fs::write(r.root.join("prefs/b"), "settings").unwrap();
        r.store.partial.set(partial);
        r.store.corrupt.set(!partial);
        assert!(r.run(Mode::Both, &|_| unreachable!()).is_err());
        assert_eq!(r.base(), base);
        assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
        let state: State = serde_json::from_slice(&fs::read(r.journal()).unwrap()).unwrap();
        let before = state.interrupted.unwrap();
        assert_eq!(before.pc.len(), 2);
        assert_eq!(before.cloud.len(), 1);
        for f in before.pc.values().chain(before.cloud.values()) {
            let bytes = fs::read(r.journal().parent().unwrap().join(&f.digest)).unwrap();
            assert_eq!(bytes.len() as u64, f.size);
        }
    }
}

#[test]
fn deferring_another_comparison_keeps_the_previous_automatic_backup_recoverable() {
    let r = Rig::new();
    r.synced();
    r.cloud("updated");
    assert_eq!(r.auto(Mode::BeforePlay), Outcome::Verified);
    r.check("updated", "updated");
    let base = r.base();
    r.cloud("other device");
    for local in ["pc", "played offline"] {
        r.pc(local);
        assert_eq!(r.run(Mode::Both, &|_| Choice::Later).unwrap(), Outcome::Deferred);
        assert_eq!(r.base(), base);
    }
    r.store.offline.set(true);
    let restore = |q: Question| {
        let original = |text: &str| q.versions.iter().find(|v| v.source == Source::BackupPc && v.bytes == text.len() as u64).unwrap();
        assert!(original("pc").choice.is_some());
        assert!(original("played offline").choice.is_none());
        original("start").choice.unwrap()
    };
    assert_eq!(r.run(Mode::Restore, &restore).unwrap(), Outcome::Restored);
    assert_eq!(r.base(), base);
    r.check("start", "other device");
}

#[test]
fn a_known_conflict_blocks_launch_if_the_pc_backup_fails_before_the_prompt() {
    let r = Rig::new();
    r.synced();
    let base = r.base();
    r.pc("local");
    r.cloud("remote");
    let (digest, _) = vault::hash("local".as_bytes(), std::io::sink()).unwrap();
    // An obstruction in place of a new private blob simulates a failed write
    // without relying on permissions, the OS or a full disk.
    fs::create_dir(r.journal().parent().unwrap().join(digest)).unwrap();
    let session = Session::default();
    let request = Request { mode: Mode::BeforePlay, session: Some(&session), ask: &|_| unreachable!(), check: &|| Ok(()) };
    let error = r.game().run(&request, || Ok(&r.store)).unwrap_err();
    assert!(error.is::<Blocked>());
    assert!(!session.checked());
    assert_eq!(r.base(), base);
    r.check("local", "remote");
}

#[test]
fn a_damaged_copy_or_a_failed_journal_write_stops_before_replacing_either_side() {
    for damage in [true, false] {
        let r = Rig::new();
        r.pc("pc");
        r.cloud("cloud");
        let result = r.run(Mode::Both, &|_| {
            let path = r.journal();
            if damage {
                let state: State = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                fs::write(path.parent().unwrap().join(&state.interrupted.unwrap().pc["slots/a"].digest), "bad").unwrap();
            } else {
                fs::remove_file(&path).unwrap();
                fs::create_dir(path).unwrap();
            }
            Choice::UseCloud
        });
        assert!(result.is_err());
        r.check("pc", "cloud");
    }
}

#[test]
fn a_failed_second_file_rolls_back_the_first_and_the_interrupted_pair_stays_available() {
    let r = Rig::new();
    r.synced();
    let base = r.base();
    r.cloud("changed");
    r.store.files.borrow_mut().insert("slots/z.log/b".into(), "new".into());
    fs::write(r.root.join("slots/z.log"), "excluded file blocks directory").unwrap();
    assert!(r.run(Mode::Both, &|_| Choice::UseCloud).is_err());
    r.check("start", "changed");
    check_launch(&r.paths, "gog", "42", false, None).unwrap();
    assert_eq!(r.base(), base);
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
}

#[test]
fn a_save_can_change_between_file_and_directory_without_removing_unselected_files() {
    let r = Rig::new();
    r.synced();
    let slot = r.root.join("slots/a");
    let nested = slot.join("level/save");
    r.store.files.borrow_mut().clear();
    r.store.files.borrow_mut().insert("slots/a/level/save".into(), "nested".into());
    assert_eq!(r.run(Mode::Both, &|_| Choice::UseCloud).unwrap(), Outcome::Verified);
    assert_eq!(fs::read(&nested).unwrap(), b"nested");
    r.store.files.borrow_mut().clear();
    r.cloud("a file again");
    let log = slot.join("player.log");
    fs::write(&log, "leave me alone").unwrap();
    assert!(r.run(Mode::Both, &|_| Choice::UseCloud).is_err());
    assert_eq!(fs::read(&log).unwrap(), b"leave me alone");
    assert_eq!(fs::read(&nested).unwrap(), b"nested");
    fs::remove_file(log).unwrap();
    assert_eq!(r.run(Mode::Both, &|_| Choice::UseCloud).unwrap(), Outcome::Verified);
    r.check("a file again", "a file again");
    assert_eq!(
        r.run(Mode::Restore, &|q| q.versions.iter().find(|v| v.source == Source::BackupPc).unwrap().choice.unwrap()).unwrap(),
        Outcome::Restored
    );
    assert_eq!(fs::read(nested).unwrap(), b"nested");
}

#[test]
fn stopping_between_creating_a_directory_and_publishing_its_first_slot_preserves_the_original_file() {
    for crash in [false, true] {
        let r = Rig::new();
        r.synced();
        let base = r.base();
        let root = r.root.join("slots");
        let slot = root.join("a");
        let nested = slot.join("level");
        *r.store.files.borrow_mut() = [("slots/A/level/save".into(), "remote".into())].into();
        let staged = RefCell::new(None);
        let stop = || {
            if nested.is_dir() {
                let temp = [root.as_path(), slot.as_path(), nested.as_path()]
                    .into_iter()
                    .flat_map(|d| fs::read_dir(d).unwrap().flatten())
                    .find(|e| e.file_name().to_string_lossy().starts_with(".heronite-save-"))
                    .unwrap();
                *staged.borrow_mut() = Some(temp.path());
                assert!(!crash, "simulated termination before rename");
                bail!("cancelled");
            }
            Ok(())
        };
        let req = Request { session: None, mode: Mode::Both, check: &stop, ask: &|_| Choice::UseCloud };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r.game().run(&req, || Ok(&r.store))));
        let temp = staged.into_inner().expect("interrupted after staging");
        if crash {
            assert!(result.is_err());
            // A process kill skips NamedTempFile's destructor.
            fs::write(&temp, "unpublished").unwrap();
            assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
            let restore = || r.run(Mode::Restore, &|q| q.versions.iter().find(|v| v.source == Source::BackupPc).unwrap().choice.unwrap());
            let log = nested.join("keep.log");
            fs::write(&log, "unrelated").unwrap();
            assert!(restore().is_err());
            assert_eq!(fs::read(&log).unwrap(), b"unrelated");
            assert_eq!(r.base(), base);
            fs::remove_file(log).unwrap();
            assert_eq!(restore().unwrap(), Outcome::Restored);
            assert_eq!(fs::read(&temp).unwrap(), b"unpublished");
        } else {
            assert!(result.unwrap().is_err());
        }
        assert_eq!(fs::read(&slot).unwrap(), b"start");
        assert_eq!(r.base(), base);
        assert_eq!(r.store.uploads.get(), 0);
        check_launch(&r.paths, "gog", "42", false, None).unwrap();
    }
}

#[test]
fn case_only_changes_do_not_lose_slots_on_windows_or_wine() {
    let r = Rig::new();
    let slot = r.root.join("slots").join("Slot");
    fs::create_dir(&slot).unwrap();
    fs::write(slot.join("Save.dat"), "before").unwrap();
    fs::write(slot.join("debug.log"), "excluded").unwrap();
    r.store.files.borrow_mut().insert("slots/slot/save.dat".into(), "before".into());
    assert_eq!(r.auto(Mode::Both), Outcome::Verified);
    r.store.files.borrow_mut().insert("slots/slot/save.dat".into(), "after".into());
    r.store.files.borrow_mut().insert("slots/slot/nested/new.dat".into(), "new".into());
    assert_eq!(r.auto(Mode::BeforePlay), Outcome::Verified);
    assert_eq!(fs::read(slot.join("Save.dat")).unwrap(), b"after");
    assert_eq!(fs::read(slot.join("nested").join("new.dat")).unwrap(), b"new");
    assert_eq!(fs::read(slot.join("debug.log")).unwrap(), b"excluded");
    assert_eq!(fs::read_dir(r.root.join("slots")).unwrap().count(), 1);
    fs::write(slot.join("Save.dat"), "played").unwrap();
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Verified);
    assert_eq!(r.store.files.borrow()["slots/slot/save.dat"], "played");
    assert_eq!(r.store.files.borrow().len(), 2);
}

#[test]
fn a_first_download_uses_the_games_existing_directory_even_when_it_contains_only_excluded_files() {
    let r = Rig::new();
    let slot = r.root.join("slots/Slot");
    fs::create_dir(&slot).unwrap();
    fs::write(slot.join("debug.log"), "excluded").unwrap();
    r.store.files.borrow_mut().insert("slots/slot/new.dat".into(), "cloud".into());
    assert_eq!(r.auto(Mode::BeforePlay), Outcome::Verified);
    assert_eq!(fs::read(slot.join("new.dat")).unwrap(), b"cloud");
    assert_eq!(fs::read(slot.join("debug.log")).unwrap(), b"excluded");
    assert_eq!(fs::read_dir(r.root.join("slots")).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn ambiguous_empty_directories_in_a_prefix_do_not_accept_a_download() {
    let r = Rig::new();
    let parent = r.root.join("slots");
    fs::create_dir(parent.join("Slot")).unwrap();
    if parent.join("slot").exists() {
        return; // The filesystem already treats the two spellings as one.
    }
    fs::create_dir(parent.join("slot")).unwrap();
    r.store.files.borrow_mut().insert("slots/slot/save.dat".into(), "cloud".into());
    assert!(r.run(Mode::BeforePlay, &|_| unreachable!()).is_err());
    assert!(!parent.join("Slot/save.dat").exists());
    assert!(!parent.join("slot/save.dat").exists());
    assert!(r.base().is_null());
}

#[test]
fn invalid_remote_names_collisions_excluded_files_and_link_escapes_fail_closed() {
    for path in ["../u", "x/../../u", "/root", "x\\..\\u", "C:/save", "a:b", "nul.txt", "COM1", "foo.", "a//b", "a.log", "A"] {
        let r = Rig::new();
        r.synced();
        let base = r.base();
        r.store.files.borrow_mut().insert(format!("slots/{path}"), "no".into());
        assert!(r.run(Mode::Both, &|_| unreachable!()).is_err(), "{path}");
        assert_eq!(r.base(), base);
        r.check("start", "start");
    }
    #[cfg(unix)]
    {
        let r = Rig::new();
        std::os::unix::fs::symlink(r.root.parent().unwrap(), r.root.join("slots/escape")).unwrap();
        assert!(r.run(Mode::Both, &|_| unreachable!()).is_err());
    }
}

#[test]
fn simultaneous_game_and_sync_operations_cannot_interleave() {
    let r = Rig::new();
    let lock = game_lock(&r.paths, "gog", "42").unwrap();
    assert!(game_lock(&r.paths, "gog", "42").is_err());
    drop(lock);
    assert!(game_lock(&r.paths, "gog", "42").is_ok());
    r.pc("pc");
    r.cloud("cloud");
    assert_eq!(
        r.run(Mode::Both, &|_| {
            assert!(r.run(Mode::Both, &|_| unreachable!()).is_err());
            Choice::Later
        })
        .unwrap(),
        Outcome::Deferred
    );
}

#[test]
fn a_new_folder_keeps_the_same_journal_and_disappearing_copies_do_not_erase_the_base() {
    let r = Rig::new();
    r.cloud("only remote");
    fs::remove_dir(r.root.join("slots")).unwrap();
    assert_eq!(r.auto(Mode::BeforePlay), Outcome::Verified);
    let base = r.base();
    r.pc("after first play");
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Verified);
    assert_ne!(r.base(), base);
    let base = r.base();
    fs::remove_dir_all(r.root.join("slots")).unwrap();
    r.store.files.borrow_mut().clear();
    assert_eq!(
        r.run(Mode::Both, &|q| {
            assert!(q.versions.iter().all(|v| v.choice.is_none()));
            Choice::Later
        })
        .unwrap(),
        Outcome::Deferred
    );
    assert_eq!(r.base(), base);
    assert_eq!(
        r.run(Mode::Restore, &|q| q.versions.iter().find(|v| v.source == Source::LastSync).unwrap().choice.unwrap()).unwrap(),
        Outcome::Restored
    );
    assert_eq!(fs::read_to_string(r.root.join("slots/a")).unwrap(), "after first play");
    assert!(r.store.files.borrow().is_empty());
}

#[test]
fn a_session_cannot_upload_after_offline_play_or_to_a_different_account_or_prefix() {
    let r = Rig::new();
    let saves = crate::plan::CloudSaves::new("gog", "");
    let run = |game: Game<'_>, session: &Session, mode| {
        game.run(&Request { mode, session: Some(session), ask: &|_| Choice::PlayOffline, check: &|| Ok(()) }, || Ok(&r.store))
    };
    r.pc("start");
    assert!(run(r.game(), &saves.session, Mode::AfterPlay).is_err());
    assert_eq!(run(r.game(), &saves.session, Mode::BeforePlay).unwrap(), Outcome::Skipped);
    let adopted: crate::plan::CloudSaves = serde_json::from_slice(&serde_json::to_vec(&saves).unwrap()).unwrap();
    drop(saves); // The previous process has released its folder locks.
    assert!(adopted.session.resume(&r.paths, "gog", "other-title").is_err());
    adopted.session.resume(&r.paths, "gog", "42").unwrap();
    assert!(adopted.session.checked());
    let overlapping = Game { app: "another", ..r.game() };
    assert!(overlapping
        .run(&Request { mode: Mode::Both, session: None, ask: &|_| unreachable!(), check: &|| Ok(()) }, || Ok(&r.store))
        .is_err());
    r.pc("after");
    for game in [Game { account: "second", ..r.game() }, Game { scope: "new-prefix", ..r.game() }] {
        assert!(run(game, &adopted.session, Mode::AfterPlay).is_err());
    }
    assert_eq!(r.store.uploads.get(), 0);
    assert_eq!(run(r.game(), &adopted.session, Mode::AfterPlay).unwrap(), Outcome::Verified);
    r.check("after", "after");
    drop(adopted);
    let new_session = Session::default();
    r.pc("mine");
    r.cloud("theirs");
    assert_eq!(run(r.game(), &new_session, Mode::BeforePlay).unwrap(), Outcome::PlayOffline);
    assert!(!new_session.verified());
    assert!(run(r.game(), &new_session, Mode::AfterPlay).is_err());
    r.check("mine", "theirs");
}

#[test]
fn cancellation_after_the_question_cannot_start_a_write_and_the_originals_survive_a_retry() {
    let r = Rig::new();
    r.synced();
    let base = r.base();
    r.pc("mine");
    r.cloud("theirs");
    let cancelled = Cell::new(false);
    let request = Request {
        mode: Mode::Both,
        session: None,
        ask: &|_| {
            cancelled.set(true);
            Choice::UsePc
        },
        check: &|| {
            ensure!(!cancelled.get(), "cancelled");
            Ok(())
        },
    };
    assert!(r.game().run(&request, || Ok(&r.store)).is_err());
    assert_eq!(r.base(), base);
    r.check("mine", "theirs");
    r.pc("later");
    assert_eq!(r.run(Mode::Both, &|_| Choice::UseCloud).unwrap(), Outcome::Verified);
    r.check("theirs", "theirs");
    assert_eq!(
        r.run(Mode::Restore, &|q| q
            .versions
            .iter()
            .find_map(|v| (v.source == Source::BackupPc && v.bytes == 4).then_some(v.choice).flatten())
            .unwrap())
            .unwrap(),
        Outcome::Restored
    );
    r.check("mine", "theirs");
}

#[test]
fn crashed_staging_files_and_non_save_files_are_never_uploaded() {
    let r = Rig::new();
    r.pc("player");
    let temp = r.root.join("slots/.heronite-save-abc123.tmp");
    fs::write(&temp, "partial").unwrap();
    fs::write(r.root.join("slots/debug.log"), "unrelated").unwrap();
    assert_eq!(r.auto(Mode::Both), Outcome::Verified);
    assert_eq!(r.store.files.borrow().len(), 1);
    assert_eq!(fs::read_to_string(temp).unwrap(), "partial");
    assert_eq!(fs::read_to_string(r.root.join("slots/debug.log")).unwrap(), "unrelated");
}

#[cfg(unix)]
#[test]
fn selected_root_symlink_and_redirected_parent_while_deciding_are_rejected() {
    use std::os::unix::fs::symlink;
    let r = Rig::new();
    let outside = r._dir.path().join("other");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("a"), "elsewhere").unwrap();
    fs::remove_dir(r.root.join("slots")).unwrap();
    symlink(&outside, r.root.join("slots")).unwrap();
    assert!(r.run(Mode::Both, &|_| unreachable!()).is_err());
    assert!(r.store.files.borrow().is_empty());
    fs::remove_file(r.root.join("slots")).unwrap();
    fs::create_dir(r.root.join("slots")).unwrap();
    r.pc("pc");
    r.cloud("cloud");
    let result = r.run(Mode::Both, &|_| {
        fs::rename(r.root.join("slots"), r.root.join("original")).unwrap();
        symlink(&outside, r.root.join("slots")).unwrap();
        Choice::UseCloud
    });
    assert!(result.is_err());
    assert_eq!(fs::read_to_string(outside.join("a")).unwrap(), "elsewhere");
    assert_eq!(fs::read_to_string(r.root.join("original/a")).unwrap(), "pc");
}

fn cancel_armed_restore(r: &Rig, source: Source) {
    let armed = Cell::new(false);
    let pick = |q: Question| {
        armed.set(true);
        q.versions.iter().find(|v| v.source == source).unwrap().choice.unwrap()
    };
    let revalidated = Cell::new(false);
    let check = || {
        // Permit revalidation after answering. Stop at the first local write,
        // after the new operation has already reached the recovery journal.
        ensure!(!armed.get() || !revalidated.replace(true), "cancelled");
        Ok(())
    };
    let request = Request { mode: Mode::Restore, session: None, ask: &pick, check: &check };
    let err = r.game().run::<&Store>(&request, || unreachable!()).unwrap_err();
    assert!(revalidated.get() && err.is::<Blocked>());
}

#[test]
fn cancelling_undo_does_not_discard_the_only_copy_of_unsynced_progress() {
    let r = Rig::new();
    r.synced();
    let base = r.base();
    r.pc("unsynced");
    r.store.offline.set(true);
    let pick = |source| r.run(Mode::Restore, &|q| q.versions.iter().find(|v| v.source == source).unwrap().choice.unwrap()).unwrap();
    assert_eq!(pick(Source::LastSync), Outcome::Restored);
    cancel_armed_restore(&r, Source::BeforeRestore);
    r.check("start", "start");
    assert_eq!(pick(Source::BeforeRestore), Outcome::Restored);
    r.check("unsynced", "start");
    assert_eq!(r.base(), base);
}

#[test]
fn reverting_an_interrupted_download_removes_only_the_newly_installed_location() {
    let r = Rig::new();
    r.synced();
    let base = r.base();
    let added = r.root.join("prefs/b");
    r.cloud("new slot");
    r.store.files.borrow_mut().insert("prefs/b".into(), "new prefs".into());
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        r.game().run(
            &Request {
                mode: Mode::BeforePlay,
                session: None,
                ask: &|_| unreachable!(),
                check: &|| {
                    assert!(!added.exists(), "simulated termination before updating the slot");
                    Ok(())
                },
            },
            || Ok(&r.store),
        )
    }));
    assert!(interrupted.is_err());
    assert_eq!(fs::read(&added).unwrap(), b"new prefs");
    r.check("start", "new slot");
    r.store.offline.set(true);
    fs::write(&added, "another client").unwrap();
    assert_eq!(
        r.run(Mode::Restore, &|q| {
            assert!(!q.versions.iter().any(|v| v.source == Source::BeforeInterruption));
            Choice::Later
        })
        .unwrap(),
        Outcome::Deferred
    );
    assert_eq!(fs::read(&added).unwrap(), b"another client");
    fs::write(&added, "new prefs").unwrap();
    let excluded = r.root.join("prefs/debug.log");
    fs::write(&excluded, "excluded").unwrap();
    cancel_armed_restore(&r, Source::BeforeInterruption);
    assert_eq!(fs::read(&added).unwrap(), b"new prefs");
    assert_eq!(
        r.run(Mode::Restore, &|q| q.versions.iter().find(|v| v.source == Source::BeforeInterruption).unwrap().choice.unwrap()).unwrap(),
        Outcome::Restored
    );
    r.check("start", "new slot");
    assert!(!added.exists());
    assert_eq!(fs::read(excluded).unwrap(), b"excluded");
    assert_eq!(r.base(), base);
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
    assert_eq!(r.store.uploads.get(), 0);
}

#[test]
fn a_crash_between_local_files_blocks_sync_until_the_pc_copy_is_restored() {
    let r = Rig::new();
    let second = r.root.join("slots/b");
    r.pc("old a");
    r.cloud("old a");
    fs::write(&second, "old b").unwrap();
    r.store.files.borrow_mut().insert("slots/b".into(), "old b".into());
    assert_eq!(r.auto(Mode::Both), Outcome::Verified);
    let base = r.base();
    r.cloud("new a");
    r.store.files.borrow_mut().insert("slots/b".into(), "new b".into());
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        r.game().run(
            &Request {
                mode: Mode::BeforePlay,
                session: None,
                ask: &|_| unreachable!(),
                check: &|| {
                    if fs::read(r.root.join("slots/a"))? == b"new a" {
                        panic!("simulated termination before installing b");
                    }
                    Ok(())
                },
            },
            || Ok(&r.store),
        )
    }));
    assert!(interrupted.is_err());
    r.check("new a", "new a");
    assert_eq!(fs::read(&second).unwrap(), b"old b");
    assert_eq!(r.base(), base);
    cancel_armed_restore(&r, Source::BackupPc);
    r.check("new a", "new a");
    assert_eq!(fs::read(&second).unwrap(), b"old b");
    for automatic in [true, false] {
        assert!(check_launch(&r.paths, "gog", "42", automatic, None).unwrap_err().is::<Blocked>());
        let overlap = [("slots".into(), r.root.join("slots/child"))].into();
        let other_user = LocalScope::resolve(&r.paths, Some("another-account"), &overlap).unwrap();
        assert!(check_launch(&r.paths, "gog", "42", automatic, Some(&other_user)).unwrap_err().is::<Blocked>());
        let other = [("slots".into(), r.root.join("unrelated-prefix"))].into();
        let other_scope = LocalScope::resolve(&r.paths, Some("player"), &other).unwrap();
        check_launch(&r.paths, "gog", "42", automatic, Some(&other_scope)).unwrap();
    }
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
    for mode in [Mode::BeforePlay, Mode::Both, Mode::ForceUpload] {
        let err = r.run(mode, &|_| panic!("cannot offer a partial upload")).unwrap_err();
        assert!(err.is::<Blocked>());
    }
    let other = Game { runner: "legendary", app: "other", ..r.game() };
    let folders = LocalScope::resolve(&r.paths, Some("player"), &other.folders).unwrap();
    assert!(check_launch(&r.paths, "legendary", "other", false, Some(&folders)).unwrap_err().is::<Blocked>());
    for game in [other, Game { account: "another", ..r.game() }, Game { scope: "different-filters", ..r.game() }] {
        let request = Request { mode: Mode::BeforePlay, session: None, ask: &|_| unreachable!(), check: &|| Ok(()) };
        let err = game.run::<&Store>(&request, || panic!("cannot use a torn save under a new identity")).unwrap_err();
        assert!(err.is::<Blocked>());
    }
    assert_eq!(r.store.uploads.get(), 0);
    r.store.offline.set(true);
    assert_eq!(
        r.run(Mode::Restore, &|q| q.versions.iter().find(|v| v.source == Source::BackupPc).unwrap().choice.unwrap()).unwrap(),
        Outcome::Restored
    );
    r.check("old a", "new a");
    check_launch(&r.paths, "gog", "42", false, None).unwrap();
    check_launch(&r.paths, "legendary", "other", false, Some(&folders)).unwrap();
    assert_eq!(fs::read(&second).unwrap(), b"old b");
    assert_eq!(r.base(), base);
}

#[test]
fn restore_never_deletes_an_entire_location_missing_from_the_protected_copy() {
    let r = Rig::new();
    r.synced();
    r.pc("new local");
    fs::create_dir(r.root.join("prefs")).unwrap();
    let prefs = r.root.join("prefs/new");
    fs::write(&prefs, "more").unwrap();
    assert_eq!(r.run(Mode::Restore, &|q| q.versions.iter().find_map(|v| v.choice).unwrap()).unwrap(), Outcome::Restored);
    r.check("start", "start");
    assert_eq!(fs::read(&prefs).unwrap(), b"more");
    assert_eq!(
        r.run(Mode::Restore, &|q| q.versions.iter().find(|v| v.source == Source::BeforeRestore).unwrap().choice.unwrap()).unwrap(),
        Outcome::Restored
    );
    r.check("new local", "start");
    assert_eq!(fs::read(&prefs).unwrap(), b"more");
}

#[test]
fn a_failed_cross_game_guard_leaves_both_journals_and_the_pc_untouched() {
    let r = Rig::new();
    r.synced();
    let primary = r.journal();
    let vault = primary.parent().unwrap();
    let recovery = vault.join("recovery.json");
    let original = fs::read(&primary).unwrap();
    let marker = vault.with_added_extension("installing");
    fs::create_dir(&marker).unwrap();
    r.cloud("next");
    assert!(r.run(Mode::BeforePlay, &|_| unreachable!()).unwrap_err().is::<Blocked>());
    assert_eq!(fs::read(primary).unwrap(), original);
    assert_eq!(fs::read(recovery).unwrap(), original);
    r.check("start", "next");
    fs::remove_dir(&marker).unwrap();
    // A crash after publishing the marker alone cannot block another title.
    fs::write(&marker, []).unwrap();
    let scope = LocalScope::resolve(&r.paths, Some("player"), &r.game().folders).unwrap();
    check_launch(&r.paths, "legendary", "other", true, Some(&scope)).unwrap();
    assert_eq!(r.auto(Mode::BeforePlay), Outcome::Verified);
    assert!(!marker.exists());
    r.check("next", "next");
}

#[test]
fn a_damaged_but_parseable_journal_cannot_authorize_an_upload() {
    let r = Rig::new();
    r.synced();
    r.pc("local");
    let path = r.journal();
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["confirmed"]["files"]["slots/a"]["modified"] = 42.into();
    fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
    assert!(r.run(Mode::BeforePlay, &|_| unreachable!()).unwrap_err().is::<Blocked>());
    assert!(r.run(Mode::AfterPlay, &|_| unreachable!()).unwrap_err().is::<Blocked>());
    assert_eq!(r.run(Mode::Both, &|_| Choice::Later).unwrap(), Outcome::Deferred);
    assert_eq!(r.store.uploads.get(), 0);
    r.check("local", "start");
}

#[test]
fn losing_both_indices_never_turns_protected_files_into_a_first_upload() {
    let r = Rig::new();
    r.synced();
    let path = r.journal();
    let vault = path.parent().unwrap();
    let original = vault.join(r.base()["files"]["slots/a"]["digest"].as_str().unwrap());
    fs::remove_file(&path).unwrap();
    fs::remove_file(vault.join("recovery.json")).unwrap();
    r.store.files.borrow_mut().clear();
    r.pc("unconfirmed");
    for mode in [Mode::Both, Mode::BeforePlay, Mode::AfterPlay, Mode::ForceUpload, Mode::Restore] {
        assert!(r.run(mode, &|_| unreachable!()).unwrap_err().is::<Blocked>());
    }
    assert_eq!(fs::read(original).unwrap(), b"start");
    assert_eq!(fs::read(r.root.join("slots/a")).unwrap(), b"unconfirmed");
    assert!(r.store.files.borrow().is_empty());
}

#[test]
fn lost_or_damaged_primary_index_still_allows_an_offline_restore_but_no_automatic_write() {
    for damaged in [true, false] {
        let r = Rig::new();
        r.pc("original pc");
        r.cloud("remote");
        assert_eq!(r.run(Mode::Both, &|_| Choice::UseCloud).unwrap(), Outcome::Verified);
        let path = r.journal();
        if damaged {
            fs::write(&path, "{").unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        r.pc("after playing");
        assert!(r.run(Mode::BeforePlay, &|_| unreachable!()).unwrap_err().is::<Blocked>());
        r.store.offline.set(true);
        let restore = |source| r.run(Mode::Restore, &|q| q.versions.iter().find(|v| v.source == source).unwrap().choice.unwrap()).unwrap();
        assert_eq!(restore(Source::BackupPc), Outcome::Restored);
        r.check("original pc", "remote");
        assert_eq!(restore(Source::BeforeRestore), Outcome::Restored);
        r.check("after playing", "remote");
        r.store.offline.set(false);
        assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
        assert_eq!(r.run(Mode::Both, &|_| Choice::Later).unwrap(), Outcome::Deferred);
        assert_eq!(r.store.uploads.get(), 0);
    }
}

#[test]
fn overlapping_save_folders_are_exclusive_but_sibling_games_can_sync() {
    let r = Rig::new();
    let open = |name: &str| {
        let root = if name.is_empty() { r.root.clone() } else { r.root.join(name) };
        let roots = [("saves".into(), root)].into();
        Vault::open(&r.paths, &fingerprint(&name).unwrap(), &LocalScope::new(None, &roots).unwrap())
    };
    let _first = open("slots").unwrap();
    assert!(open("slots").is_err());
    assert!(open("slots/part").is_err());
    assert!(open("").is_err());
    assert!(open("sibling").is_ok());
}

#[test]
fn older_sessions_without_a_verified_preflight_cannot_upload_on_adoption() {
    let legacy = r#"{"runner":"gog","path":""}"#;
    let saves: crate::plan::CloudSaves = serde_json::from_str(legacy).unwrap();
    assert!(!saves.session.verified());
    let r = Rig::new();
    r.pc("local");
    let after = Request { mode: Mode::AfterPlay, session: Some(&saves.session), ask: &|_| unreachable!(), check: &|| Ok(()) };
    assert!(r.game().run(&after, || Ok(&r.store)).is_err());
    assert_eq!(r.store.uploads.get(), 0);
}

#[test]
fn changing_the_active_profile_while_choosing_cannot_replace_either_copy() {
    let r = Rig::new();
    r.synced();
    let base = r.base();
    r.pc("local");
    r.cloud("remote");
    for mode in [Mode::ForceUpload, Mode::ForceDownload, Mode::Restore, Mode::BeforePlay] {
        let current = Cell::new(true);
        let game = Game { locations_current: &|| current.get(), ..r.game() };
        let ask = |q: Question| {
            current.set(false);
            match mode {
                Mode::ForceUpload => Choice::UsePc,
                Mode::ForceDownload => Choice::UseCloud,
                Mode::Restore => q.versions.iter().find(|v| v.source == Source::BackupCloud).unwrap().choice.unwrap(),
                Mode::BeforePlay => Choice::PlayOffline,
                _ => unreachable!(),
            }
        };
        let request = Request { session: None, mode, ask: &ask, check: &|| Ok(()) };
        assert!(game.run(&request, || Ok(&r.store)).is_err());
        assert!(!current.get(), "the comparison must open before the simulated profile switch");
        r.check("local", "remote");
        assert_eq!(r.store.uploads.get(), 0);
        assert_eq!(r.base(), base);
        assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
    }
}

#[test]
fn an_edit_while_deciding_requires_a_new_comparison_not_recovery_of_a_torn_download() {
    let r = Rig::new();
    r.synced();
    r.pc("local");
    r.cloud("cloud");
    let base = r.base();
    assert!(r
        .run(Mode::BeforePlay, &|_| {
            r.pc("later progress");
            Choice::UseCloud
        })
        .is_err());
    r.check("later progress", "cloud");
    assert_eq!(r.base(), base);
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Deferred);
    assert_eq!(
        r.run(Mode::BeforePlay, &|q| {
            assert_eq!(q.versions[0].bytes, 14);
            Choice::UseCloud
        })
        .unwrap(),
        Outcome::Verified
    );
    r.pc("after the game");
    assert_eq!(r.auto(Mode::AfterPlay), Outcome::Verified);
    for text in ["local", "later progress"] {
        assert_eq!(
            r.run(Mode::Restore, &|q| q
                .versions
                .iter()
                .find(|v| v.source == Source::BackupPc && v.bytes == text.len() as u64)
                .and_then(|v| v.choice)
                .unwrap())
                .unwrap(),
            Outcome::Restored
        );
        r.check(text, "after the game");
    }
}

#[test]
fn no_progress_is_not_a_successful_transfer_or_permission_to_clear_a_pending_conflict() {
    let r = Rig::new();
    for mode in [Mode::Both, Mode::BeforePlay, Mode::AfterPlay, Mode::ForceDownload, Mode::ForceUpload] {
        assert_eq!(r.auto(mode), Outcome::Skipped);
    }
    r.pc("new pc");
    r.cloud("new cloud");
    assert_eq!(r.run(Mode::Both, &|_| Choice::Later).unwrap(), Outcome::Deferred);
    fs::remove_file(r.root.join("slots/a")).unwrap();
    r.store.files.borrow_mut().clear();
    assert_eq!(
        r.run(Mode::Both, &|q| {
            assert!(q.versions.iter().all(|v| v.choice.is_none()));
            Choice::Later
        })
        .unwrap(),
        Outcome::Deferred
    );
    assert_eq!(
        r.run(Mode::Restore, &|q| q.versions.iter().find(|v| v.source == Source::BackupCloud).unwrap().choice.unwrap()).unwrap(),
        Outcome::Restored
    );
    assert_eq!(fs::read(r.root.join("slots/a")).unwrap(), b"new cloud");
    assert!(r.store.files.borrow().is_empty());
}

#[test]
fn verified_store_content_can_repair_a_lost_backup_without_trusting_a_damaged_file() {
    let r = Rig::new();
    r.synced();
    let digest = r.base()["files"]["slots/a"]["digest"].as_str().unwrap().to_owned();
    let copy = r.journal().parent().unwrap().join(digest);
    for damaged in [false, true] {
        if damaged {
            fs::write(&copy, "wrong").unwrap();
        } else {
            fs::remove_file(&copy).unwrap();
        }
        assert_eq!(r.auto(Mode::Both), Outcome::Verified);
        assert_eq!(fs::read(&copy).unwrap(), b"start");
        assert_eq!(r.store.uploads.get(), 0);
    }
}

#[test]
fn another_title_cannot_replace_a_live_games_saves_even_via_a_nested_folder() {
    let r = Rig::new();
    r.synced();
    let session = Session::default();
    let launch =
        |mode| r.game().run(&Request { session: Some(&session), mode, ask: &|_| unreachable!(), check: &|| Ok(()) }, || Ok(&r.store));
    assert_eq!(launch(Mode::BeforePlay).unwrap(), Outcome::Verified);
    let snapshot = session.clone();
    let other = Game { app: "another", folders: [("slots".into(), r.root.join("slots/nested"))].into(), ..r.game() };
    let manual = || other.run(&Request { session: None, mode: Mode::Both, ask: &|_| unreachable!(), check: &|| Ok(()) }, || Ok(&r.store));
    assert!(manual().unwrap_err().is::<Blocked>());
    assert!(!r.root.join("slots/nested").exists());
    r.pc("finished");
    assert_eq!(launch(Mode::AfterPlay).unwrap(), Outcome::Verified);
    // Mod cleanup can outlive the upload, but never the launcher's exit event.
    assert!(manual().unwrap_err().is::<Blocked>());
    session.release();
    // A clone kept for diagnostics or a running-session checkpoint holds no live locks.
    assert!(snapshot.verified());
    assert_eq!(manual().unwrap(), Outcome::Verified);
    assert_eq!(fs::read(r.root.join("slots/nested/a")).unwrap(), b"finished");
}
