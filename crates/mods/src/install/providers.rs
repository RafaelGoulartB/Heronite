//! Providers inspect staged downloads. Only the core commits the resulting
//! plan, updates the package registry and assigns permanent layer slots.
mod fluffy;
mod zip;

use super::{scan, InstallCtx, Staged};
use crate::{
    fluffy::{loose, paks, SourcePart},
    games::Profile,
    CopyRule, Package,
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    Zip,
    Fluffy,
    Fomod,
}

pub struct Import<'a> {
    pub staged: &'a Staged,
    pub package: &'a Package,
    pub steam_id: Option<&'a str>,
    pub title: &'a str,
}

/// What goes where.
pub enum Plan {
    /// [`crate::layout::auto`] decides.
    Auto,
    /// The FOMOD wizard's result: sources relative to [`Staged::fomod`],
    /// destinations relative to the mod root of the game (`Data`).
    Rules(Vec<CopyRule>),
    /// Independent, game-relative file trees from a Fluffy package.
    Fluffy(Vec<SourcePart>),
}

pub(super) struct Build<'a> {
    pub ctx: &'a InstallCtx<'a>,
    pub staged: &'a Staged,
    pub into: &'a Path,
    pub seeds: Vec<PathBuf>,
    pub cancel: &'a AtomicBool,
}

/// The FOMOD wizard runs before detection. A malformed recognized package
/// must not fall through to an unrelated provider.
trait Installer {
    type Recipe;
    fn inspect(&self, input: &Import<'_>) -> Result<Option<Plan>, String>;
    fn build(&self, job: Build<'_>, entry: &mut Package, recipe: Self::Recipe) -> Result<scan::Scan, String>;
}

pub struct Zip;
pub struct Fluffy;

impl Plan {
    pub(super) fn build(self, job: Build<'_>, entry: &mut Package, previous: Option<&Package>) -> Result<scan::Scan, String> {
        match self {
            Self::Auto => Zip.build(job, entry, None),
            Self::Rules(rules) => Zip.build(job, entry, Some(rules)),
            // A legacy flat install has no record of its selected options.
            Self::Fluffy(parts)
                if previous.is_some_and(|old| old.components.is_none())
                    && parts.iter().filter(|part| !part.part.dummy).take(2).count() != 1 =>
            {
                Zip.build(job, entry, None)
            }
            Self::Fluffy(parts) => Fluffy.build(job, entry, parts),
        }
    }
}

/// Run any game-specific layout adjustments after generic archive recognition.
fn prepare_automatic(profile: &Profile, package: &Package, rules: &mut [CopyRule]) {
    Fluffy::prepare_automatic(profile, package, rules);
}

pub fn inspect(input: Import<'_>) -> Result<Plan, String> {
    if let Some(plan) = Fluffy.inspect(&input)? {
        return Ok(plan);
    }
    Ok(Zip.inspect(&input)?.expect("generic archives are the fallback"))
}

/// Fluffy also handles bare PAKs in otherwise generic game-relative layers.
/// Both deployment and conflict reporting resolve from this exact order.
pub(crate) fn planner<'a>(
    known: Option<&crate::games::KnownGame>,
    loose: loose::Layout,
    enabled: &'a [crate::layers::Layer<'a>],
    force_directory: bool,
) -> impl crate::deployment::Planner + 'a {
    paks::Setup { loose, layout: known.and_then(|g| g.paks), enabled, force_directory }
}
