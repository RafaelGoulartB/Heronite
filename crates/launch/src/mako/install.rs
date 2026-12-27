//! MAKO's files in `<data>/tools/mako`:

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};

use super::release::{latest, version_key, Release};
use super::{dir, launcher, launcher_config, launcher_config_text, supported};
use crate::gfxmods::hash::sha256_file;
use crate::net::{extract_tar, Cancel, Net, CANCELLED};
use crate::tools::{write_atomic, Updated};

static LOCK: Mutex<()> = Mutex::new(());

const EXTRACTING: &str = ".extracting-";
const NEW_LINK: &str = ".current-new";

/// The release in use (`installed.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    /// `5.5.0`.
    pub version: String,
    /// `render-v5.5.0`.
    pub tag: String,
    /// Of the downloaded archive, lowercase hex.
    pub sha256: String,
}

/// The installed release, when its `mako-launch` is there.
pub fn installed(paths: &DataPaths) -> Option<Installed> {
    let v = heronite_data::json_store::read_value(&dir(paths).join("installed.json")).ok()?;
    let found: Installed = serde_json::from_value(v).ok()?;
    launcher(paths).is_file().then_some(found)
}

/// A release newer than the installed one (any release when none is), from [`latest`].
pub fn update_available(paths: &DataPaths, net: &dyn Net, force: bool) -> Result<Option<Release>, String> {
    let newest = latest(paths, net, force)?;
    let newer = installed(paths).is_none_or(|i| version_key(&newest.version) > version_key(&i.version));
    Ok(newer.then_some(newest))
}

/// Installs the newest release ([`latest`], cached for a day: check with `force` first to update
/// right after a release) unless it is the one installed.
pub fn install_or_update(paths: &DataPaths, net: &dyn Net, cancel: Cancel) -> Result<Updated, String> {
    supported().map_err(|u| u.reason().to_string())?;
    let _one = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let release = latest(paths, net, false)?;
    if installed(paths).is_some_and(|i| i.tag == release.tag) {
        write_own_files(paths)?;
        return Ok(Updated::UpToDate(release.version));
    }
    install(paths, net, &release, cancel)?;
    Ok(Updated::Installed(release.version))
}

/// Puts back the files Heronite adds to MAKO, when MAKO is installed (Steam starts games through one
/// of them without asking Heronite).
pub fn refresh(paths: &DataPaths) -> Result<(), String> {
    if installed(paths).is_none() {
        return Ok(());
    }
    let _one = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    write_own_files(paths)
}

/// Before a launch: installs MAKO when it is missing (never updates it) and puts back the files of
/// Heronite's own.
pub fn ensure(paths: &DataPaths, net: &dyn Net, cancel: Cancel) -> Result<PathBuf, String> {
    supported().map_err(|u| u.reason().to_string())?;
    if installed(paths).is_some() {
        let _one = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        write_own_files(paths)?;
        return Ok(launcher(paths));
    }
    if !net.is_online() {
        return Err(tr!("MAKO is not installed and there is no internet connection").into());
    }
    install_or_update(paths, net, cancel)?;
    Ok(launcher(paths))
}

fn install(paths: &DataPaths, net: &dyn Net, release: &Release, cancel: Cancel) -> Result<(), String> {
    let root = dir(paths);
    let releases = root.join("releases");
    if !is_safe_name(&release.tag) {
        return Err(format!("unusable MAKO release tag {:?}", release.tag));
    }
    fs::create_dir_all(&releases).map_err(|e| format!("creating {}: {e}", releases.display()))?;
    remove_debris(&root);

    let archive = root.join(format!("{}.tar.xz.part", release.tag));
    let fetched = net.download(&release.url, &archive, cancel).and_then(|_| sha256_file(&archive));
    let sha = match fetched {
        Ok(sha) => sha,
        Err(e) => {
            let _ = fs::remove_file(&archive);
            return Err(if e == CANCELLED { e } else { tr!("downloading MAKO failed: {error}", error = e) });
        }
    };
    if release.sha256.as_ref().is_some_and(|want| *want != sha) {
        let _ = fs::remove_file(&archive);
        return Err(tr!("the MAKO download is damaged: its checksum does not match").into());
    }

    let tmp = root.join(format!("{EXTRACTING}{}", release.tag));
    let _ = fs::remove_dir_all(&tmp);
    let unpacked = extract_tar(&archive, &tmp, 0, cancel)
        .map_err(|e| if e == CANCELLED { e } else { tr!("unpacking MAKO failed: {error}", error = e) })
        .and_then(|_| validate(&tmp));
    let _ = fs::remove_file(&archive);
    if let Err(e) = unpacked {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }

    let target = releases.join(&release.tag);
    let previous = fs::read_link(root.join("current")).ok();
    // The same release again (its files were damaged): replaced.
    let _ = fs::remove_dir_all(&target);
    if let Err(e) = fs::rename(&tmp, &target).and_then(|_| switch_current(&root, &release.tag)) {
        let _ = fs::remove_dir_all(&tmp);
        if previous.as_deref() != Some(Path::new("releases").join(&release.tag).as_path()) {
            let _ = fs::remove_dir_all(&target);
        }
        return Err(tr!("could not install MAKO: {error}", error = e));
    }
    let record = Installed { version: release.version.clone(), tag: release.tag.clone(), sha256: sha };
    heronite_data::json_store::write(&root.join("installed.json"), &record).map_err(|e| format!("{e:#}"))?;
    write_own_files(paths)?;
    remove_other_releases(&releases, &release.tag);
    log::info!("MAKO {} installed", release.version);
    Ok(())
}

