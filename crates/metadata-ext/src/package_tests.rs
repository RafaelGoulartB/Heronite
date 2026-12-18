use std::io::Write;

use zip::write::SimpleFileOptions;

use super::*;

const MANIFEST_TEXT: &str = r#"id = "tiny"
name = "Tiny"
version = "1.0.0"
api = 1
author = "me"
kind = "details"
description = "d"
[provides]
fields = ["description"]
"#;
const SCRIPT_TEXT: &str = "export function find() { return []; }\nexport function fetch() { return null; }\n";

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        w.start_file(*name, SimpleFileOptions::default()).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn good() -> Vec<(&'static str, &'static [u8])> {
    vec![(MANIFEST, MANIFEST_TEXT.as_bytes()), (SCRIPT, SCRIPT_TEXT.as_bytes())]
}

#[test]
fn paths_that_leave_the_package_are_refused() {
    for evil in ["../source.js", "/etc/source.js", "tiny/../../source.js", "C:/source.js", "tiny\\..\\source.js", "./source.js"] {
        let mut entries = good();
        entries.push((evil, b"x"));
        assert!(matches!(read_zip(&zip_of(&entries)), Err(ExtensionError::UnsafePath(_))), "{evil}");
    }
}

#[test]
fn links_in_a_zip_are_refused() {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in good() {
        w.start_file(name, SimpleFileOptions::default()).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.add_symlink("README.md", "/etc/passwd", SimpleFileOptions::default()).unwrap();
    let bytes = w.finish().unwrap().into_inner();
    assert!(matches!(read_zip(&bytes), Err(ExtensionError::UnexpectedFile(m)) if m.contains("link")));
}

#[test]
fn sizes_are_capped() {
    let big_script = vec![b' '; 512 * 1024 + 1];
    let entries = [(MANIFEST, MANIFEST_TEXT.as_bytes()), (SCRIPT, big_script.as_slice())];
    assert!(matches!(read_zip(&zip_of(&entries)), Err(ExtensionError::TooLarge(m)) if m.contains("source.js")));
    let bomb = vec![b'a'; 64 * 1024 * 1024];
    let entries = [(MANIFEST, MANIFEST_TEXT.as_bytes()), (SCRIPT, bomb.as_slice())];
    let bytes = zip_of(&entries);
    assert!(bytes.len() < 1024 * 1024);
    assert!(matches!(read_zip(&bytes), Err(ExtensionError::TooLarge(_))));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("huge.zip");
    std::fs::write(&path, vec![0u8; MAX_ARCHIVE as usize + 1]).unwrap();
    assert!(matches!(read(&path), Err(ExtensionError::TooLarge(_))));
}

#[cfg(unix)]
#[test]
fn links_in_a_folder_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(MANIFEST), MANIFEST_TEXT).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", dir.path().join(SCRIPT)).unwrap();
    assert!(matches!(read(dir.path()), Err(ExtensionError::UnexpectedFile(m)) if m.contains("link")));
}
