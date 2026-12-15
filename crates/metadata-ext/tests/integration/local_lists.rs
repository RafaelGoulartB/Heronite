use std::path::{Path, PathBuf};

use crate::support::example;
use heronite_data::paths::DataPaths;
use heronite_metadata::{Endpoints, MetadataService};
use heronite_metadata_ext::index::{self, IndexError};
use heronite_metadata_ext::lists::{self, ListError, ListLocation, Lists, Origin};
use heronite_metadata_ext::{ExtensionError, ExtensionsExt, InstallOutcome};

fn repo_index() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sources/index.json").canonicalize().unwrap()
}

fn offline(data: &Path) -> MetadataService {
    let e = Endpoints { origins: vec![("https://raw.githubusercontent.com".into(), "http://127.0.0.1:9".into())], ..Default::default() };
    MetadataService::with_endpoints(DataPaths::at(data), e)
}

fn copy_of_the_repository_list(dir: &Path) -> PathBuf {
    for id in ["dlsite", "vndb", "wikipedia"] {
        std::fs::create_dir_all(dir.join(id)).unwrap();
        for file in ["source.toml", "source.js"] {
            std::fs::copy(example(id).join(file), dir.join(id).join(file)).unwrap();
        }
    }
    std::fs::copy(repo_index(), dir.join("index.json")).unwrap();
    dir.join("index.json")
}

#[test]
fn a_list_on_this_computer_is_read_and_checked_without_the_network_or_a_copy() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let list = copy_of_the_repository_list(folder.path());
    let key = ListLocation::File(list.clone()).key();
    let svc = offline(data.path());
    let own = Lists::new(key.clone());

    let copies = own.refresh(&svc);
    assert_eq!(copies.len(), 1);
    let copy = &copies[0];
    assert!(copy.builtin && copy.error.is_none() && copy.read_at.is_some(), "{copy:?}");
    assert_eq!(copy.url, key);
    let ids: Vec<&str> = copy.index.as_ref().unwrap().entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["dlsite", "vndb", "wikipedia"]);
    assert_eq!(own.cached(&svc)[0].index, copy.index);
    let kept = std::fs::read_dir(svc.paths.extension_lists_cache_dir()).map(|d| d.count()).unwrap_or(0);
    assert_eq!(kept, 0, "nothing is kept of a list on this computer");

    let text = std::fs::read_to_string(&list).unwrap();
    std::fs::write(&list, text.replacen("https://raw.githubusercontent.com", "http://raw.githubusercontent.com", 1)).unwrap();
    let copy = own.read(&svc, &key);
    assert!(copy.index.is_none() && matches!(copy.error, Some(ListError::Invalid(IndexError::Invalid(_)))), "{copy:?}");
    std::fs::write(&list, r#"{"index": 2, "extensions": []}"#).unwrap();
    assert_eq!(lists::read_list_file(&list).unwrap_err(), ListError::Invalid(IndexError::NewerFormat(2)));
    std::fs::write(&list, r#"{"index": 1, "type": "themes", "extensions": []}"#).unwrap();
    assert_eq!(lists::read_list_file(&list).unwrap_err(), ListError::Invalid(IndexError::WrongType("themes".into())));
    std::fs::write(&list, r#"{"index": 1, "extensions": []}"#).unwrap();
    assert!(lists::read_list_file(&list).is_ok(), "a hand-written list without a type is a list of metadata extensions");
    std::fs::write(&list, vec![b' '; index::MAX_INDEX_BYTES as usize + 1]).unwrap();
    assert_eq!(lists::read_list_file(&list).unwrap_err(), ListError::TooLarge);

    std::fs::remove_file(&list).unwrap();
    let copy = own.read(&svc, &key);
    assert!(copy.index.is_none() && copy.read_at.is_none() && matches!(copy.error, Some(ListError::NoFile(_))), "{copy:?}");
    assert_eq!(Lists::default().add(&svc, &key), Err(ListError::NotHttps));
}

#[test]
fn an_entry_is_read_beside_the_list_and_checked_against_it() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let list = copy_of_the_repository_list(folder.path());
    let key = ListLocation::File(list).key();
    let svc = offline(data.path());
    let own = Lists::new(key.clone());
    let entry = || own.read(&svc, &key).index.unwrap().get("wikipedia").cloned().unwrap();

    let js = folder.path().join("wikipedia/source.js");
    let original = std::fs::read(&js).unwrap();
    let mut tampered = original.clone();
    tampered.extend(b"\n// more\n");
    std::fs::write(&js, &tampered).unwrap();
    assert_eq!(lists::prepare(&svc, &key, &entry()).unwrap_err(), ExtensionError::Checksum("source.js".into()));
    let mut same_size = original.clone();
    let last = same_size.len() - 2;
    same_size[last] ^= 1;
    std::fs::write(&js, &same_size).unwrap();
    assert_eq!(lists::prepare(&svc, &key, &entry()).unwrap_err(), ExtensionError::Checksum("source.js".into()));
    std::fs::remove_file(&js).unwrap();
    assert_eq!(lists::prepare(&svc, &key, &entry()).unwrap_err(), ExtensionError::MissingFile("source.js".into()));
    assert!(svc.installed_extensions().is_empty());

    std::fs::write(&js, &original).unwrap();
    let prepared = lists::prepare(&svc, &key, &entry()).unwrap();
    assert_eq!((prepared.info.id.as_str(), prepared.info.version.as_str()), ("wikipedia", "1.0.0"));
    let InstallOutcome::Installed(ext) = lists::install_prepared(&svc, &prepared, false).unwrap() else { panic!() };
    assert_eq!(ext.list.as_deref(), Some(key.as_str()));
    assert_eq!(PathBuf::from(&ext.from), folder.path().join("wikipedia/source.toml"));
    assert_eq!(own.origin(&svc, &ext), Origin::Local(key.clone()), "never \"From the Heronite list\"");
    assert_eq!(Lists::default().origin(&svc, &ext), Origin::Local(key));
}

#[test]
fn nothing_outside_the_lists_folder_is_read() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let list = copy_of_the_repository_list(&folder.path().join("list"));
    let key = ListLocation::File(list).key();
    let svc = offline(data.path());
    let entry = Lists::new(key.clone()).read(&svc, &key).index.unwrap().get("wikipedia").cloned().unwrap();

    for id in ["../wikipedia", "/wikipedia", "wikipedia/..", ".."] {
        let wrong = index::IndexEntry { id: id.into(), ..entry.clone() };
        assert!(matches!(lists::prepare(&svc, &key, &wrong), Err(ExtensionError::UnsafePath(_))), "{id}");
    }

    let outside = folder.path().join("source.js");
    let js = folder.path().join("list/wikipedia/source.js");
    std::fs::rename(&js, &outside).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, &js).unwrap();
        assert!(matches!(lists::prepare(&svc, &key, &entry), Err(ExtensionError::UnsafePath(_))));
    }
    assert!(svc.installed_extensions().is_empty());
}
