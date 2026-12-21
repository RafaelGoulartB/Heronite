//! What a game of a store client needs in the client's Wine prefix, put in the first time the game
//! starts there (see [`crate::first_launch`]).

use crate::plan::FirstLaunch;

/// What a game needs.
struct Fix {
    /// The game's app name (`<client>_<id>`, see `heronite_clients::collection::app_name`).
    app_name: &'static str,
    winetricks: &'static [&'static str],
    /// Files the game built without the fix, deleted once it is in (see
    /// [`FirstLaunch::stale_files`]).
    stale_files: &'static [&'static str],
}

const FIXES: &[Fix] = &[
    // StarCraft II compiles the shaders of custom (Arcade) map models with D3DCompiler. Wine's own
    // compilers fail on them (dxvk#5616) and the models are solid red; the broken shaders stay in
    // the game's cache.
    Fix {
        app_name: "battlenet_s2",
        winetricks: &["d3dcompiler_42", "d3dcompiler_43", "d3dcompiler_47"],
        stale_files: &["ProgramData/Blizzard Entertainment/StarCraft II/Versions/Shaders*/userCache.bin"],
    },
];

/// The first-launch setup of the client's game `app_name` under Wine; `None` when it needs nothing.
pub(crate) fn first_launch(app_name: &str, install_path: &str) -> Option<FirstLaunch> {
    let fix = FIXES.iter().find(|f| f.app_name == app_name)?;
    let owned = |list: &[&str]| list.iter().map(|s| s.to_string()).collect();
    Some(FirstLaunch {
        runner: RUNNER.into(),
        app_name: app_name.to_string(),
        install_path: install_path.to_string(),
        platform: "Windows".into(),
        winetricks: owned(fix.winetricks),
        stale_files: owned(fix.stale_files),
        ..Default::default()
    })
}

/// [`FirstLaunch::runner`] of a client's game: the client sets the game up itself, only the fixes
/// run.
pub(crate) const RUNNER: &str = "client";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starcraft_ii_gets_microsofts_shader_compilers_and_a_fresh_shader_cache() {
        let fl = first_launch("battlenet_s2", "/games/sc2").unwrap();
        assert_eq!(fl.runner, RUNNER);
        assert_eq!((fl.app_name.as_str(), fl.install_path.as_str()), ("battlenet_s2", "/games/sc2"));
        assert_eq!(fl.winetricks, ["d3dcompiler_42", "d3dcompiler_43", "d3dcompiler_47"]);
        assert_eq!(fl.stale_files, ["ProgramData/Blizzard Entertainment/StarCraft II/Versions/Shaders*/userCache.bin"]);
        assert!(fl.run_in_prefix.is_empty() && fl.post_install.is_empty());
    }

    #[test]
    fn other_games_of_the_clients_need_nothing() {
        for app in ["battlenet_wow", "battlenet_s1", "ea_s2", "s2", "battlenet_s2x"] {
            assert_eq!(first_launch(app, ""), None, "{app}");
        }
    }
}
