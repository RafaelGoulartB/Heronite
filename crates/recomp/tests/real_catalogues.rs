//! Reads the real catalogues: `cargo test -p heronite-recomp --features manual-tests -- --nocapture`.
//! `RECOMP_INSTALL=<name>,<name>` also downloads and installs those into a temporary folder.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use heronite_data::{AppPaths, DataPaths};
use heronite_launch::net::SystemNet;
use heronite_recomp::{catalog, installed, Os, Source};

#[test]
fn both_catalogues_are_read_and_most_recomps_can_be_installed() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let app = AppPaths::for_data(&paths);
    let start = Instant::now();
    let loaded = catalog::load(&SystemNet, &app, Duration::ZERO);
    println!("read in {:?}", start.elapsed());
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let start = Instant::now();
    let list = catalog::load(&SystemNet, &app, catalog::FRESH).catalog.recomps;
    println!("from the cache in {:?}", start.elapsed());
    assert_eq!(list, loaded.catalog.recomps);
    let count = |f: &dyn Fn(&heronite_recomp::Recomp) -> bool| list.iter().filter(|r| f(r)).count();
    let of = |s: Source| count(&|r| r.refs.iter().any(|x| x.source == s));
    println!("{} recomps: {} of RecompLauncher, {} of Quiver", list.len(), of(Source::RecompLauncher), of(Source::Quiver));
    for os in [Os::Linux, Os::Windows] {
        println!("{} with a build for {}", count(&|r| r.builds.iter().any(|b| b.os == os)), os.name());
    }
    println!("{} without a build, {} without a cover", count(&|r| r.builds.is_empty()), count(&|r| r.cover.is_empty()));
    println!("first: {:?}", list.iter().take(12).map(|r| r.name.as_str()).collect::<Vec<_>>());
    assert!(of(Source::RecompLauncher) > 1000 && of(Source::Quiver) > 1000);
    for name in std::env::var("RECOMP_INSTALL").unwrap_or_default().split(',').filter(|n| !n.is_empty()) {
        let Some(recomp) = list.iter().find(|r| r.name.eq_ignore_ascii_case(name)) else {
            println!("{name}: not listed");
            continue;
        };
        let Some(build) = recomp.builds_here(false).next() else {
            println!("{name}: no build");
            continue;
        };
        let start = Instant::now();
        let result = heronite_recomp::install(&SystemNet, &paths, recomp, build, &dir.path().join("r"), &AtomicBool::new(false), &|_| {});
        let record = result.as_ref().ok().and_then(|o| installed::of_game(&paths, &o.app_name));
        let program = record.as_ref().map(|r| r.program.strip_prefix(&r.folder).unwrap_or(Path::new("?")).display().to_string());
        println!(
            "{name}: {:?} {} hints {:?} -> {program:?} {:?} in {:?}",
            build.source,
            build.version,
            recomp.programs,
            result.err(),
            start.elapsed()
        );
    }
}
