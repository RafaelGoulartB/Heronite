//! libretro-thumbnails, the box art RetroArch shows for its playlists:
//! `https://thumbnails.libretro.com/<System>/Named_Boxarts/<Game>.png`.

pub mod names;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use heronite_data::cover_family::CoverFamily;
use heronite_i18n::Lang;
use parking_lot::Mutex;

use crate::http::{Http, APP_UA};
use crate::platforms::{self, Database, Platform};
use crate::sources::SourceGame;
use crate::types::{Lookup, MatchedBy};
use crate::util::encode_uri_component;

pub const SOURCE: &str = "libretro";
/// Requests one game costs at most, whatever the platform has: its own
/// name on each system of the platform, then the shorter and guessed ones.
pub const MAX_REQUESTS: usize = 8;
const GAP: Duration = Duration::from_millis(100);
const MAX_WAIT: Duration = Duration::from_secs(5);
const MISSING_FOR: Duration = Duration::from_secs(3600);
const MISSING_CAP: usize = 50_000;

const BY_EXTENSION: &[(&str, &str)] = &[
    ("nes", "Nintendo - Nintendo Entertainment System"),
    ("unf", "Nintendo - Nintendo Entertainment System"),
    ("unif", "Nintendo - Nintendo Entertainment System"),
    ("fds", "Nintendo - Family Computer Disk System"),
    ("sfc", "Nintendo - Super Nintendo Entertainment System"),
    ("smc", "Nintendo - Super Nintendo Entertainment System"),
    ("swc", "Nintendo - Super Nintendo Entertainment System"),
    ("fig", "Nintendo - Super Nintendo Entertainment System"),
    ("bs", "Nintendo - Satellaview"),
    ("gb", "Nintendo - Game Boy"),
    ("sgb", "Nintendo - Game Boy"),
    ("gbc", "Nintendo - Game Boy Color"),
    ("n64", "Nintendo - Nintendo 64"),
    ("v64", "Nintendo - Nintendo 64"),
    ("z64", "Nintendo - Nintendo 64"),
    ("nds", "Nintendo - Nintendo DS"),
    ("dsi", "Nintendo - Nintendo DSi"),
    ("ngp", "SNK - Neo Geo Pocket"),
    ("ngc", "SNK - Neo Geo Pocket Color"),
    ("ngpc", "SNK - Neo Geo Pocket Color"),
    ("ws", "Bandai - WonderSwan"),
    ("wsc", "Bandai - WonderSwan Color"),
    ("mx1", "Microsoft - MSX"),
    ("mx2", "Microsoft - MSX2"),
    ("pce", "NEC - PC Engine - TurboGrafx 16"),
    ("sgx", "NEC - PC Engine SuperGrafx"),
    ("adf", "Commodore - Amiga"),
    ("adz", "Commodore - Amiga"),
    ("hdf", "Commodore - Amiga"),
];

pub use crate::picture_size::family_of;

/// The size a PNG's first bytes say (its signature, then the `IHDR`
/// chunk). `None`: not a PNG.
pub fn png_size(head: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if head.len() < 24 || head[..8] != SIGNATURE || &head[12..16] != b"IHDR" {
        return None;
    }
    let number = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let (w, h) = (number(16), number(20));
    (w > 0 && h > 0).then_some((w, h))
}

/// The systems to look a game of `platform` up in: the one its ROM's
/// extension says, else all of the platform's.
pub fn systems_for(platform: &Platform, rom_file: Option<&str>) -> Vec<&'static str> {
    let systems = platform.names_in(Database::Libretro);
    let extension = rom_file.and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    let said = extension.and_then(|e| BY_EXTENSION.iter().find(|(x, _)| *x == e).map(|(_, system)| *system));
    match systems.iter().find(|s| Some(**s) == said) {
        Some(system) => vec![*system],
        None => systems.to_vec(),
    }
}

/// The picture a lookup found.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The system folder and the file name (without `.png`) it was found as.
    pub system: &'static str,
    pub name: String,
    /// The address of the box art.
    pub url: String,
    pub family: CoverFamily,
    /// The game's own dump name: [`MatchedBy::ExactTitle`]; any other name
    /// of the title, [`MatchedBy::FuzzyTitle`].
    pub matched_by: MatchedBy,
    /// The title the file is named after (article first, no tags).
    pub title: String,
    /// Names the lookup tried (a name known to be missing is no request).
    pub requests: usize,
}

enum Probe {
    Missing,
    Down,
    Hit(u32, u32),
}

fn picture_url(http: &Http, system: &str, name: &str) -> String {
    folder_url(http, system, "Named_Boxarts", name)
}

