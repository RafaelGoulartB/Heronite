//! Launch plans: pure data describing *how* a game would be started.

mod build;
mod context;
mod emulator;
mod types;

#[cfg(test)]
mod tests;

pub use build::{build_plan, build_plan_with_settings};
pub(crate) use build::{native_plan, windows_plan};
pub use context::{LaunchOptions, PlanContext};
pub use emulator::{emulator_executable, open_emulator_command, pick_rom_path};
pub use types::{
    ClientHandoff, CloudSaves, Command, CompanionPlan, FirstLaunch, Handoff, LaunchPlan, PrepSpec, ProcessPlan, SetupStep, SteamExtras,
    StopSpec, WineRuntime,
};
