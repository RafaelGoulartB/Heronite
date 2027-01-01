//! Parsing legendary's download progress (port of `onInstallOrUpdateOutput`).

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// What the UI shows for the running operation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// 0..=100.
    pub percent: f64,
    /// MiB downloaded in this run.
    pub downloaded_mib: f64,
    /// `HH:MM:SS`.
    pub eta: String,
    /// MiB/s.
    pub down_speed: f64,
    /// MiB/s.
    pub disk_speed: f64,
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

fn num(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| !v.is_nan())
}

/// Accumulates the lines of one report and emits a [`Progress`] when it is complete (the `Disk` line closes a report).
#[derive(Debug, Default, Clone)]
pub struct ProgressParser {
    /// Total download bytes for this selection, including previous runs.
    total_bytes: Option<f64>,
    /// Only use an install estimate after Legendary confirms it reused files.
    resume_only: bool,
    known_selection: bool,
    /// `Download size:` of this run (smaller when resuming), MiB.
    run_download_mib: Option<f64>,
    eta: Option<String>,
    legendary_percent: Option<f64>,
    downloaded: Option<f64>,
    down_speed: Option<f64>,
    disk_speed: Option<f64>,
}

impl ProgressParser {
    pub fn new(total_download_bytes: Option<f64>) -> Self {
        Self { total_bytes: total_download_bytes.filter(|b| *b > 0.), ..Default::default() }
    }

    pub(crate) fn for_install(total: Option<f64>, known_selection: bool) -> Self {
        Self { resume_only: true, known_selection, ..Self::new(total) }
    }

    /// Only a fresh run reports the size of the entire selection.
    pub(crate) fn initial_download_bytes(&self) -> Option<u64> {
        let mib = self.run_download_mib.filter(|n| self.resume_only && *n > 0.)?;
        Some((mib * 1048576.).round() as u64)
    }

    /// Feeds one output line.
    pub fn feed(&mut self, line: &str) -> Option<Progress> {
        static SIZE: OnceLock<Regex> = OnceLock::new();
        static ETA: OnceLock<Regex> = OnceLock::new();
        static PERC: OnceLock<Regex> = OnceLock::new();
        static DL: OnceLock<Regex> = OnceLock::new();
        static DOWN: OnceLock<Regex> = OnceLock::new();
        static DISK: OnceLock<Regex> = OnceLock::new();

        if line.contains(" files based on resume data.") && !line.contains("Skipping 0 files") {
            self.resume_only = false;
        }
        // --skip-sdl can select just the required tags. In that case the
        // manifest is too large even for a resumed install.
        if !self.known_selection && line.contains(" files to skip based on install tag.") && !line.contains("Found 0 files") {
            self.total_bytes = None;
        }
        if let Some(c) = re(&SIZE, r"Download size: ([\d.]+) MiB").captures(line) {
            self.run_download_mib = num(&c[1]);
        }
        if let Some(c) = re(&ETA, r"ETA: (\d+:\d\d:\d\d)").captures(line) {
            self.eta = Some(c[1].to_string());
        }
        if let Some(p) = re(&PERC, r"Progress: ([\d.]+)%").captures(line) {
            self.legendary_percent = num(&p[1]);
        }
        if let Some(c) = re(&DL, r"Downloaded: ([\d.]+) MiB").captures(line) {
            self.downloaded = num(&c[1]);
        }
        if let Some(c) = re(&DOWN, r"Download\t- ([\d.]+) MiB").captures(line) {
            self.down_speed = num(&c[1]);
        }
        if let Some(c) = re(&DISK, r"Disk\t- ([\d.]+) MiB").captures(line) {
            self.disk_speed = num(&c[1]);
            return self.take_report();
        }
        None
    }

    fn take_report(&mut self) -> Option<Progress> {
        let report = (|| {
            let downloaded = self.downloaded?;
            let percent = match self.total_bytes.filter(|_| !self.resume_only) {
                // Heroic: (downloaded + what an earlier run already fetched) / total.
                Some(total) => {
                    let total_mib = (total / 1024. / 1024. * 100.).round() / 100.;
                    // Without the run's own size nothing is known to be cached.
                    let cached = self.run_download_mib.map_or(0., |run| (total_mib - run).max(0.));
                    (((downloaded + cached) / total_mib) * 10000.).round() / 100.
                }
                None => self.legendary_percent?,
            };
            Some(Progress {
                percent: percent.clamp(0., 100.),
                downloaded_mib: downloaded,
                eta: self.eta.clone().unwrap_or_default(),
                down_speed: self.down_speed.unwrap_or(0.),
                disk_speed: self.disk_speed.unwrap_or(0.),
            })
        })();
        self.eta = None;
        self.legendary_percent = None;
        self.downloaded = None;
        self.down_speed = None;
        self.disk_speed = None;
        report
    }
}

