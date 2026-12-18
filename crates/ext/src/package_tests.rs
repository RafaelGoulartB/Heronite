use super::*;
use crate::fixtures::{zip_of, CUSTOM_IMPORTER};

const MAIN: &[u8] = b"import { helper } from './lib/helper.js';\nexport function importGame() { return helper(); }";
const HELPER: &[u8] = b"export const helper = () => 42;";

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

#[cfg(unix)]
#[test]
fn a_folder_with_a_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("extension.toml"), CUSTOM_IMPORTER).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", dir.path().join("main.js")).unwrap();
    assert!(read(dir.path()).unwrap_err().to_string().contains("a link"));
}

#[test]
fn assets_are_checked() {
    let manifest = CUSTOM_IMPORTER.as_bytes();
    for (files, why) in [
        (vec![("extension.toml", manifest), ("main.js", MAIN), ("assets/tool.exe", b"MZ" as &[u8])], "unexpected file"),
        (vec![("extension.toml", manifest), ("main.js", MAIN), ("assets/x.js", HELPER)], "unexpected file"),
        (vec![("extension.toml", manifest), ("main.js", MAIN), ("assets/fake.png", b"GIF89a")], "not a PNG"),
        (vec![("extension.toml", manifest), ("main.js", MAIN), ("assets/t.json", b"\xff\xfe")], "UTF-8"),
        (vec![("extension.toml", manifest), ("main.js", MAIN), ("logo.png", b"\x89PNG\r\n\x1a\n")], "unexpected file"),
    ] {
        let e = read_zip(&zip_of(&files)).unwrap_err().to_string();
        assert!(e.contains(why), "{why}: {e}");
    }
}
