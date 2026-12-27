//! `HERONITE_DEBUG_RECOMP_JOBS=<key>:<state>[,...]` (`recomplauncher:shipwright:downloading`):
//! downloads shown without running any, for screenshots. States: `starting`, `downloading` (43%),
//! `unpacking`, `failed`, `update` (a new version of an installed one, nothing running).

use heronite_recomp::Progress;

use super::{Job, JobState, Recomps};

pub(super) fn jobs(service: &mut Recomps) {
    let Some(list) = crate::env::value("HERONITE_DEBUG_RECOMP_JOBS") else { return };
    let Some(catalog) = service.catalog.clone() else { return };
    for (key, state) in list.split(',').filter_map(|j| j.trim().rsplit_once(':')) {
        let Some(recomp) = catalog.by_key(key).cloned() else { continue };
        let Some(build) = recomp.builds_here(super::wine()).next().cloned() else { continue };
        let installed = service.installed_of(&recomp).map(|i| i.app_name.clone());
        if state == "update" {
            service.updates.extend(installed.map(|app| (app, (recomp, build))));
            continue;
        }
        let progress = match state {
            "downloading" => Some(Progress::Downloading { received: 51_000_000, total: Some(118_000_000) }),
            "unpacking" => Some(Progress::Unpacking),
            _ => None,
        };
        let state = match state {
            "failed" => JobState::Failed("The download failed: connection closed after 51000000 of 118000000 bytes".into()),
            _ => JobState::Running { progress, cancel: Default::default() },
        };
        service.jobs.insert(recomp.key(), Job { updates: installed.is_some(), recomp, build, state });
    }
}
