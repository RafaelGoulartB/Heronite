use super::{Build, Import, Installer, Plan, Provider};
use crate::install::{
    place::{components, resolve, Placer, Transfer},
    scan,
};
use crate::{games::Profile, CopyRule, ModSource, Package};
use heronite_i18n::tr;
use heronite_installer::engine::CANCELLED;
use std::{path::Path, sync::atomic::Ordering};

use super::{Fluffy, Zip};
use crate::{
    fluffy::{self, Payload, SourcePart},
    fsutil::extension,
};
use std::fs;

impl Fluffy {
    // Bare archives have no modinfo. Keep top-level PAKs available to
    // the launch-time allocator even with an inherited ZIP subdirectory.
    pub(super) fn prepare_automatic(profile: &Profile, package: &Package, rules: &mut [CopyRule]) {
        if profile.paks.is_none() || !fluffy::paks::automatic(package) {
            return;
        }
        for rule in rules {
            let name = rule.source.rsplit('/').next().unwrap_or_default();
            if !rule.is_folder && fluffy::paks::is_pak(name) {
                rule.destination = name.to_owned();
            }
        }
    }
}

impl Installer for Fluffy {
    type Recipe = Vec<SourcePart>;
    fn inspect(&self, input: &Import<'_>) -> Result<Option<Plan>, String> {
        if !fluffy::supported(input.steam_id, input.title) || matches!(input.package.source, ModSource::Thunderstore { .. }) {
            return Ok(None);
        }
        let parts = fluffy::discover(&input.staged.root, &input.package.name)
            .map_err(|error| tr!("Could not read the Fluffy package: {error}", error = error).to_string())?;
        if parts.is_empty() {
            return Ok(None);
        }
        if input.package.install_folder.is_some() && parts.iter().any(fluffy::SourcePart::has_package_layout) {
            return Err(tr!("This mod has its own installer layout. Use the default install folder for this archive.").to_string());
        }
        Ok(Some(Plan::Fluffy(parts)))
    }

    fn build(&self, job: Build<'_>, entry: &mut Package, sources: Self::Recipe) -> Result<scan::Scan, String> {
        let Build { ctx, staged, into, mut seeds, cancel } = job;
        entry.provider = Some(if sources.iter().any(SourcePart::has_package_layout) { Provider::Fluffy } else { Provider::Zip });
        let exe_dirs = ctx.game_dir.map(scan::exe_dirs).unwrap_or_default();
        let mut parts = Vec::new();
        let mut total = scan::Scan::default();
        for (index, SourcePart { mut part, payload, preview }) in sources.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.to_string());
            }
            let dir = fluffy::part_dir(into, index);
            fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            if let Some(preview) = preview {
                if let Err(error) = copy_preview(&preview, &dir, &mut part) {
                    log::warn!("mods: couldn't import the preview of {}: {error}", part.name);
                }
            }
            if !part.dummy {
                let files = dir.join("files");
                fs::create_dir(&files).map_err(|e| format!("{}: {e}", files.display()))?;
                match payload {
                    Payload::Automatic => Zip::place(ctx, staged, None, entry, &files, seeds.clone(), cancel)?,
                    Payload::Relative { root, entries } => {
                        let mut placer = Placer::new(&files, seeds.clone(), Transfer::Copy, cancel);
                        for name in entries {
                            let Some((source, is_dir)) = resolve(&root, &name)? else { continue };
                            placer.place(&source, is_dir, &components(&name)?)?;
                        }
                    }
                }
                let found = scan(&files, None, &exe_dirs);
                if found.files == 0 {
                    return Err(tr!("The Fluffy mod {name} has no files to install", name = part.name.clone()));
                }
                part.dll_overrides = found.dll_overrides;
                total.files += found.files;
                total.size += found.size;
                seeds.push(files);
            }
            parts.push(part);
        }
        if let [part] = parts.as_slice() {
            if matches!(entry.source, ModSource::File) && entry.id.is_empty() && entry.components.is_none() {
                entry.name.clone_from(&part.name);
            }
            entry.author = entry.author.take().or_else(|| part.author.clone());
            entry.summary = entry.summary.take().or_else(|| part.description.clone());
            entry.version = entry.version.take().or_else(|| part.version.clone());
        }
        entry.components = Some(parts);
        Ok(total)
    }
}

fn copy_preview(source: &Path, dir: &Path, part: &mut fluffy::Part) -> image::ImageResult<()> {
    if source.metadata()?.len() > 16 * 1024 * 1024 {
        return Ok(());
    }
    let mut ext = extension(source.to_str().unwrap_or_default());
    if ext == "tga" {
        let mut reader = image::ImageReader::open(source)?;
        reader.set_format(image::ImageFormat::Tga);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(48 * 1024 * 1024);
        reader.limits(limits);
        reader.decode()?.save(dir.join("preview.png"))?;
        ext = "png".into();
    } else {
        fs::copy(source, dir.join(format!("preview.{ext}")))?;
    }
    part.screenshot = Some(ext);
    Ok(())
}
