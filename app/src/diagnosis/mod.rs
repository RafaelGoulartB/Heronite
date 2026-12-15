mod apply;
mod gather;
pub mod text;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use heronite_launch::diagnose::{Finding, Fix, RunKind};
use heronite_launch::ExitInfo;

pub use apply::apply;
pub use gather::{gather, reads};

#[derive(Debug, Clone, Copy)]
pub struct Ended {
    pub elapsed: Duration,
    pub exit: Option<ExitInfo>,
}

impl Ended {
    pub fn failed(&self) -> bool {
        self.exit.is_some_and(|e| e.signal.is_some() || e.code.is_some_and(|c| c != 0))
    }
}

#[derive(Debug, Clone)]
pub struct Report {
    pub key: String,
    pub app_name: String,
    pub title: String,
    pub kind: RunKind,
    /// `None` when the user asked ("Troubleshoot") about the last session.
    pub ended: Option<Ended>,
    /// Asked about later: how the last session ended, as its log says.
    pub last_exit: Option<ExitInfo>,
    pub findings: Vec<Finding>,
    pub has_log: bool,
    pub steam_app_id: Option<String>,
    /// The Proton [`Fix::UseProton`] switches to.
    pub best_proton: Option<String>,
    /// The Proton [`Fix::OtherProton`] switches to.
    pub other_proton: Option<String>,
}

impl Report {
    /// Worth opening the dialog for right after a failed start (see `heronite_launch::diagnose::opens_by_itself`).
    pub fn opens_by_itself(&self) -> bool {
        heronite_launch::diagnose::opens_by_itself(&self.findings)
    }

    pub fn main(&self) -> Option<&Finding> {
        self.findings.first()
    }
}

static TRIED: Mutex<Option<HashMap<String, Vec<Fix>>>> = Mutex::new(None);

/// `fix` was applied to `app_name` (this run of the app).
pub fn remember_tried(app_name: &str, fix: &Fix) {
    let mut tried = TRIED.lock().unwrap();
    let list = tried.get_or_insert_with(HashMap::new).entry(app_name.to_string()).or_default();
    if !list.contains(fix) {
        list.push(fix.clone());
    }
}

/// Whether `fix` was applied to `app_name` before (this run of the app).
pub fn was_tried(app_name: &str, fix: &Fix) -> bool {
    TRIED.lock().unwrap().as_ref().and_then(|t| t.get(app_name)).is_some_and(|l| l.contains(fix))
}
