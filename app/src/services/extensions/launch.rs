//! The launch hook: before a game starts, the extensions with `launch.hook`
//! or `launch.veto` are asked (`onBeforeLaunch`). One may stop the launch;
//! the others add environment variables to the game's process.
//!
//! It runs on the launcher's session thread (`services/mods/launch.rs` is
//! the `heronite_launch::GameMods` it hangs from), never the UI thread, so
//! it reads what it needs from a process-wide slot the service keeps
//! ([`set_state`]) instead of the entity. A launch is instant when no
//! installed extension has the permission.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use heronite_ext::{BeforeLaunch, ExtManager};
use heronite_i18n::tr;

use super::InstalledExtSummary;

#[derive(Default)]
struct HookState {
    manager: Option<Arc<ExtManager>>,
    /// Display names, by id, of the enabled extensions that have the hook.
    hooked: BTreeMap<String, String>,
}

static STATE: RwLock<Option<HookState>> = RwLock::new(None);

/// Keeps what the hook needs: the manager and which enabled extensions have
/// `launch.hook` or `launch.veto`.
pub(super) fn set_state(manager: Option<Arc<ExtManager>>, installed: &[InstalledExtSummary]) {
    let hooked = installed
        .iter()
        .filter(|e| e.enabled() && e.error.is_none() && e.stopped().is_none())
        .filter(|e| e.manifest.as_ref().is_some_and(|m| m.permissions.launch.hook || m.permissions.launch.veto))
        .map(|e| (e.id.clone(), e.name().to_owned()))
        .collect();
    *STATE.write().unwrap_or_else(|e| e.into_inner()) = Some(HookState { manager, hooked });
}

/// What the extensions ask of a game about to start.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LaunchHook {
    /// Variables to add to the game's process (already checked by the manager).
    pub env: Vec<(String, String)>,
}

/// Asks the extensions about the game `app_name` of `runner`. `Err(message)`:
/// one stopped the launch (the message is for the user). Blocking: the
/// launcher's session thread, never the UI thread.
pub fn before_launch(runner: &str, app_name: &str) -> Result<LaunchHook, String> {
    let (manager, names) = {
        let state = STATE.read().unwrap_or_else(|e| e.into_inner());
        match state.as_ref() {
            Some(HookState { manager: Some(manager), hooked }) if !hooked.is_empty() => (manager.clone(), hooked.clone()),
            _ => return Ok(LaunchHook::default()),
        }
    };
    outcome(manager.before_launch(&format!("{runner}_{app_name}")), &names)
}

/// What the extensions answered, as the launch needs it.
fn outcome(answer: BeforeLaunch, names: &BTreeMap<String, String>) -> Result<LaunchHook, String> {
    for (id, result) in &answer.ran {
        if let Err(e) = result {
            log::info!("extension {id}: before launch: {e}");
        }
    }
    if let Some((id, reason)) = answer.cancelled {
        let name = names.get(&id).cloned().unwrap_or(id);
        log::info!("extension {name} stopped a launch: {reason}");
        return Err(tr!("{extension} stopped the launch: {reason}", extension = name, reason));
    }
    Ok(LaunchHook { env: answer.env.into_iter().collect() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_veto_names_the_extension_and_why() {
        let names = BTreeMap::from([("parental".to_owned(), "Parental guard".to_owned())]);
        let answer = BeforeLaunch { cancelled: Some(("parental".into(), "it is past bedtime".into())), ..Default::default() };
        assert_eq!(outcome(answer, &names), Err("Parental guard stopped the launch: it is past bedtime".to_owned()));
    }

    #[test]
    fn variables_go_to_the_game_in_order() {
        let answer = BeforeLaunch {
            env: BTreeMap::from([("B_VAR".to_owned(), "2".to_owned()), ("A_VAR".to_owned(), "1".to_owned())]),
            ..Default::default()
        };
        let hook = outcome(answer, &BTreeMap::new()).unwrap();
        assert_eq!(hook.env, [("A_VAR".to_owned(), "1".to_owned()), ("B_VAR".to_owned(), "2".to_owned())]);
    }

    #[test]
    fn nothing_is_asked_without_a_hook() {
        set_state(None, &[]);
        assert_eq!(before_launch("sideload", "x"), Ok(LaunchHook::default()));
    }
}
