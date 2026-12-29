//! cargo test -p heronite-mods --features manual-tests --test kernel_overlay
//! Requires Linux user namespaces and kernel OverlayFS, but no FUSE tools.
#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    use heronite_mods::deploy::{kernel, mount_with_backend};
    use heronite_mods::{deployment, DeploymentBackend, ModsRoot};
    use std::{env, fs, path::Path, process::Command};

    kernel::handle_cli();
    let mut args = env::args().skip(1);
    if let Some(case) = args.next() {
        assert_eq!(args.next().unwrap(), "argument with spaces");
        let value = fs::read_to_string("asset").unwrap();
        match case.as_str() {
            "game" => {
                assert_eq!(value, "last");
                assert!(!Path::new("hidden").exists());
                assert!(!Path::new("opaque/base").exists());
                fs::write("asset", "modified").unwrap();
                fs::remove_file("deleted").unwrap();
                fs::write("save", "saved").unwrap();
            }
            "steam" => {
                assert_eq!(value, "modified");
                assert!(!Path::new("deleted").exists());
                assert_eq!(fs::read_to_string("save").unwrap(), "saved");
            }
            "vanilla" => assert_eq!(value, "game"),
            _ => panic!("unexpected case"),
        }
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let root = ModsRoot::at(tmp.path().join("mods, with:spaces"));
    let dirs = root.game("g");
    let game = tmp.path().join("game, with:spaces");
    let layers = [dirs.mod_dir("first"), dirs.mod_dir("last")];
    fs::create_dir_all(game.join("opaque")).unwrap();
    for file in ["asset", "deleted", "hidden", "opaque/base"] {
        fs::write(game.join(file), "game").unwrap();
    }
    fs::create_dir_all(dirs.overwrite().join("opaque")).unwrap();
    fs::write(dirs.overwrite().join(".wh.hidden"), "").unwrap();
    fs::write(dirs.overwrite().join("opaque/.wh..wh..opq"), "").unwrap();
    for layer in &layers {
        fs::create_dir_all(layer).unwrap();
        fs::write(layer.join("asset"), layer.file_name().unwrap().as_encoded_bytes()).unwrap();
    }
    let run = |mode: &str, case: &str| {
        let exe = env::current_exe().unwrap();
        Command::new(&exe)
            .arg(mode)
            .arg(dirs.layers())
            .arg("--")
            .arg(&exe)
            .arg(case)
            .arg("argument with spaces")
            .current_dir(&game)
            .status()
            .unwrap()
            .success()
    };
    let start = || mount_with_backend(Path::new("/missing-fuse"), &dirs, &game, &layers, DeploymentBackend::KernelOverlayfs);
    assert!(run(kernel::STEAM, "vanilla"));
    for (mode, case) in [(kernel::WRAP, "game"), (kernel::STEAM, "steam")] {
        let mount = start().unwrap();
        assert!(deployment::in_use(&root, &game));
        assert!(start().is_err());
        assert!(run(mode, case));
        assert_eq!(fs::read_to_string(game.join("asset")).unwrap(), "game");
        assert_eq!(fs::read_to_string(layers[1].join("asset")).unwrap(), "last");
        assert!(game.join("deleted").exists());
        assert!(!game.join("save").exists());
        assert_eq!(fs::read_to_string(dirs.overwrite().join("save")).unwrap(), "saved");
        assert!(mount.unmount());
        assert!(!dirs.layers().exists());
        assert!(!deployment::in_use(&root, &game));
    }
    assert!(run(kernel::STEAM, "vanilla"));
    assert!(!run(kernel::WRAP, "game"));
}
