//! Which installed recomps have a newer version.

use crate::{Build, Catalog, File, Installed, Recomp};

/// The build that replaces `installed`: the one its own catalogue offers now for the same system,
/// when it is another version than the one there and the one listed when it was downloaded. A catalogue that takes a release back offers the one before it.
pub fn of<'a>(installed: &Installed, catalog: &'a Catalog) -> Option<(&'a Recomp, &'a Build)> {
    if installed.version.is_empty() {
        // Brought from a launcher that does not know it either: a build of the player's own.
        return None;
    }
    let recomp = catalog.find(&installed.from)?;
    let build = recomp.builds.iter().find(|b| b.source == installed.from.source && b.os == installed.os)?;
    let replaced = match &build.file {
        // The same version with another file: the project built it again.
        File::Known { sha256, .. } => !installed.sha256.is_empty() && *sha256 != installed.sha256,
        _ => false,
    };
    let newer = build.version != installed.version && build.version != installed.listed;
    (newer || replaced).then_some((recomp, build))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Os, Ref, Source};

    #[test]
    fn an_update_is_another_version_of_the_same_build() {
        let from = Ref { source: Source::RecompLauncher, id: "soh".into() };
        let build = |source, os, version: &str, sha: &str| Build {
            source,
            os,
            version: version.into(),
            file: File::Known { name: "a".into(), url: "https://x".into(), sha256: sha.into() },
        };
        let catalog = Catalog {
            recomps: vec![Recomp {
                refs: vec![from.clone(), Ref { source: Source::Quiver, id: "q".into() }],
                builds: vec![
                    build(Source::RecompLauncher, Os::Linux, "v2", "b"),
                    build(Source::Quiver, Os::Linux, "v1", "a"),
                    build(Source::RecompLauncher, Os::Windows, "v3", "c"),
                ],
                ..Default::default()
            }],
        };
        let installed = |source, id: &str, os, version: &str, sha: &str| Installed {
            app_name: "g".into(),
            from: Ref { source, id: id.into() },
            name: "G".into(),
            repo: String::new(),
            os,
            version: version.into(),
            listed: String::new(),
            file: String::new(),
            sha256: sha.into(),
            folder: "/r".into(),
            program: "/r/g".into(),
            installed: true,
            wine: false,
            offered: String::new(),
            brought: None,
            broken: false,
            rest: Default::default(),
        };
        let update = |i: Installed| of(&i, &catalog).map(|(_, b)| b.version.as_str());
        let rl = Source::RecompLauncher;
        assert_eq!(update(installed(rl, "soh", Os::Linux, "v1", "a")), Some("v2"));
        assert_eq!(update(installed(rl, "soh", Os::Linux, "v2", "b")), None);
        assert_eq!(update(installed(rl, "soh", Os::Linux, "v2", "old")), Some("v2"), "built again");
        assert_eq!(update(installed(rl, "soh", Os::Linux, "v2", "")), None);
        assert_eq!(update(installed(rl, "soh", Os::Linux, "", "")), None);
        assert_eq!(update(installed(rl, "soh", Os::Windows, "v3", "c")), None);
        // Quiver waits before it verifies a release: that is no reason to offer the other's.
        assert_eq!(update(installed(Source::Quiver, "q", Os::Linux, "v1", "a")), None);
        // The list of Quiver was older than the release it gave.
        let quiver = installed(Source::Quiver, "q", Os::Linux, "v2", "a");
        assert_eq!(update(quiver.clone()), Some("v1"));
        assert_eq!(update(Installed { listed: "v1".into(), ..quiver.clone() }), None);
        assert_eq!(update(Installed { listed: "v0".into(), ..quiver }), Some("v1"));
        assert_eq!(update(installed(rl, "gone", Os::Linux, "v1", "a")), None);
    }
}