fn validate(root: &Path) -> Result<(), String> {
    const FILES: [(&str, bool); 4] = [
        ("bin/mako-launch", true),
        ("lib/libmako-render.so", false),
        ("lib/mako-fg/mako-fg-host", true),
        ("share/mako-render/vulkan/implicit_layer.d/VkLayer_MAKO_render.json", false),
    ];
    for (file, program) in FILES {
        let path = root.join(file);
        let ok = fs::metadata(&path).is_ok_and(|m| m.is_file() && (!program || heronite_platform::fs::is_executable(&path, &m)));
        if !ok {
            return Err(tr!("the MAKO download is incomplete: {file} is missing", file));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn switch_current(root: &Path, tag: &str) -> std::io::Result<()> {
    let link = root.join(NEW_LINK);
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(Path::new("releases").join(tag), &link)?;
    fs::rename(&link, root.join("current")).inspect_err(|_| {
        let _ = fs::remove_file(&link);
    })
}

#[cfg(not(unix))]
fn switch_current(_root: &Path, _tag: &str) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "MAKO runs on Linux only"))
}

fn write_own_files(paths: &DataPaths) -> Result<(), String> {
    for hdr in [false, true] {
        let file = launcher_config(paths, hdr);
        let text = launcher_config_text(hdr);
        if fs::read_to_string(&file).ok().as_deref() != Some(text) {
            write_atomic(&file, text)?;
        }
    }
    super::live::write_launcher(&dir(paths))
}

fn remove_debris(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        if name.starts_with(EXTRACTING) {
            let _ = fs::remove_dir_all(&path);
        } else if name.ends_with(".part") || name == NEW_LINK {
            let _ = fs::remove_file(&path);
        }
    }
}

fn remove_other_releases(releases: &Path, keep: &str) {
    let Ok(entries) = fs::read_dir(releases) else { return };
    for e in entries.flatten().filter(|e| e.file_name() != keep) {
        let path = e.path();
        let removed = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
        if let Err(err) = removed {
            log::warn!("removing the old MAKO release {}: {err}", path.display());
        }
    }
}

