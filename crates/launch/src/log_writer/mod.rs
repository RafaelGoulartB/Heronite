//! Heroic-compatible log files (`src/backend/logger/**` of Heroic).

mod format;
mod game_log;
mod header;
mod launcher_log;
mod paths;

pub use format::{format_line, GameLogType, Level};
pub use game_log::{GameLog, END_OF_LOG, MAX_LOG_BYTES};
pub use header::{
    command_line_for_log, launch_log_switches, merged_settings, settings_for_log, write_disabled_notice, write_launch_header, HeaderInfo,
};
pub use launcher_log::{prune_launcher_logs, LauncherLogger, KEEP_LAUNCHER_LOGS, MAX_LAUNCHER_LOG_BYTES};
pub use paths::{old_path, LogPaths};
