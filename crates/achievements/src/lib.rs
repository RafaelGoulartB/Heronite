//! Achievements of every game, whatever its store: Steam (the client's files
//! on this PC), GOG and Epic (the signed-in accounts) and RetroAchievements
//! (ROMs, with the user's account), and the trophies RPCS3, shadPS4 and
//! Xenia keep of console games; and what an extension imports for a game none
//! of them knows (`imported`).

pub mod accounts;
pub mod emulators;
pub mod imported;
pub mod live;
pub mod merge;
pub mod migrate;
pub mod model;
pub mod prefs;
pub mod sources;
pub mod store;
pub mod sync;
pub mod target;

pub use model::{Achievement, AchievementGroup, AchievementSet, GameAchievements, Grade, Kind, LocalPin, Progress, Section, Source};
pub use sync::{refresh, refresh_in_session, refresh_live, Outcome, Problem, Session};
pub use target::{targets_of, targets_with, LocalTarget, SourceTarget, TrophyEmulator, TrophyTarget};