fn is_safe_name(n: &str) -> bool {
    !n.is_empty() && !n.starts_with('.') && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

// MAKO runs on 64-bit x86 Linux only (`supported`).
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod tests {
    use super::super::release::tests::{render, URL};
    use super::*;
    use crate::gfxmods::hash::sha256;
    use crate::net::FakeNet;
    use serde_json::json;
    use std::process::Command;

    fn archive(dir: &Path, version: &str, skip: Option<&str>) -> Vec<u8> {
        let src = dir.join(format!("src-{version}"));
        let files = [
            "bin/mako-launch",
            "bin/mako-cli",
            "lib/libmako-render.so",
            "lib/mako-fg/mako-fg-host",
            "lib/mako-fg/model/weights.bin",
            "share/mako-render/vulkan/implicit_layer.d/VkLayer_MAKO_render.json",
            "MAKO-Renderer-version.txt",
        ];
        for f in files.iter().filter(|f| Some(**f) != skip) {
            let p = src.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, version).unwrap();
            if f.starts_with("bin/") || f.ends_with("-host") {
                heronite_platform::fs::make_executable(&p).unwrap();
            }
        }
        let out = dir.join(format!("{version}.tar.xz"));
        assert!(Command::new("tar").arg("-cJf").arg(&out).arg("-C").arg(&src).arg(".").status().unwrap().success());
        fs::read(out).unwrap()
    }

    fn net(dir: &Path, versions: &[&str]) -> FakeNet {
        let mut net = FakeNet::online();
        let mut list = Vec::new();
        for v in versions {
            let bytes = archive(dir, v, None);
            list.push(render(v, Some(&sha256(&bytes))));
            net = net.with_file(&format!("https://x/MAKO-Renderer-v{v}-linux.tar.xz"), bytes);
        }
        net.with_json(URL, json!(list))
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn installs_the_release_and_ensure_then_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let net = net(dir.path(), &["5.5.0"]);
        assert_eq!(install_or_update(&paths, &net, &|| false).unwrap(), Updated::Installed("5.5.0".into()));
        let root = dir.path().join("data/tools/mako");
        assert_eq!(names(&root), ["bin", "current", "installed.json", "latest.json", "launcher-hdr.conf", "launcher.conf", "releases"]);
        assert_eq!(names(&root.join("releases")), ["render-v5.5.0"]);
        assert_eq!(fs::read_link(root.join("current")).unwrap(), Path::new("releases/render-v5.5.0"));
        assert_eq!(fs::read_to_string(launcher(&paths)).unwrap(), "5.5.0");
        assert_eq!(fs::read_to_string(root.join("launcher-hdr.conf")).unwrap(), "version=1\ndisable_hdr_exposure=0\n");
        let got = installed(&paths).unwrap();
        assert_eq!((got.version.as_str(), got.tag.as_str(), got.sha256.len()), ("5.5.0", "render-v5.5.0", 64));
        assert_eq!(update_available(&paths, &net, false).unwrap(), None);
        fs::remove_file(root.join("launcher.conf")).unwrap();
        let asked = net.requests().len();
        assert_eq!(ensure(&paths, &net, &|| false).unwrap(), launcher(&paths));
        assert_eq!(fs::read_to_string(root.join("launcher.conf")).unwrap(), "version=1\n");
        let own = super::super::live::launcher_in(&root);
        fs::write(&own, "an older one").unwrap();
        refresh(&paths).unwrap();
        assert!(fs::read_to_string(&own).unwrap().contains("--heronite-config"));
        assert_eq!(net.requests().len(), asked);
        assert_eq!(install_or_update(&paths, &net, &|| false).unwrap(), Updated::UpToDate("5.5.0".into()));
    }

    #[test]
    fn a_damaged_or_incomplete_download_leaves_the_installed_release() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        install_or_update(&paths, &net(dir.path(), &["5.5.0"]), &|| false).unwrap();
        let root = dir.path().join("data/tools/mako");
        let before = names(&root);

        let bad = FakeNet::online()
            .with_json(URL, json!([render("5.6.0", Some(&"0".repeat(64)))]))
            .with_file("https://x/MAKO-Renderer-v5.6.0-linux.tar.xz", archive(dir.path(), "5.6.0", None));
        latest(&paths, &bad, true).unwrap();
        let err = install_or_update(&paths, &bad, &|| false).unwrap_err();
        assert!(err.contains("checksum"), "{err}");

        let bytes = archive(dir.path(), "5.7.0", Some("lib/mako-fg/mako-fg-host"));
        let partial = FakeNet::online()
            .with_json(URL, json!([render("5.7.0", Some(&sha256(&bytes)))]))
            .with_file("https://x/MAKO-Renderer-v5.7.0-linux.tar.xz", bytes);
        latest(&paths, &partial, true).unwrap();
        let err = install_or_update(&paths, &partial, &|| false).unwrap_err();
        assert!(err.contains("mako-fg-host"), "{err}");

        let cancelled = net(dir.path(), &["5.8.0"]);
        latest(&paths, &cancelled, true).unwrap();
        assert_eq!(install_or_update(&paths, &cancelled, &|| true).unwrap_err(), CANCELLED);

        assert_eq!(names(&root), before, "no debris");
        assert_eq!(names(&root.join("releases")), ["render-v5.5.0"]);
        assert_eq!(installed(&paths).unwrap().version, "5.5.0");
        assert_eq!(fs::read_to_string(launcher(&paths)).unwrap(), "5.5.0");
    }
}