fn folder_url(http: &Http, system: &str, folder: &str, name: &str) -> String {
    format!(
        "{}/{}/{folder}/{}.png",
        http.endpoints.libretro_thumbnails.trim_end_matches('/'),
        encode_uri_component(system),
        encode_uri_component(name)
    )
}

/// The client: shared by every lookup of the source (the per-game dialog and
/// a job may ask at once).
#[derive(Default)]
pub struct Libretro {
    next: Mutex<Option<Instant>>,
    missing: Mutex<HashMap<String, Instant>>,
}

impl Libretro {
    pub fn new() -> Self {
        Self::default()
    }

    fn pace(&self) {
        let wait = {
            let mut next = self.next.lock();
            let now = Instant::now();
            let at = next.map_or(now, |n| n.max(now));
            *next = Some(at + GAP);
            at - now
        };
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }

    fn known_missing(&self, url: &str) -> bool {
        self.missing.lock().get(url).is_some_and(|at| at.elapsed() < MISSING_FOR)
    }

    fn remember_missing(&self, url: &str) {
        let mut missing = self.missing.lock();
        if missing.len() >= MISSING_CAP {
            missing.clear();
        }
        missing.insert(url.to_owned(), Instant::now());
    }

    fn probe(&self, http: &Http, url: &str) -> Probe {
        if self.known_missing(url) {
            return Probe::Missing;
        }
        for waited in [false, true] {
            self.pace();
            let sent =
                http.get(url).header("Range", "bytes=0-31").header("User-Agent", APP_UA).timeout_secs(15).max_bytes(4 * 1024 * 1024).send();
            let r = match sent {
                Err(_) => return Probe::Down,
                Ok(r) => r,
            };
            match r.status {
                _ if r.ok() => return png_size(&r.body).map_or(Probe::Missing, |(w, h)| Probe::Hit(w, h)),
                404 | 410 => {
                    self.remember_missing(url);
                    return Probe::Missing;
                }
                429 if !waited => match r.retry_after.map(Duration::from_secs).filter(|w| *w <= MAX_WAIT) {
                    Some(wait) => {
                        log::info!("libretro-thumbnails asked to slow down; trying again in {}s", wait.as_secs());
                        std::thread::sleep(wait);
                    }
                    None => return Probe::Down,
                },
                _ => return Probe::Down,
            }
        }
        Probe::Down
    }

    /// The box art of an emulated game, when it is of one of `wanted`'s families.
    pub fn find(&self, http: &Http, game: &SourceGame, lang: Lang, wanted: &[CoverFamily]) -> Lookup<Found> {
        let Some(platform) = game.platform.as_deref().and_then(platforms::by_id) else { return Lookup::Skipped };
        let systems = systems_for(platform, game.rom_file.as_deref());
        if systems.is_empty() || wanted.is_empty() {
            return Lookup::Skipped;
        }
        let mut requests = 0;
        for (i, attempt) in names::attempts(game.rom_file.as_deref(), &game.title, names::regions_for(lang)).into_iter().enumerate() {
            let tried = if i == 0 && game.rom_file.is_some() { &systems[..] } else { &systems[..1] };
            for &system in tried {
                if requests == MAX_REQUESTS {
                    return Lookup::NotFound;
                }
                requests += 1;
                let url = picture_url(http, system, &attempt.name);
                match self.probe(http, &url) {
                    Probe::Missing => {}
                    Probe::Down => return Lookup::Unreachable,
                    Probe::Hit(w, h) => {
                        let family = family_of(w, h);
                        if !wanted.contains(&family) {
                            return Lookup::NotFound;
                        }
                        let matched_by = if attempt.exact { MatchedBy::ExactTitle } else { MatchedBy::FuzzyTitle };
                        return Lookup::Found(Found {
                            system,
                            name: attempt.name,
                            url,
                            family,
                            matched_by,
                            title: attempt.title,
                            requests,
                        });
                    }
                }
            }
        }
        Lookup::NotFound
    }

    /// The logo beside the box art `found` names (`Named_Logos`, which only
    /// some systems have): one more request.
    pub fn logo(&self, http: &Http, found: &Found) -> Lookup<String> {
        let url = folder_url(http, found.system, "Named_Logos", &found.name);
        match self.probe(http, &url) {
            Probe::Hit(..) => Lookup::Found(url),
            Probe::Missing => Lookup::NotFound,
            Probe::Down => Lookup::Unreachable,
        }
    }
}

/// [`Libretro::find`] with a client of its own (nothing remembered).
pub fn find(http: &Http, game: &SourceGame, lang: Lang, wanted: &[CoverFamily]) -> Lookup<Found> {
    Libretro::new().find(http, game, lang, wanted)
}
