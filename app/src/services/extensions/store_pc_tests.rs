use std::sync::Arc;

use heronite_data::library::Library;
use heronite_epic::queue::ElementKind;
use zip::write::SimpleFileOptions;

use super::*;
use crate::services::extensions::library_host::AppLibraryHost;

struct Rig {
    dir: tempfile::TempDir,
    host: AppLibraryHost,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let (tx, _rx) = futures::channel::mpsc::unbounded();
        let host = AppLibraryHost::new(paths, tx);
        let rig = Self { dir, host };
        rig.sync();
        rig
    }

    fn sync(&self) {
        self.reload();
        let game = serde_json::from_value(json!({
            "storeGameId":"one","title":"Sample",
            "installPlan":{"kind":"pc-download","platforms":["windows","linux"]}
        }))
        .unwrap();
        self.host.write_store_games("sample-library", "sample", vec![game]).unwrap();
    }

    fn reload(&self) {
        self.host.set_library(Arc::new(Library::load(&self.host.paths).unwrap()));
    }

    fn game(&self) -> Arc<CollectionGame> {
        self.reload();
        self.host.game(&format!("sideload_{}", ext_store_app_name("sample", "one"))).unwrap()
    }

    fn job(&self) -> DmElement {
        DmElement::new(ElementKind::Install, pc_queue_element(&self.game(), self.dir.path(), "windows").unwrap())
    }

    fn zip(&self, el: &DmElement, files: &[&str], cancel: &Cancel) -> Result<(), String> {
        let path = self.dir.path().join("package.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for name in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"MZgame").unwrap();
        }
        drop(zip.finish().unwrap());
        finish(&self.host.paths, el, &path, store_pc::Package { format: "zip".into(), executable: None }, cancel)
    }
}

#[test]
fn pc_install_survives_sync_and_unlink_leaves_the_game_on_disk() {
    let r = Rig::new();
    let job = r.job();
    let name = &job.params.app_name;
    let paths = &r.host.paths;
    r.zip(&job, &["bin/play.exe", "unins000.exe"], &Cancel::default()).unwrap();
    let root = pc_install_root(paths, name).unwrap();
    let file = root.join("bin").join("play.exe");
    assert!(r.game().installed);
    r.sync();
    assert!(r.game().installed);
    assert_eq!(read_meta(paths, name).unwrap().remapped_executable.as_deref(), file.to_str());
    assert!(pc_queue_element(&r.game(), r.dir.path(), "windows").is_none());
    assert_eq!(r.host.delete_owned_games("sample-library", std::slice::from_ref(name)).unwrap(), 0);
    let entry = serde_json::from_value(json!({"storeGameId":"one","title":"Replacement"})).unwrap();
    assert!(r.host.write_store_games("other-library", "sample", vec![entry]).is_err());
    assert!(r.game().installed);
    fs::write(root.join(MARKER), "different").unwrap();
    assert!(pc_install_root(paths, name).is_none());
    pc_clear(paths, name).unwrap();
    r.sync();
    assert!(!r.game().installed && !pc_has_record(&r.game()));
    assert!(file.is_file());
}

#[test]
fn pc_choice_only_accepts_an_extracted_game() {
    let r = Rig::new();
    let job = r.job();
    let paths = &r.host.paths;
    let name = &job.params.app_name;
    r.zip(&job, &["a.exe", "b.exe", "setup.exe"], &Cancel::default()).unwrap();
    r.sync();
    assert!(pc_staged(paths, &job) && pc_pending(&r.game()).is_some());
    for path in ["../escape.exe", "setup.exe", "missing.exe"] {
        assert!(pc_select(paths, name, Path::new(path)).is_err());
    }
    assert!(!r.game().installed);
    pc_select(paths, name, Path::new("b.exe")).unwrap();
    assert!(r.game().installed && !pc_staged(paths, &job));
}

#[test]
fn pc_setup_waits_for_explicit_selection_and_never_owns_external_files() {
    let r = Rig::new();
    let job = r.job();
    let paths = &r.host.paths;
    let name = &job.params.app_name;
    let file = r.dir.path().join("program.exe");
    fs::write(&file, b"MZbinary").unwrap();
    finish(paths, &job, &file, store_pc::Package { format: "installer".into(), executable: None }, &Cancel::default()).unwrap();
    let (root, _, installer) = pc_pending(&r.game()).unwrap();
    assert!(installer && !r.game().installed);
    assert!(pc_link(paths, name, &root.join("setup.exe")).is_err());
    assert!(pc_link(paths, name, &root.join(MARKER)).is_err());
    pc_link(paths, name, &file).unwrap();
    assert!(r.game().installed);
    assert_eq!(pc_install_root(paths, name), Some(root));
    pc_clear(paths, name).unwrap();
    pc_link(paths, name, &file).unwrap();
    assert!(pc_install_root(paths, name).is_none());
    assert!(file.exists());
}

#[test]
fn pc_cancel_and_stale_owner_leave_no_partial_installation() {
    let r = Rig::new();
    let mut job = r.job();
    let stage = staging(&job).unwrap();
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("package.part"), b"part").unwrap();
    pc_cleanup(&job);
    assert!(!stage.exists());
    let cancel = Cancel::default();
    cancel.request();
    assert!(r.zip(&job, &["game.exe"], &cancel).is_err());
    job.params.game_info["pcOwner"] = json!("other-extension");
    assert!(r.zip(&job, &["game.exe"], &Cancel::default()).is_err());
    assert!(!r.game().installed && !pc_has_record(&r.game()));
    assert_eq!(fs::read_dir(r.dir.path()).unwrap().count(), 2);
}

#[test]
fn pc_setup_inside_an_archive_needs_explicit_confirmation() {
    let r = Rig::new();
    let job = r.job();
    r.zip(&job, &["Game_Setup.exe"], &Cancel::default()).unwrap();
    let game = r.game();
    assert!(!game.installed && pc_staged(&r.host.paths, &job));
    let (root, _, _) = pc_pending(&game).unwrap();
    assert!(pc_select(&r.host.paths, &game.app_name, Path::new("Game_Setup.exe")).is_err());
    assert!(pc_link(&r.host.paths, &game.app_name, &root.join("Game_Setup.exe")).is_err());
}

#[test]
fn pc_download_after_a_manual_unlink_keeps_the_original_file() {
    let r = Rig::new();
    let name = r.game().app_name.clone();
    let paths = &r.host.paths;
    let copy = r.dir.path().join("copy.exe");
    fs::write(&copy, b"MZgame").unwrap();
    assert!(sideload::set_program(paths, &name, copy.to_str().unwrap(), SideloadPlatform::Windows).unwrap());
    assert!(pc_has_record(&r.game()));
    pc_clear(paths, &name).unwrap();
    r.zip(&r.job(), &["game.exe"], &Cancel::default()).unwrap();
    assert!(r.game().installed && copy.is_file());
}