/// The report of gogdl (GOG) and nile (Amazon Games), printed every second.
#[derive(Debug, Default)]
pub struct ToolProgressParser {
    percent: Option<f64>,
    eta: Option<String>,
    downloaded: Option<f64>,
    down_speed: Option<f64>,
}

impl ToolProgressParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one output line.
    pub fn feed(&mut self, line: &str) -> Option<Progress> {
        static PERC: OnceLock<Regex> = OnceLock::new();
        static ETA: OnceLock<Regex> = OnceLock::new();
        static DL: OnceLock<Regex> = OnceLock::new();
        static DOWN: OnceLock<Regex> = OnceLock::new();
        static DISK: OnceLock<Regex> = OnceLock::new();

        if let Some(c) = re(&PERC, r"= Progress: ([\d.]+) ").captures(line) {
            self.percent = num(&c[1]);
            self.eta = re(&ETA, r"ETA: (\d\d:\d\d:\d\d)").captures(line).map(|c| c[1].to_string());
        }
        if let Some(c) = re(&DL, r"Downloaded: ([\d.]+) MiB").captures(line) {
            self.downloaded = num(&c[1]);
        }
        if let Some(c) = re(&DOWN, r"Download\t- ([\d.]+) MiB").captures(line) {
            self.down_speed = num(&c[1]);
        }
        if let Some(c) = re(&DISK, r"Disk\t- ([\d.]+) MiB").captures(line) {
            let report = self.percent.map(|percent| Progress {
                percent: percent.clamp(0., 100.),
                downloaded_mib: self.downloaded.unwrap_or(0.),
                eta: self.eta.clone().unwrap_or_default(),
                down_speed: self.down_speed.unwrap_or(0.),
                disk_speed: num(&c[1]).unwrap_or(0.),
            });
            *self = Self::default();
            return report;
        }
        None
    }
}

/// `Verification progress: 3/8 (37.5%)` style percentages of `repair`.
pub fn verification_percent(line: &str) -> Option<f64> {
    static VERIFY: OnceLock<Regex> = OnceLock::new();
    if !line.contains("erif") {
        return None;
    }
    re(&VERIFY, r"\(([\d.]+)%\)").captures(line).and_then(|c| num(&c[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gogdl_and_nile_reports() {
        let gogdl = [
            "[PROGRESS] INFO: = Progress: 42.50 4250/10000, Running for: 00:00:05, ETA: 00:01:23",
            "[PROGRESS] INFO: = Downloaded: 123.45 MiB, Written: 150.00 MiB",
            "[PROGRESS] INFO:  + Download\t- 5.12 MiB/s (raw) / 8.00 MiB/s (decompressed)",
            "[PROGRESS] INFO:  + Disk\t- 9.00 MiB/s (write) / 0.00 MiB/s (read)",
        ];
        let mut p = ToolProgressParser::new();
        let out: Vec<Progress> = gogdl.iter().filter_map(|l| p.feed(l)).collect();
        assert_eq!(out, [Progress { percent: 42.5, downloaded_mib: 123.45, eta: "00:01:23".into(), down_speed: 5.12, disk_speed: 9. }]);
        let nile = [
            "[PROGRESS] INFO: = Progress: 7.00 70/1000, Running for: 00:00:01, ETA: 00:00:30",
            "[PROGRESS] INFO: = Downloaded: 1.00 MiB, Written: 1.00 MiB",
            "[PROGRESS] INFO:  + Download\t- 2.00 MiB/s",
            "[PROGRESS] INFO:  + Disk\t- 3.00 MiB/s",
        ];
        let out: Vec<Progress> = nile.iter().filter_map(|l| p.feed(l)).collect();
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].percent, out[0].down_speed, out[0].disk_speed), (7., 2., 3.));
        assert!(p.feed(nile[3]).is_none());
    }
}
