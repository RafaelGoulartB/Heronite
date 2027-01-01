use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

use super::super::tests::png;
use super::*;

fn runtime_dir() -> tempfile::TempDir {
    tempfile::Builder::new().permissions(fs::Permissions::from_mode(0o700)).tempdir().unwrap()
}

#[test]
fn only_a_complete_png_before_the_deadline_can_leave_the_private_directory() {
    let runtime = runtime_dir();
    let read = |data: &[u8], deadline| {
        let destination = Destination::new(runtime.path()).unwrap();
        fs::write(&destination.path, data).unwrap();
        let frame = destination.read(deadline, MAX_PNG);
        assert_eq!(fs::read_dir(runtime.path()).unwrap().count(), 0);
        frame
    };
    let good = png();
    let until = || Instant::now() + Duration::from_secs(1);
    assert_eq!(read(&good, until()).as_ref(), Some(&good));
    assert!(read(&good, Instant::now()).is_none());
    for len in [0, 1, 8, 33, good.len() - 12, good.len() - 1] {
        assert!(read(&good[..len], until()).is_none(), "length {len}");
    }
    let mut corrupt = good.clone();
    corrupt[42] ^= 1;
    assert!(read(&corrupt, until()).is_none());
    assert!(read(&[&good[..], b"extra"].concat(), until()).is_none());
}

#[test]
fn an_older_png_moved_into_the_request_directory_is_not_the_new_frame() {
    let runtime = runtime_dir();
    let old = runtime.path().join("old.png");
    fs::write(&old, png()).unwrap();
    fs::File::options().write(true).open(&old).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    let destination = Destination::new(runtime.path()).unwrap();
    fs::rename(old, &destination.path).unwrap();
    assert!(destination.read(Instant::now() + Duration::from_secs(1), MAX_PNG).is_none());
    assert_eq!(fs::read_dir(runtime.path()).unwrap().count(), 0);
}

#[test]
fn the_encoded_byte_limit_applies_even_to_an_otherwise_valid_png() {
    let runtime = runtime_dir();
    let data = png();
    let len = data.len() as u64;
    for limit in [len, len - 1] {
        let destination = Destination::new(runtime.path()).unwrap();
        fs::write(&destination.path, &data).unwrap();
        let bytes = destination.read(Instant::now() + Duration::from_secs(1), limit);
        assert_eq!(bytes.as_ref(), (limit == len).then_some(&data));
        assert_eq!(fs::read_dir(runtime.path()).unwrap().count(), 0);
    }
}

#[test]
fn a_pipe_instead_of_a_file_never_blocks_waiting_for_a_writer() {
    let runtime = runtime_dir();
    let destination = Destination::new(runtime.path()).unwrap();
    rustix::fs::mkfifoat(rustix::fs::CWD, &destination.path, Mode::RUSR | Mode::WUSR).unwrap();
    assert!(destination.read(Instant::now() + Duration::from_secs(1), MAX_PNG).is_none());
    assert_eq!(fs::read_dir(runtime.path()).unwrap().count(), 0);
}

#[test]
fn links_cannot_import_or_remove_an_existing_picture() {
    let runtime = runtime_dir();
    let original = runtime.path().join("window.png");
    let expected = png();
    fs::write(&original, &expected).unwrap();
    for kind in ["symlink", "hard link", "parent symlink"] {
        let destination = Destination::new(runtime.path()).unwrap();
        match kind {
            "symlink" => symlink(&original, &destination.path).unwrap(),
            "hard link" => fs::hard_link(&original, &destination.path).unwrap(),
            _ => {
                let dir = destination.path.parent().unwrap();
                fs::remove_dir(dir).unwrap();
                symlink(runtime.path(), dir).unwrap();
            }
        }
        assert!(destination.read(Instant::now() + Duration::from_secs(1), MAX_PNG).is_none(), "{kind}");
        assert_eq!(fs::read(&original).unwrap(), expected);
        assert_eq!(fs::read_dir(runtime.path()).unwrap().count(), 1);
    }
}

#[test]
fn replacing_the_private_directory_discards_the_frame_and_preserves_the_replacement() {
    let runtime = runtime_dir();
    for completed in [true, false] {
        let destination = Destination::new(runtime.path()).unwrap();
        let parent = destination.path.parent().unwrap().to_owned();
        fs::write(&destination.path, png()).unwrap();
        let moved = runtime.path().join("moved");
        fs::rename(&parent, &moved).unwrap();
        fs::create_dir(&parent).unwrap();
        let unrelated = parent.join("unrelated");
        fs::write(&unrelated, b"keep").unwrap();
        if completed {
            assert!(destination.read(Instant::now() + Duration::from_secs(1), MAX_PNG).is_none());
        } else {
            drop(destination);
        }
        assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
        assert!(!moved.exists(), "the original temporary directory was left behind");
    }
}

#[test]
fn each_request_has_an_empty_private_directory_that_expires_with_it() {
    let runtime = runtime_dir();
    let first = Destination::new(runtime.path()).unwrap();
    let second = Destination::new(runtime.path()).unwrap();
    let path = first.path.clone();
    assert!(path.is_absolute() && path.starts_with(runtime.path()));
    assert_eq!(path.extension().unwrap(), "png");
    assert_ne!(path, second.path);
    let parent = path.parent().unwrap();
    assert_eq!(fs::metadata(parent).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
    fs::write(&path, b"partial").unwrap();
    fs::write(&second.path, b"other").unwrap();
    drop(first);
    assert!(!parent.exists());
    assert!(fs::write(&path, b"late write").is_err());
    assert_eq!(fs::read(&second.path).unwrap(), b"other");
    drop(second);
    assert_eq!(fs::read_dir(runtime.path()).unwrap().count(), 0);
}

#[test]
fn an_unsafe_runtime_directory_cannot_receive_a_native_capture() {
    let root = tempfile::tempdir().unwrap();
    assert!(Destination::new(Path::new(".")).is_none());
    let link = root.path().join("link");
    symlink(root.path(), &link).unwrap();
    assert!(Destination::new(&link).is_none());
    let public = root.path().join("public");
    fs::create_dir(&public).unwrap();
    fs::set_permissions(&public, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(Destination::new(&public).is_none());
}
