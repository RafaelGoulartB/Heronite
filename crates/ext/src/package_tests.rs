use super::*;
use crate::fixtures::{zip_of, ANIKI_HELPER, CUSTOM_IMPORTER};

const MAIN: &[u8] = b"import { helper } from './lib/helper.js';\nexport function importGame() { return helper(); }";
const HELPER: &[u8] = b"export const helper = () => 42;";

#[test]
fn a_zip_with_modules_in_folders_reads() {
    let png = b"\x89PNG\r\n\x1a\nrest";
    let zip = zip_of(&[
        ("extension.toml", CUSTOM_IMPORTER.as_bytes()),
        ("main.js", MAIN),
        ("lib/helper.js", HELPER),
        ("icon.png", png),
        ("README.md", b"# Custom Importer"),
        ("LICENSE", b"MIT"),
    ]);
    let pkg = read_zip(&zip).unwrap();
    assert_eq!(pkg.manifest.id, "custom-importer");
    assert_eq!(pkg.scripts.keys().collect::<Vec<_>>(), ["lib/helper.js", "main.js"]);
    assert_eq!(pkg.sha256, sha256_hex(&zip));
    assert_eq!(pkg.icon.as_ref().unwrap().0, "icon.png");
    assert_eq!(pkg.license.as_ref().unwrap().0, "LICENSE");
    assert_eq!(pkg.scripts_bytes(), (MAIN.len() + HELPER.len()) as u64);
    // The same files in a folder: the same content digest.
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in pkg.files() {
        let path = dir.path().join(&name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(dir.path().join(".git/HEAD"), "ref").unwrap();
    let folder = read(dir.path()).unwrap();
    assert_eq!(folder.content_sha256, pkg.content_sha256);
    assert_eq!(folder.sha256, folder.content_sha256);
}

#[test]
fn a_package_holds_only_what_it_may() {
    let manifest = CUSTOM_IMPORTER.as_bytes();
    for (files, why) in [
        (vec![("main.js", MAIN)], "extension.toml is missing"),
        (vec![("extension.toml", manifest)], "main main.js is not in the package"),
        (vec![("extension.toml", manifest), ("main.js", MAIN), ("data.json", b"{}" as &[u8])], "unexpected file"),
        (vec![("extension.toml", manifest), ("main.js", MAIN), ("native.so", b"\x7fELF")], "unexpected file"),
        (vec![("extension.toml", manifest), ("main.js", b"\xff\xfe")], "not UTF-8"),
        (vec![("extension.toml", manifest), ("main.js", MAIN), ("icon.png", b"GIF89a")], "not a PNG"),
        (vec![("extension.toml", manifest), ("main.js", MAIN), ("../evil.js", HELPER)], "unsafe path"),
        (vec![("extension.toml", b"api = 1" as &[u8]), ("main.js", MAIN)], "extension.toml"),
    ] {
        let e = read_zip(&zip_of(&files)).unwrap_err().to_string();
        assert!(e.contains(why), "{why}: {e}");
    }
}

#[test]
fn the_modules_are_capped_together() {
    let big = vec![b'/'; 3 * 1024 * 1024];
    let e = from_files(
        vec![
            ("extension.toml".into(), ANIKI_HELPER.as_bytes().to_vec()),
            ("src/main.mjs".into(), big.clone()),
            ("src/more.mjs".into(), big),
        ],
        None,
    )
    .unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
}

#[cfg(unix)]
#[test]
fn a_folder_with_a_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("extension.toml"), CUSTOM_IMPORTER).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", dir.path().join("main.js")).unwrap();
    assert!(read(dir.path()).unwrap_err().to_string().contains("a link"));
}
