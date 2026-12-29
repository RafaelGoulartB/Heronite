use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use heronite_data::proc::Cancel;
use heronite_data::store_libraries::Source;
use heronite_data::{game_config, json_store, xbox, DataPaths, Library};
use heronite_launch::xbox::pc::{default_prefix, root, SIGNED_IN};
use serde_json::json;

use super::{add, download_bytes, forget, install, library, restore, sync, uninstall, Product};
use crate::collection::{self, Report};
use crate::XboxGame;

pub(super) static SESSION_TEST: Mutex<()> = Mutex::new(());

const ID: &str = "9NKX70BBCDRN";
const APP: &str = "xbox_pc_9nkx70bbcdrn";
const KEY: &str = "sideload_xbox_pc_9nkx70bbcdrn";

fn game() -> Product {
    Product { id: ID.into(), name: "A game".into(), bytes: Some(8192), cover: Some("https://example.org/game.jpg".into()) }
}

fn executable(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\nset -eu\n{body}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn only_a_signed_out_managed_client_needs_the_keyring_update() {
    use super::{client_setup, Component};

    let temp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(temp.path());
    let tools = paths.tools_dir();
    let bin = tools.join("xodus");
    let revision = bin.join("REVISION");
    let pinned = include_str!("install-xodus.sh").lines().find_map(|line| line.strip_prefix("client=")).unwrap();
    assert_eq!(client_setup(&paths), Some(Component::Client));
    executable(&bin.join("xodus-cli"), "exit 1");
    executable(&bin.join("xodus-service"), "exit 1");
    assert_eq!(client_setup(&paths), None, "leave a custom pair alone");
    fs::write(&revision, format!("{pinned}\n")).unwrap();
    assert_eq!(client_setup(&paths), Some(Component::Update), "no failed login required");

    fs::create_dir_all(root(&paths)).unwrap();
    let session = root(&paths).join(SIGNED_IN);
    fs::write(&session, "").unwrap();
    assert_eq!(client_setup(&paths), None);
    fs::remove_file(session).unwrap();
    assert_eq!(client_setup(&paths), Some(Component::Update));
    fs::write(&revision, format!("{pinned}+keyring\n")).unwrap();
    assert_eq!(client_setup(&paths), None, "fresh and updated builds already include the fix");

    fs::write(&revision, pinned).unwrap();
    fs::create_dir(tools.join("xodus-original")).unwrap();
    assert_eq!(client_setup(&paths), None, "keep an existing backup");
    fs::remove_dir(tools.join("xodus-original")).unwrap();
    fs::rename(&bin, tools.join("custom")).unwrap();
    symlink("custom", &bin).unwrap();
    assert_eq!(client_setup(&paths), None, "do not replace linked clients");
}

#[test]
fn a_game_pass_choice_is_remembered_separately_from_windows_and_the_account() {
    let temp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(temp.path());
    let win = XboxGame {
        family: "Title_pkg".into(),
        title: "Windows".into(),
        app_id: "App".into(),
        folder: "/windows/game".into(),
        ..Default::default()
    };
    collection::sync(&paths, &[win]).unwrap();
    Source::Xbox.set_enabled(&paths, false).unwrap();
    assert_eq!(add(&paths, game()).unwrap().0, Report::default());
    assert!(Library::load(&paths).unwrap().get(KEY).is_none());
    Source::Xbox.set_enabled(&paths, true).unwrap();
    assert_eq!(add(&paths, game()).unwrap().0.added, 1);
    assert_eq!(sync(&paths, false).unwrap().0, Report::default());
    let lib = Library::load(&paths).unwrap();
    assert!(lib.get("sideload_xbox_title_pkg").unwrap().installed);
    let g = lib.get(KEY).unwrap();
    assert!(!g.installed && g.is_xbox());
    let meta = g.meta.as_deref().unwrap();
    assert_eq!(download_bytes(meta), Some(8192));
    assert!(meta.launcher_args.is_none());
    assert_eq!(g.game.art_square.as_deref(), game().cover.as_deref());
    assert!(add(&paths, Product { id: "../malformed".into(), ..game() }).is_err());
    assert!(!root(&paths).exists(), "no account or helper needed to browse");
    collection::mark_removed(&paths, APP).unwrap();
    collection::sync(&paths, &[]).unwrap();
    assert!(heronite_data::xbox::XboxPrefs::load(&paths).removed.contains(APP));
    add(&paths, game()).unwrap();
    assert!(!heronite_data::xbox::XboxPrefs::load(&paths).removed.contains(APP));
    collection::mark_removed(&paths, APP).unwrap();
    Source::Xbox.set_enabled(&paths, false).unwrap();
    restore(&paths, game()).unwrap();
    assert!(!heronite_data::xbox::XboxPrefs::load(&paths).removed.contains(APP));
    assert!(!Source::Xbox.enabled(&paths));
    assert!(Library::load(&paths).unwrap().get(KEY).is_some());
    Source::Xbox.set_enabled(&paths, true).unwrap();

    // A corrupted install cannot be acted on, or block unrelated imports.
    let pending = library::pending(&paths, ID);
    fs::create_dir_all(pending.parent().unwrap()).unwrap();
    fs::write(pending, "{").unwrap();
    assert!(library::record(&paths, ID).is_err());
    assert_eq!(add(&paths, Product { id: "9NBLGGH2JHXJ".into(), name: "Another game".into(), ..game() }).unwrap().0.added, 1);
}

fn fixture(temp: &Path) -> (DataPaths, PathBuf, PathBuf) {
    let paths = DataPaths::at(temp.join("Test PC"));
    let bin = paths.tools_dir().join("xodus");
    executable(&bin.join("xodus-service"), "exit 1");
    executable(
        &bin.join("xodus-cli"),
        r#"
test "$PATH" = /dev/null
test "$XODUS_LOG" = off
PATH=/usr/bin:/bin
test "$#" = 5
test "$1" = streaming
test "$2" = 9NKX70BBCDRN
test "$4" = --market
case "$5" in [A-Z][A-Z]) ;; *) exit 1 ;; esac
case "$3" in /*/9nkx70bbcdrn) ;; *) exit 1 ;; esac
test -d "$3"
tmp="$3/.xodus-streaming-tmp.msixvc"
final="$3/.xodus-streaming.msixvc"
case "$(cat "${0%/*}/mode")" in
    denied) touch "$tmp"; echo 'not entitled to this content: private-login-output' >&2; exit 0 ;;
    space) touch "$tmp"; echo 'not enough free disk space on /private' >&2; exit 0 ;;
    missing) echo 'Package was not found, is it owned by the user?' >&2; exit 1 ;;
    unchanged) exit 0 ;;
    early) echo part > "$tmp"; exit 1 ;;
    paused) echo part > "$tmp"; echo changed > "$3/block"; exit 1 ;;
    cancel) echo data > "$3/block"; echo part > "$tmp"; exec sleep 10 ;;
    restart) test ! -e "$tmp"; test ! -e "$3/block" ;;
    resume) grep -q part "$tmp" ;;
    leftover) echo part > "$tmp"; echo data > "$final"; exit 0 ;;
    success) ;;
    *) exit 1 ;;
esac
echo package > "$tmp"
mv -f "$tmp" "$final"
"#,
    );
    fs::create_dir_all(root(&paths)).unwrap();
    fs::write(root(&paths).join(SIGNED_IN), "").unwrap();
    fs::write(bin.join("mode"), "success").unwrap();
    add(&paths, game()).unwrap();
    (paths, temp.join("Games HDD"), bin.join("mode"))
}

fn run(paths: &DataPaths, folder: &Path) -> anyhow::Result<()> {
    install(paths, APP, folder, &Cancel::default(), &mut |_, _, _| {})
}

#[test]
fn upstream_must_publish_a_new_container_even_if_the_command_exits_zero() {
    let _guard = SESSION_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let (paths, folder, mode) = fixture(temp.path());
    let dir = folder.join(ID.to_ascii_lowercase());
    let signed_in = root(&paths).join(SIGNED_IN);
    fs::remove_file(&signed_in).unwrap();
    assert!(run(&paths, &folder).is_err());
    fs::write(&signed_in, "").unwrap();
    assert!(run(&paths, Path::new("../relative")).is_err());
    assert!(run(&paths, &folder.join("../outside")).is_err());
    fs::write(&mode, "denied").unwrap();
    let err = run(&paths, &folder).unwrap_err();
    assert!(!format!("{err:#}").contains("private-login-output"));
    assert!(!dir.exists());
    assert!(!library::pending(&paths, ID).exists());
    assert!(!paths.game_config(APP).exists());
    fs::write(&mode, "missing").unwrap();
    assert_eq!(run(&paths, &folder).unwrap_err().to_string(), err.to_string());

    fs::write(&mode, "leftover").unwrap();
    assert!(run(&paths, &folder).is_err());
    let partial = Library::load(&paths).unwrap();
    let game = partial.get(KEY).unwrap();
    assert!(!game.installed);
    assert_eq!(game.xbox_transfer(), Some("retry"));
    assert_eq!(game.game.install.install_path.as_deref(), dir.to_str());
    assert!(forget(&paths, APP).is_err());

    fs::write(&mode, "denied").unwrap();
    assert!(run(&paths, &folder).is_err());
    assert!(dir.join(xbox::PC_PARTIAL).is_file(), "keep the previous partial download");
    fs::write(&mode, "resume").unwrap();
    fs::create_dir(dir.join("Bin")).unwrap();
    fs::write(dir.join("Bin/My Game.exe"), "").unwrap();
    fs::write(
        dir.join("microsoftgame.config"),
        r#"<Game><ExecutableList>
        <Executable Name="Console.exe" TargetDeviceFamily="Scarlett" />
        <Executable Name="bin\my game.exe" TargetDeviceFamily="PC" />
        <Executable Name="CrashHandler.exe" />
    </ExecutableList></Game>"#,
    )
    .unwrap();
    let mut last = None;
    install(&paths, APP, &dir, &Cancel::default(), &mut |done, total, _| last = Some((done, total))).unwrap();
    assert_eq!(last, Some((8192, 8192)));
    assert!(!library::pending(&paths, ID).exists());
    assert!(library::installed(&paths, ID).is_file());
    assert_eq!(library::record(&paths, ID).unwrap().unwrap().executable.as_deref(), Some(r"Bin\My Game.exe"));
    for refusal in ["space", "denied", "early"] {
        fs::write(&mode, refusal).unwrap();
        assert!(run(&paths, &dir).is_err());
        assert!(xbox::pc_game_files(&dir), "a refused update must not prevent launch");
    }
    assert!(Library::load(&paths).unwrap().get(KEY).unwrap().installed);
    assert_eq!(game_config::game_overrides(&paths, APP)["winePrefix"], default_prefix(&paths, ID));
    game_config::set_game_setting(&paths, APP, "/home/u", "winePrefix", json!("/games/my-prefix")).unwrap();
    fs::write(&mode, "unchanged").unwrap();
    assert!(run(&paths, &dir).is_err(), "an old container is not proof of success");
    assert!(Library::load(&paths).unwrap().get(KEY).unwrap().installed);
    fs::write(&mode, "paused").unwrap();
    assert!(run(&paths, &dir).is_err());
    assert!(!xbox::pc_game_files(&dir));
    assert_eq!(Library::load(&paths).unwrap().get(KEY).unwrap().xbox_transfer(), Some("retry"));
    fs::write(&mode, "resume").unwrap();
    run(&paths, &folder).unwrap();
    assert!(xbox::pc_game_files(&dir));
    assert!(Library::load(&paths).unwrap().get(KEY).unwrap().installed);
    assert_eq!(game_config::game_overrides(&paths, APP)["winePrefix"], "/games/my-prefix");
    fs::remove_file(&signed_in).unwrap();
    uninstall(&paths, APP).unwrap();
    assert!(!dir.exists() && !library::installed(&paths, ID).exists());
    assert!(!Library::load(&paths).unwrap().get(KEY).unwrap().installed);
}

#[test]
fn cancellation_and_remount_keep_the_owned_download_and_allow_retry() {
    use heronite_data::install_health::{check_game_presence, MountCache, MountPoint, Mounts};
    use std::time::Duration;

    let _guard = SESSION_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let (paths, folder, mode) = fixture(temp.path());
    let dir = folder.join(ID.to_ascii_lowercase());
    fs::write(&mode, "cancel").unwrap();
    let cancel = Cancel::default();
    std::thread::scope(|s| {
        let worker = s.spawn(|| install(&paths, APP, &folder, &cancel, &mut |_, _, _| {}));
        for _ in 0..300 {
            if dir.join(xbox::PC_PARTIAL).is_file() || worker.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(uninstall(&paths, APP).is_err());
        cancel.request();
        assert!(worker.join().unwrap().is_err());
    });
    assert!(dir.join(xbox::PC_PARTIAL).is_file());
    assert_eq!(Library::load(&paths).unwrap().get(KEY).unwrap().xbox_transfer(), Some("retry"));
    let previous = folder.join("away");
    fs::rename(&dir, &previous).unwrap();
    fs::create_dir(&dir).unwrap();
    let mounted = Mounts::from_entries(vec![MountPoint { point: folder.clone(), fs: "ext4".into(), source: "portable".into() }]);
    let mut cache = MountCache::default();
    cache.observe(KEY, &dir, &mounted);
    cache.save(&paths);
    Source::Xbox.set_enabled(&paths, false).unwrap();
    assert_eq!(sync(&paths, true).unwrap().0, Report::default());
    assert_eq!(Library::load(&paths).unwrap().get(KEY).unwrap().xbox_transfer(), Some("retry"));
    sync(&paths, false).unwrap();
    assert_eq!(Library::load(&paths).unwrap().get(KEY).unwrap().xbox_transfer(), Some("offline"));
    assert!(run(&paths, &dir).is_err());
    assert!(uninstall(&paths, APP).is_err());
    // Recreate the tree as if a remount changed device and inode numbers.
    for entry in fs::read_dir(&previous).unwrap().flatten() {
        fs::copy(entry.path(), dir.join(entry.file_name())).unwrap();
    }
    sync(&paths, false).unwrap();
    assert_eq!(Library::load(&paths).unwrap().get(KEY).unwrap().xbox_transfer(), Some("retry"));
    assert!(!Source::Xbox.enabled(&paths));
    fs::write(&mode, "restart").unwrap();
    game_config::set_game_setting(&paths, APP, "/home/u", "winePrefix", json!("/games/custom")).unwrap();
    run(&paths, &folder).unwrap();
    assert_eq!(game_config::game_overrides(&paths, APP)["winePrefix"], "/games/custom");
    fs::rename(&dir, folder.join("gone")).unwrap();
    fs::create_dir(&dir).unwrap();
    sync(&paths, false).unwrap();
    let lib = Library::load(&paths).unwrap();
    let installed = lib.get(KEY).unwrap();
    assert!(installed.installed);
    assert!(check_game_presence(&paths, installed, "", &Mounts::current(), &mut cache).is_storage_unavailable());
    forget(&paths, APP).unwrap();
    assert!(!library::installed(&paths, ID).exists());
    assert!(folder.join("gone").join(xbox::PC_CONTAINER).is_file());
}

#[test]
fn never_adopt_or_delete_an_unrelated_directory() {
    let _guard = SESSION_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let (paths, folder, mode) = fixture(temp.path());
    let dir = folder.join(ID.to_ascii_lowercase());
    let save = folder.join("save");
    fs::create_dir_all(&dir).unwrap();
    fs::write(&save, "keep").unwrap();
    assert!(run(&paths, &folder).is_err(), "even a preexisting empty folder belongs to the user");
    fs::remove_dir(&dir).unwrap();
    fs::write(&mode, "paused").unwrap();
    assert!(run(&paths, &folder).is_err());
    let original = folder.join("original");
    fs::rename(&dir, &original).unwrap();
    symlink(&original, &dir).unwrap();
    assert!(uninstall(&paths, APP).is_err());
    fs::remove_file(&dir).unwrap();
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(xbox::PC_PARTIAL), "another game").unwrap();
    assert!(uninstall(&paths, APP).is_err());
    assert!(run(&paths, &dir).is_err());
    assert!(run(&paths, &folder).is_err());
    assert!(library::pending(&paths, ID).is_file());
    assert!(!dir.join(ID.to_ascii_lowercase()).exists());
    assert_eq!(fs::read_to_string(dir.join(xbox::PC_PARTIAL)).unwrap(), "another game");
    fs::rename(&dir, folder.join("other")).unwrap();
    fs::rename(&original, &dir).unwrap();

    fs::write(&mode, "resume").unwrap();
    symlink(&save, dir.join("game.exe")).unwrap();
    assert!(run(&paths, &folder).is_err());
    fs::remove_file(dir.join("game.exe")).unwrap();
    fs::hard_link(&save, dir.join("game.exe")).unwrap();
    assert!(run(&paths, &folder).is_err());
    fs::remove_file(dir.join("game.exe")).unwrap();
    assert!(run(&paths, &folder.join("other")).is_err());
    uninstall(&paths, APP).unwrap();
    assert!(!dir.exists());
    assert_eq!(fs::read_to_string(&save).unwrap(), "keep");
    assert!(folder.join("other").join(xbox::PC_PARTIAL).is_file());
}

#[test]
fn interrupted_commit_and_forged_paths_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(temp.path().join("data"));
    add(&paths, game()).unwrap();
    let dir = temp.path().join(ID.to_ascii_lowercase());
    fs::create_dir(&dir).unwrap();
    fs::write(xbox::pc_marker(&dir, 42), "").unwrap();
    fs::write(dir.join(xbox::PC_CONTAINER), "data").unwrap();
    let pending = library::pending(&paths, ID);
    json_store::write(&pending, &json!({"product_id":ID, "dir":dir, "reservation":42})).unwrap();
    sync(&paths, false).unwrap();
    assert_eq!(Library::load(&paths).unwrap().get(KEY).unwrap().xbox_transfer(), Some("retry"));
    json_store::write(&pending, &json!({"product_id":ID, "dir":temp.path(), "reservation":42})).unwrap();
    assert!(library::record(&paths, ID).is_err());
    assert!(library::record(&paths, "../relative").is_err());
}
