use super::*;
use heronite_data::DataPaths;
use heronite_launch::net::FakeNet;
use serde_json::json;

fn build(source: Source, os: Os, file: File) -> Build {
    Build { source, os, version: "v1".into(), file }
}

fn recomp(source: Source, id: &str, repo: &str) -> Recomp {
    Recomp { refs: vec![Ref { source, id: id.into() }], name: id.into(), repo: format!("https://github.com/{repo}"), ..Default::default() }
}

#[test]
fn a_project_of_both_catalogues_is_one_recomp() {
    use Source::{Quiver, RecompLauncher};
    let github = File::GitHub { tag: "v1".into(), pattern: "*.zip".into() };
    let known = File::Known { name: "a.zip".into(), url: "https://x/a.zip".into(), sha256: "0".repeat(64) };
    let from_quiver = File::Quiver { slug: "soh".into() };
    let soh = Recomp {
        players: 5,
        console: consoles::OTHER.into(),
        builds: vec![build(RecompLauncher, Os::Linux, github.clone()), build(RecompLauncher, Os::Windows, known.clone())],
        ..recomp(RecompLauncher, "soh", "HarbourMasters/Shipwright")
    };
    let soh_too = Recomp {
        about: "A port.".into(),
        console: "n64".into(),
        recommended: 9,
        builds: vec![build(Quiver, Os::Linux, from_quiver.clone()), build(Quiver, Os::Windows, from_quiver.clone())],
        ..recomp(Quiver, "q1", "harbourmasters/shipwright")
    };
    let alone =
        Recomp { players: 7, builds: vec![build(RecompLauncher, Os::Linux, github.clone())], ..recomp(RecompLauncher, "alone", "a/b") };
    // Two entries of one repository: which of them is the other catalogue's is not known.
    let twins = [recomp(RecompLauncher, "jak1", "og/jak"), recomp(RecompLauncher, "jak2", "og/jak")];
    let lists = vec![[soh, alone].into_iter().chain(twins).collect(), vec![soh_too, recomp(Quiver, "jak", "og/jak")]];
    let catalog = Catalog::merged(lists);
    let keys: Vec<String> = catalog.recomps.iter().map(Recomp::key).collect();
    assert_eq!(keys, ["recomplauncher:alone", "recomplauncher:soh", "quiver:jak", "recomplauncher:jak1", "recomplauncher:jak2"]);
    let soh = catalog.by_key("quiver:q1").unwrap();
    assert_eq!((soh.name.as_str(), soh.about.as_str(), soh.console.as_str(), soh.recommended), ("soh", "A port.", "n64", 9));
    let files = |os| soh.builds_here(true).filter(|b| b.os == os).map(|b| b.file.clone()).collect::<Vec<_>>();
    if cfg!(not(windows)) {
        assert_eq!(files(Os::Linux), std::slice::from_ref(&from_quiver), "GitHub is asked only when no catalogue has the file");
    }
    assert_eq!(files(Os::Windows), [known, from_quiver]);
    assert_eq!(soh.builds.len(), 4, "one installed from GitHub's file still finds its updates");
    assert_eq!(catalog.recomps[0].builds[0].file, github);
    assert_eq!(catalog.find(&Ref { source: Quiver, id: "q1".into() }), Some(soh));
}

#[test]
fn windows_builds_are_for_wine_on_linux() {
    let r = Recomp {
        builds: [Os::Windows, Os::Linux].map(|os| build(Source::Quiver, os, File::Quiver { slug: "s".into() })).into(),
        ..Default::default()
    };
    let here = |wine| r.builds_here(wine).map(|b| b.os).collect::<Vec<_>>();
    if cfg!(windows) {
        assert_eq!(here(true), [Os::Windows]);
    } else {
        assert_eq!(here(true), [Os::Linux, Os::Windows]);
        assert_eq!(here(false), [Os::Linux]);
    }
}

#[test]
fn a_recent_quiver_list_without_install_ids_is_refreshed_but_still_works_offline() {
    let dir = tempfile::tempdir().unwrap();
    let app = AppPaths::for_data(&DataPaths::at(dir.path().join("data")));
    for source in Source::ALL {
        let format = if source == Source::Quiver { 1 } else { source.cache_format() };
        let list = Cached { format, read_at: now(), recomps: vec![recomp(source, "boat", "dev/boat")] };
        json_store::write(&source.cache(&app), &list).unwrap();
    }
    let net = FakeNet::offline();
    let loaded = load(&net, &app, FRESH);
    assert_eq!(net.requests(), [format!("{}/apps?limit=100", quiver::API)]);
    assert!(loaded.catalog.by_key("quiver:boat").is_some());
    assert!(loaded.catalog.by_key("recomplauncher:boat").is_some());
}

#[test]
fn the_list_is_kept_and_one_catalogue_failing_does_not_empty_it() {
    let d = tempfile::tempdir().unwrap();
    let app = AppPaths::for_data(&DataPaths::at(d.path().join("data")));
    let list = |name: &str| json!({"apps": [{"id": "a", "name": name, "repo": "o/a"}]}).to_string().into_bytes();
    let net = FakeNet::online().with_file(recomplauncher::LIST, list("First"));
    let first = load(&net, &app, FRESH);
    assert_eq!(first.catalog.recomps[0].name, "First");
    assert_eq!(first.problems.iter().map(|p| p.0).collect::<Vec<_>>(), [Source::Quiver]);
    // Fresh: not asked for again. The one that failed is.
    let net = FakeNet::online().with_file(recomplauncher::LIST, list("Second"));
    assert_eq!(load(&net, &app, FRESH).catalog, first.catalog);
    assert!(net.requests().iter().all(|r| r.starts_with(quiver::API)), "{:?}", net.requests());
    assert_eq!(load(&net, &app, Duration::ZERO).catalog.recomps[0].name, "Second");
    // Without a connection, and with an answer that is not the list, the last one stays.
    for net in [FakeNet::offline(), FakeNet::online().with_file(recomplauncher::LIST, b"<html>".to_vec())] {
        let kept = load(&net, &app, Duration::ZERO);
        assert_eq!((kept.catalog.recomps[0].name.as_str(), kept.problems.len()), ("Second", 2));
    }
}
