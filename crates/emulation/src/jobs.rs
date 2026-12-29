use std::thread::JoinHandle;
use std::time::Duration;

use heronite_data::DataPaths;

use crate::import::run_auto_rom_scanners;

pub const IDLE_DELAY: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Default)]
pub struct IdleReport {
    pub roms_imported: usize,
    pub rom_scan_error: Option<String>,
}

pub fn run_idle_jobs(paths: &DataPaths) -> IdleReport {
    let mut report = IdleReport::default();
    match run_auto_rom_scanners(paths) {
        Ok(n) => report.roms_imported = n,
        Err(e) => {
            log::error!("ROM auto-scan failed: {e:#}");
            report.rom_scan_error = Some(format!("{e:#}"));
        }
    }
    report
}

/// Runs the jobs on a background thread after `delay` (use [`IDLE_DELAY`]).
pub fn spawn_idle_jobs(paths: DataPaths, delay: Duration, on_done: impl FnOnce(IdleReport) + Send + 'static) -> JoinHandle<()> {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        on_done(run_idle_jobs(&paths));
    })
}
