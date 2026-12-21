//! Against GitHub: every download of the install sources still picks exactly one file of its
//! release, and the smallest Linux AppImage really downloads through the whole download path.
//! `GITHUB_TOKEN=$(gh auth token) cargo test -p heronite-emulation --features manual-tests --test
//! real_install_sources -- --nocapture` (the token only avoids GitHub's anonymous rate limit).

use std::sync::atomic::AtomicBool;

use heronite_emulation::install::release::{resolve, Release};
use heronite_emulation::install::sources::{self, Download, Package};
use heronite_launch::net::SystemNet;

fn token() -> Option<String> {
    std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.trim().is_empty())
}

/// Every row's downloads, as `(id, "linux" | "windows", download)`.
fn downloads() -> Vec<(&'static str, &'static str, Download)> {
    let mut out = Vec::new();
    for s in sources::all() {
        out.extend(s.linux.map(|d| (s.id, "linux", d)));
        out.extend(s.windows.map(|d| (s.id, "windows", d)));
    }
    out
}

#[test]
fn every_download_picks_one_file_of_its_release() {
    let token = token();
    let mut problems = Vec::new();
    println!("{:<14} {:<8} {:<20} {:<70} {:>12} digest", "id", "os", "tag", "asset", "size");
    for (id, os, d) in downloads() {
        match resolve(&SystemNet, &d, token.as_deref()) {
            Ok(r) => {
                println!("{id:<14} {os:<8} {:<20} {:<70} {:>12} {}", r.tag, r.asset, r.size, if r.sha256.is_some() { "yes" } else { "no" })
            }
            Err(e) => {
                println!("{id:<14} {os:<8} ERROR {e}");
                problems.push(format!("{id} ({os}): {e}"));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[cfg(unix)]
#[test]
fn the_smallest_appimage_downloads_and_is_executable() {
    let token = token();
    let appimages: Vec<(&str, Download, Release)> = downloads()
        .into_iter()
        .filter(|(_, os, d)| *os == "linux" && d.is_appimage() && d.package == Package::File)
        .filter_map(|(id, _, d)| resolve(&SystemNet, &d, token.as_deref()).ok().map(|r| (id, d, r)))
        .collect();
    let Some((id, d, r)) = appimages.into_iter().min_by_key(|(_, _, r)| r.size) else {
        panic!("no Linux AppImage in the table");
    };
    println!("downloading {id}: {} ({} bytes, digest: {})", r.asset, r.size, r.sha256.is_some());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join(id);
    let last = std::sync::Mutex::new(None);
    let program = heronite_emulation::install::download::fetch(&SystemNet, &dir, &d, &r, id, None, &AtomicBool::new(false), &|p| {
        *last.lock().unwrap() = Some(p)
    })
    .unwrap();
    println!("placed at {} (last progress: {:?})", program.display(), last.lock().unwrap());
    let meta = std::fs::metadata(&program).unwrap();
    assert_eq!(meta.len(), r.size);
    assert!(heronite_platform::fs::is_executable(&program, &meta));
    assert!(dir.join("install.json").is_file());
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|n| !n.starts_with('.')), "leftovers: {names:?}");
}
