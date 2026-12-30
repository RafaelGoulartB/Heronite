//! Libraries available on this PC and the account to read on a shared PC.

use gpui_kit::*;
use heronite_data::launchers::Launcher;
use heronite_import::galaxy::Accounts;
use heronite_import::{Found, Include};

use super::{home, include, offered_elsewhere, read_counts, LauncherImports};

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub launcher: Launcher,
    pub games: usize,
    pub flatpak: bool,
    /// It holds its library open (Playnite while it runs): its games are read once it is closed.
    pub in_use: bool,
    pub galaxy: Option<Accounts>,
}

pub(super) fn read_error(launcher: Launcher, error: anyhow::Error) -> String {
    log::warn!("Reading {}'s library: {error:#}", launcher.name());
    if launcher == Launcher::Galaxy {
        return heronite_i18n::tr!("Could not read the GOG Galaxy library. Close Galaxy and try again.").into();
    }
    format!("{error:#}")
}

/// A running sync can see a different library than the last settings
/// scan, particularly after Galaxy signs in to another account.
pub(super) enum ImportError {
    Missing,
    Read(String),
    ChooseAccount(Summary),
    Sync(String),
}

impl Summary {
    pub(super) fn new(found: &Found, include: Include) -> Self {
        Self {
            launcher: found.launcher,
            // Show the full Galaxy library even before either filter is turned on.
            games: if found.galaxy.is_some() { found.games.len() } else { found.count(include) },
            flatpak: found.flatpak,
            in_use: found.in_use,
            galaxy: found.galaxy.clone(),
        }
    }
}

impl LauncherImports {
    /// Looks for the launchers again (the Settings section shows).
    pub fn look(&mut self, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        let prefs = self.prefs.clone();
        let user = prefs.galaxy_user;
        cx.spawn(async move |this, cx| {
            let (found, counts, galaxy_error) = cx
                .background_spawn(async move {
                    let mut found = Vec::new();
                    let mut galaxy_error = None;
                    let home = home();
                    for &launcher in Launcher::here() {
                        let f = match heronite_import::detect_one(launcher, &home, &paths, user) {
                            Ok(Some(f)) => f,
                            Ok(None) => continue,
                            Err(e) => {
                                let message = read_error(launcher, e);
                                if launcher == Launcher::Galaxy {
                                    galaxy_error = Some(message);
                                }
                                continue;
                            }
                        };
                        found.push(Summary::new(&f, include(&prefs, launcher)));
                    }
                    (found, read_counts(&paths), galaxy_error)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.prefs.galaxy_user != user {
                    return;
                }
                this.found = Some(found);
                this.galaxy_error = galaxy_error;
                (this.in_collection, this.removable) = counts;
                this.find_duplicates(false, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The launchers found that have games and are not imported yet, to offer outside Settings ([`offered_elsewhere`]).
    pub fn offers(&self) -> Vec<Summary> {
        self.found
            .iter()
            .flatten()
            .filter(|s| offered_elsewhere(s.launcher) && s.games > 0 && !self.prefs.enabled.contains(&s.launcher))
            .cloned()
            .collect()
    }

    pub fn summary(&self, launcher: Launcher) -> Option<&Summary> {
        self.found.iter().flatten().find(|s| s.launcher == launcher)
    }

    pub fn galaxy_accounts(&self) -> Option<&Accounts> {
        self.summary(Launcher::Galaxy)?.galaxy.as_ref()
    }

    pub fn select_galaxy_user(&mut self, user: i64, cx: &mut Context<Self>) {
        let Some(accounts) = self.galaxy_accounts() else { return };
        if self.busy.contains(&Launcher::Galaxy) || !accounts.available.contains(&user) || accounts.selected == Some(user) {
            return;
        }
        self.prefs.galaxy_user = Some(user);
        self.errors.remove(&Launcher::Galaxy);
        self.save(cx);
        self.found = None;
        self.look(cx);
        if self.prefs.enabled.contains(&Launcher::Galaxy) {
            self.import(Launcher::Galaxy, cx);
        }
        cx.notify();
    }

    /// A library that was absent on the last scan may be back by the time
    /// a scheduled sync runs or the user clicks Bring in now.
    pub(super) fn record_detection(&mut self, summary: Summary) {
        if summary.launcher == Launcher::Galaxy {
            self.galaxy_error = None;
        }
        let Some(found) = self.found.as_mut() else { return };
        if let Some(old) = found.iter_mut().find(|s| s.launcher == summary.launcher) {
            *old = summary;
        } else {
            found.push(summary);
        }
    }

    pub(super) fn failed_import(&mut self, launcher: Launcher, error: ImportError) {
        if launcher == Launcher::Galaxy {
            self.errors.remove(&launcher);
            if matches!(error, ImportError::Missing | ImportError::Read(_)) {
                if let Some(found) = &mut self.found {
                    found.retain(|s| s.launcher != launcher);
                }
                self.galaxy_error = match error {
                    ImportError::Read(message) => Some(message),
                    _ => None,
                };
                return;
            }
        }
        let message = match error {
            ImportError::ChooseAccount(summary) => {
                self.record_detection(summary);
                return;
            }
            ImportError::Missing => heronite_i18n::tr!("Not found on this PC").to_string(),
            ImportError::Read(message) | ImportError::Sync(message) => message,
        };
        log::warn!("Importing from {}: {message}", launcher.name());
        self.errors.insert(launcher, message);
    }
}
