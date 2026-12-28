use super::{Build, Import, Installer, Plan, Provider};
use crate::install::{
    place::{components, resolve, Placer, Transfer},
    scan,
};
use crate::{games::Profile, CopyRule, ModSource, Package};
use heronite_i18n::tr;
use heronite_installer::engine::CANCELLED;
use std::{path::Path, sync::atomic::Ordering};

use super::Zip;
use crate::{
    games::Kind,
    install::{InstallCtx, Staged},
    layout,
};
use std::{path::PathBuf, sync::atomic::AtomicBool};

impl Installer for Zip {
    type Recipe = Option<Vec<CopyRule>>;
    fn inspect(&self, _: &Import<'_>) -> Result<Option<Plan>, String> {
        Ok(Some(Plan::Auto))
    }

    fn build(&self, job: Build<'_>, entry: &mut Package, rules: Self::Recipe) -> Result<scan::Scan, String> {
        let Build { ctx, staged, into, seeds, cancel } = job;
        Self::place(ctx, staged, rules, entry, into, seeds, cancel)?;
        entry.components = None;
        entry.provider = Some(if entry.fomod.is_some() { Provider::Fomod } else { Provider::Zip });
        let exe_dirs = ctx.game_dir.map(scan::exe_dirs).unwrap_or_default();
        let found = scan(into, (ctx.profile.kind == Kind::Bethesda).then_some(ctx.profile.mod_root.as_str()), &exe_dirs);
        // A manifest-only Thunderstore package still owns dependencies.
        if found.files == 0 && !matches!(entry.source, ModSource::Thunderstore { .. }) {
            return Err(tr!("The archive has no files to install").to_string());
        }
        Ok(found)
    }
}

impl Zip {
    pub fn configurable(package: &Package) -> bool {
        !matches!(package.source, ModSource::Thunderstore { .. })
            && package.fomod.is_none()
            && package
                .provider
                .map_or(package.components.is_none() || package.install_folder.is_some(), |provider| provider == Provider::Zip)
            && package.archive.as_deref().is_some_and(|path| Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip")))
    }
    pub(super) fn place(
        ctx: &InstallCtx,
        staged: &Staged,
        plan: Option<Vec<CopyRule>>,
        entry: &Package,
        into: &Path,
        seeds: Vec<PathBuf>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let (src_root, rules, mode) = match plan {
            None => {
                let rules = Self::rules(&staged.root, ctx.profile, ctx.game_dir, entry);
                (staged.root.as_path(), rules, if staged.owned { Transfer::Move } else { Transfer::Copy })
            }
            Some(rules) => {
                let root = staged.fomod.as_deref().unwrap_or(&staged.root);
                let rules =
                    rules.into_iter().map(|r| CopyRule { destination: join_root(&ctx.profile.mod_root, &r.destination), ..r }).collect();
                (root, rules, if staged.owned { Transfer::Link } else { Transfer::Copy })
            }
        };
        let mut jobs = rules;
        jobs.sort_by_key(|j| j.priority);
        let mut placer = Placer::new(into, seeds, mode, cancel);
        for job in &jobs {
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.to_string());
            }
            let Some((src, is_dir)) = resolve(src_root, &job.source)? else {
                log::info!("mods: skipping {}: not in the archive", job.source);
                continue;
            };
            let mut dest = components(&job.destination)?;
            let names_the_file = job.destination.is_empty() || job.destination.ends_with(['/', '\\']);
            if !is_dir && names_the_file {
                dest.push(src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            }
            placer.place(&src, is_dir, &dest)?;
        }
        Ok(())
    }

    fn rules(root: &Path, profile: &Profile, game: Option<&Path>, package: &Package) -> Vec<CopyRule> {
        match package.install_folder.as_deref() {
            Some(folder) => layout::custom(root, profile, game, folder),
            None => {
                let mut rules = layout::auto(root, profile, game, &package.source);
                super::prepare_automatic(profile, package, &mut rules);
                rules
            }
        }
    }
}

fn join_root(mod_root: &str, destination: &str) -> String {
    let dest = destination.trim_start_matches(['/', '\\']);
    match (mod_root.is_empty(), dest.is_empty()) {
        (true, _) => dest.to_string(),
        (false, true) => format!("{mod_root}/"),
        (false, false) => format!("{mod_root}/{dest}"),
    }
}
