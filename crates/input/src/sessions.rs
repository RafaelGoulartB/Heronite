//! Which profile each controller has now: the newest running game's, or the
//! one for all games.
use anyhow::{anyhow, ensure, Result};
use heronite_data::AppPaths;
use std::{
    sync::{mpsc, Mutex, MutexGuard},
    time::Duration,
};

use super::{bus, connect, Bus, Device, Preferences, Profile, Service, Settings};

// The newest running game with a profile for a pad wins, even if games exit
// out of order.
#[derive(Clone, Default)]
struct Sessions {
    games: Vec<String>,
    /// Controllers and the game whose profile they do not use.
    paused: Vec<(String, String)>,
}

impl Sessions {
    fn pauses(&self, id: &str, game: &str) -> bool {
        self.paused.iter().any(|(pad, key)| pad == id && key == game)
    }

    fn selected<'a>(&self, id: &str, prefs: &'a Preferences) -> Option<&'a Profile> {
        let playing = self.games.iter().rev().filter(|game| !self.pauses(id, game));
        playing.filter_map(|game| prefs.profiles.get(game)).next().or_else(|| prefs.profiles.get(""))
    }
}

/// What runs now. Held only to read or change it: a game that starts never
/// waits here for a password or for InputPlumber.
static ACTIVE: Mutex<Sessions> = Mutex::new(Sessions { games: vec![], paused: vec![] });
fn active() -> MutexGuard<'static, Sessions> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// One change of the settings and of InputPlumber at a time. Taken before
/// reading [`ACTIVE`], so the last one to run always applies what is true then.
static APPLYING: Mutex<()> = Mutex::new(());
pub(crate) fn applying() -> MutexGuard<'static, ()> {
    APPLYING.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn manage(app: &AppPaths, on: bool) -> Result<()> {
    let _lock = applying();
    let mut settings = Settings::read(app)?;
    connect()?.manage(on)?;
    settings.manage = on;
    settings.save(app)
}

/// `None` removes the profile. So does an empty one for all games, which changes nothing.
pub fn save(app: &AppPaths, id: &str, scope: String, profile: Option<Profile>) -> Result<()> {
    let _lock = applying();
    let mut sessions = active().clone();
    let mut settings = Settings::read(app)?;
    let profile = profile.filter(|p| !scope.is_empty() || *p != Profile::default());
    let previous = settings.put(id, &scope, profile);
    // Preparing another game's layout must never interrupt a running game
    // or resume a profile the user paused from the overlay.
    if !scope.is_empty() && (!sessions.games.contains(&scope) || sessions.pauses(id, &scope)) {
        return settings.save(app);
    }
    let bus = connect()?;
    let service = bus.read()?;
    if !service.silent {
        // The end of a game could not undo its layout without a password.
        if !scope.is_empty() {
            return settings.save(app);
        }
        sessions = Sessions::default();
    }
    let device = service.devices.iter().find(|d| d.id == id).ok_or_else(|| anyhow!("{}", heronite_i18n::tr!("Controller disconnected")))?;
    if let Err(e) = sync_one(app, &sessions, &bus, &service, device, &mut settings, true) {
        settings.put(id, &scope, previous);
        settings.save(app)?;
        return Err(e);
    }
    Ok(())
}

impl Settings {
    /// Sets or removes a profile and gives the one it replaces.
    fn put(&mut self, id: &str, scope: &str, profile: Option<Profile>) -> Option<Profile> {
        let profiles = &mut self.devices.entry(id.into()).or_default().profiles;
        match profile {
            Some(profile) => profiles.insert(scope.into(), profile),
            None => profiles.remove(scope),
        }
    }
}

/// How the profiles Heronite loads are named.
const TAG: &str = "Heronite · ";

impl Preferences {
    /// Any profile of ours: a change that failed halfway may have left the one before.
    pub(crate) fn owns(&self, d: &Device) -> bool {
        !self.applied.is_empty() && d.profile.starts_with(TAG)
    }
}

fn sync_one(
    app: &AppPaths,
    sessions: &Sessions,
    bus: &Bus,
    service: &Service,
    d: &Device,
    settings: &mut Settings,
    explicit: bool,
) -> Result<()> {
    let Some(before) = settings.devices.get(&d.id).cloned() else { return Ok(()) };
    let profile = sessions.selected(&d.id, &before);
    let owned = before.owns(d);
    let tag =
        profile.map(|p| Ok::<_, anyhow::Error>(format!("{TAG}{}", &bus::fingerprint(&serde_json::to_string(p)?)[..10]))).transpose()?;
    if (profile.is_none() && !owned) || (owned && tag.as_ref() == Some(&d.profile)) {
        return if explicit { settings.save(app) } else { Ok(()) };
    }
    let current = bus.original(d)?;
    if !owned && !explicit && !before.applied.is_empty() && d.profile != "Default" {
        // The daemon may recreate the original profile on reconnect. Any
        // other custom profile belongs to another manager.
        if before.original.as_ref().is_none_or(|o| o.yaml != current.yaml || !bus::same(&o.targets, &current.targets)) {
            return Ok(());
        }
    }
    let original = if owned { before.original.clone().ok_or_else(|| anyhow!("Missing original profile"))? } else { current.clone() };
    let (doc, targets) = match (profile, &tag) {
        (Some(profile), Some(tag)) => {
            ensure!(!d.targets.is_empty(), "InputPlumber: no target");
            original.render(profile, tag, &service.outputs)?
        }
        _ => (original.yaml.clone(), original.targets.clone()),
    };
    // Journal the original before mutating the system. Recovery on the next
    // launch can then unwind even an interrupted game.
    let journal = |settings: &mut Settings, original, applied: &str| {
        let p = settings.devices.entry(d.id.clone()).or_default();
        p.original = original;
        p.applied = applied.to_owned();
        settings.save(app)
    };
    journal(settings, Some(original), tag.as_deref().unwrap_or(&before.applied))?;
    if let Err(e) = bus.apply(d, &doc, &targets) {
        match bus.undo(d, &doc, &current) {
            Ok(()) => journal(settings, before.original.clone(), &before.applied)?,
            // The journal is what puts the original back later.
            Err(undo) => log::error!("Controller restore: {undo}"),
        }
        return Err(e);
    }
    if tag.is_none() {
        journal(settings, None, "")?;
    }
    Ok(())
}

