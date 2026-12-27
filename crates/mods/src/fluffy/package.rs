//! Discover Fluffy options and their metadata in an extracted archive.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::Part;
use crate::fsutil::{entries, extension, find_ci};

#[derive(Debug)]
pub struct SourcePart {
    pub(crate) part: Part,
    pub(crate) preview: Option<PathBuf>,
    pub(crate) payload: Payload,
}

impl SourcePart {
    pub fn has_package_layout(&self) -> bool {
        matches!(self.payload, Payload::Relative { .. })
    }
}

#[derive(Debug)]
pub(crate) enum Payload {
    /// A screenshot without modinfo.ini does not specify where files go.
    Automatic,
    Relative {
        root: PathBuf,
        entries: Vec<String>,
    },
}

pub(super) fn preview_format(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "png" | "bmp" | "tga")
}

fn metadata(root: &Path, file: &str) -> std::io::Result<(Part, Option<String>)> {
    let mut source = Vec::new();
    fs::File::open(root.join(file))?.take(256 * 1024).read_to_end(&mut source)?;
    let text = crate::fomod::text::decode_text(&source);
    let mut part = Part::default();
    let mut screenshot = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with(['#', ';', '[']) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "name" => part.name = value.into(),
            "author" => part.author = Some(value.into()),
            "version" => part.version = Some(value.into()),
            "description" => part.description = Some(value.replace("\\n", "\n")),
            "homepage" if value.starts_with("https://") || value.starts_with("http://") => part.homepage = Some(value.into()),
            "category" => part.categories.push(value.into()),
            "addonfor" => part.addon_for = Some(value.into()),
            "nameasbundle" => part.bundle = Some(value.into()),
            "requirement" | "requires" => part.requirements.push(value.into()),
            "dummymod" => part.dummy = value.eq_ignore_ascii_case("true"),
            "menupriority" => part.menu_priority = value.parse().unwrap_or_default(),
            "screenshot" => screenshot = Some(value.to_string()),
            _ => {}
        }
    }
    Ok((part, screenshot))
}

fn preview_at(root: &Path, named: Option<&str>) -> Option<PathBuf> {
    named
        .into_iter()
        .chain(["screenshot.jpg", "screenshot.png"])
        .filter(|name| !name.contains(['/', '\\', ':']) && preview_format(&extension(name)))
        .find_map(|name| {
            let (actual, dir) = find_ci(root, name)?;
            let path = root.join(actual);
            (!dir && path.is_file()).then_some(path)
        })
}

fn metadata_roots(dir: &Path, depth: usize, found: &mut Vec<(PathBuf, String)>) {
    if let Some((name, false)) = find_ci(dir, "modinfo.ini") {
        found.push((dir.to_path_buf(), name));
    }
    if depth == 0 {
        return;
    }
    for (name, is_dir) in entries(dir) {
        if is_dir && !matches!(name.to_ascii_lowercase().as_str(), "natives" | "nativepc" | "reframework" | "pak_mods" | "fomod") {
            metadata_roots(&dir.join(name), depth - 1, found);
        }
    }
}

fn preview_only_root(root: &Path) -> Option<PathBuf> {
    let mut root = root.to_path_buf();
    for _ in 0..=6 {
        if preview_at(&root, None).is_some() {
            return Some(root);
        }
        let entries = entries(&root);
        let mut folders = entries.iter().filter(|(_, dir)| *dir);
        let (folder, _) = folders.next()?;
        if folders.next().is_some() || entries.iter().any(|(name, dir)| !dir && !name.to_ascii_lowercase().starts_with("readme")) {
            break;
        }
        if matches!(folder.to_ascii_lowercase().as_str(), "natives" | "reframework" | "nativepc" | "pak_mods") {
            break;
        }
        root.push(folder);
    }
    None
}

/// An archive can contain one mod, a wrapper, or several folders with
/// independent modinfo.ini files. Parts keep their own payloads and previews.
pub fn discover(archive: &Path, fallback_name: &str) -> std::io::Result<Vec<SourcePart>> {
    let mut roots = Vec::new();
    metadata_roots(archive, 6, &mut roots);
    if roots.is_empty() {
        if let Some(root) = preview_only_root(archive) {
            roots.push((root, String::new()));
        }
    }
    let mut parts = Vec::new();
    let mut has_package_content = false;
    for (root, file) in &roots {
        let (mut part, named) = if file.is_empty() { (Part::default(), None) } else { metadata(root, file)? };
        part.key = root
            .strip_prefix(archive)
            .expect("package root is under the archive")
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if part.name.is_empty() {
            part.name =
                if roots.len() == 1 { fallback_name.to_string() } else { root.file_name().unwrap_or_default().to_string_lossy().into() };
        }
        let preview = preview_at(root, named.as_deref());
        let payload = entries(root)
            .into_iter()
            .filter(|(name, is_dir)| {
                if *is_dir {
                    let path = root.join(name);
                    !roots.iter().any(|(other, _)| other.starts_with(&path)) && !name.eq_ignore_ascii_case("fomod")
                } else {
                    let lower = name.to_ascii_lowercase();
                    !lower.starts_with("readme")
                        && !matches!(lower.as_str(), "modinfo.ini" | "screenshot.jpg" | "screenshot.png")
                        && preview.as_ref().is_none_or(|path| path.file_name() != Some(name.as_ref()))
                }
            })
            .map(|(name, _)| name)
            .collect::<Vec<_>>();
        if !part.dummy && payload.is_empty() {
            if part.bundle.is_none() || preview.is_none() {
                continue;
            }
            // Fluffy shows bundled info-and-image folders alongside the
            // installable options, even without an explicit DummyMod flag.
            part.dummy = true;
        } else {
            has_package_content = true;
        }
        part.enabled = roots.len() == 1 && part.addon_for.is_none() && part.bundle.is_none() && !part.dummy;
        let payload = if file.is_empty() { Payload::Automatic } else { Payload::Relative { root: root.clone(), entries: payload } };
        parts.push(SourcePart { part, preview, payload });
    }
    if !roots.is_empty() && !has_package_content {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "The Fluffy package has no installable files"));
    }
    Ok(parts)
}