fn sync(app: &AppPaths, enable: bool) -> Result<()> {
    if !Settings::path(app).is_file() {
        return Ok(());
    }
    let _lock = applying();
    let sessions = active().clone();
    let mut settings = Settings::read(app)?;
    let Some(bus) = Bus::connect(bus::AUTOMATIC)? else { return Ok(()) };
    let mut service = bus.read()?;
    if !service.silent {
        // A password dialog over a game that starts, or on every reconnect,
        // is worse than waiting: Settings offers to allow it once.
        log::info!("Controller profiles wait: InputPlumber asks for a password");
        return Ok(());
    }
    if enable && settings.manage && !service.manage {
        bus.manage(true)?;
        service = bus.read()?;
    }
    let mut result = Ok(());
    for d in &service.devices {
        if let Err(e) = sync_one(app, &sessions, &bus, &service, d, &mut settings, false) {
            result = Err(e);
        }
    }
    // Managing every device also takes motion sensors and keyboards, which
    // games then see as more controllers. They keep only their keyboard and
    // mouse: InputPlumber takes back at once what it is told to stop.
    if settings.manage && service.manage {
        for d in service.strays.iter().filter(|d| !d.output.is_empty()) {
            log::info!("InputPlumber took {} for a controller", d.name);
            bus.unplug(d)?;
        }
    }
    result
}

/// [`sync`] for a game that starts or ends, and for the exit: none of them
/// waits longer than this for InputPlumber.
fn sync_soon(app: &AppPaths, enable: bool) {
    let (done, wait) = mpsc::channel();
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = sync(&app, enable) {
            log::warn!("Controller profiles: {e}");
        }
        done.send(()).ok();
    });
    if wait.recv_timeout(Duration::from_secs(4)).is_err() {
        log::warn!("Controller profiles: InputPlumber takes too long");
    }
}

pub fn refresh(app: &AppPaths) -> Result<()> {
    sync(app, true)
}

/// Stops using, or uses again, the profile of a running game.
pub fn pause(app: &AppPaths, id: &str, game: &str, paused: bool) -> Result<()> {
    ensure!(super::inspect()?.is_some_and(|s| s.silent), "{}", heronite_i18n::tr!("InputPlumber asks for your password"));
    let set = |paused: bool| {
        let mut sessions = active();
        sessions.paused.retain(|(pad, key)| (pad.as_str(), key.as_str()) != (id, game));
        // It may have ended meanwhile: the next time it starts unpaused.
        if paused && sessions.games.iter().any(|g| g == game) {
            sessions.paused.push((id.to_owned(), game.to_owned()));
        }
    };
    set(paused);
    sync(app, false).inspect_err(|_| set(!paused))
}

pub fn paused(id: &str, game: &str) -> bool {
    active().pauses(id, game)
}

/// On an orderly exit games may keep running. Release their temporary profiles.
pub fn shutdown(app: &AppPaths) {
    if active().games.is_empty() {
        return;
    }
    *active() = Sessions::default();
    sync_soon(app, false);
}

pub struct Game {
    app: AppPaths,
    key: String,
}

impl Game {
    pub fn start(app: AppPaths, key: String) -> Self {
        active().games.push(key.clone());
        sync_soon(&app, true);
        Self { app, key }
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        {
            let mut sessions = active();
            if let Some(i) = sessions.games.iter().position(|g| g == &self.key) {
                sessions.games.remove(i);
            }
            if !sessions.games.contains(&self.key) {
                sessions.paused.retain(|(_, game)| game != &self.key);
            }
        }
        sync_soon(&self.app, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlapping_games_and_pause() {
        let mut p = Preferences::default();
        for key in ["", "a", "b"] {
            p.profiles.insert(key.into(), Profile { output: key.into(), ..Default::default() });
        }
        let mut s = Sessions { games: vec!["a".into(), "b".into(), "c".into()], ..Default::default() };
        assert_eq!(s.selected("id", &p).unwrap().output, "b");
        s.paused.push(("id".into(), "a".into()));
        assert_eq!(s.selected("id", &p).unwrap().output, "b", "pausing a game leaves the others");
        s.games.remove(1);
        assert_eq!(s.selected("id", &p).unwrap().output, "");
        assert_eq!(s.selected("other", &p).unwrap().output, "a");
        s.games.clear();
        assert_eq!(s.selected("other", &p).unwrap().output, "");
    }
}
