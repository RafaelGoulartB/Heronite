//! Content comparisons, permitted transfer directions and the choices presented to the player.

use super::{local, Files, Request, State};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Both,
    ForceDownload,
    ForceUpload,
    BeforePlay,
    AfterPlay,
    Restore,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Verified,
    /// No transfer in this direction. The common base is unchanged.
    Skipped,
    Deferred,
    PlayOffline,
    Restored,
    /// One side had saves in a location completely absent from the other.
    CopiedFolders,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Choice {
    Later,
    PlayOffline,
    UsePc,
    UseCloud,
    CopyPcFolders,
    CopyCloudFolders,
    Restore(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Pc,
    Cloud,
    BackupPc,
    BackupCloud,
    BeforeRestore,
    BeforeInterruption,
    Recovery,
    LastSync,
}

#[derive(Debug, Clone)]
pub struct Version {
    pub source: Source,
    pub files: usize,
    pub bytes: u64,
    pub modified: Option<i64>,
    pub example: Option<String>,
    pub choice: Option<Choice>,
}

impl Version {
    pub(super) fn new(source: Source, files: &Files, other: &Files, choice: Option<Choice>) -> Self {
        let other = local::names_for(other, files);
        let example = files.iter().find(|(key, item)| other.get(*key) != Some(*item)).map(|(k, file)| {
            // Even two same-size saves with identical timestamps can be distinguished.
            format!("{} · {k}", file.digest.chars().take(8).collect::<String>())
        });
        Self {
            source,
            files: files.len(),
            bytes: files.values().map(|f| f.size).sum(),
            modified: files.values().filter_map(|f| f.modified).max(),
            example,
            choice,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    NoBaseline,
    PcChanged,
    CloudChanged,
    BothChanged,
    /// The provider may have accepted only some objects in the previous upload.
    InterruptedUpload,
    Restore,
}

impl Reason {
    fn compare(state: &State, pc: &Files, cloud: &Files) -> Self {
        if state.uploading {
            return Self::InterruptedUpload;
        }
        let Some(base) = state.confirmed.as_ref().filter(|c| !c.revision.is_empty()) else {
            return Self::NoBaseline;
        };
        if local::same(&base.files, pc) {
            Self::CloudChanged
        } else if local::same(&base.files, cloud) {
            Self::PcChanged
        } else {
            Self::BothChanged
        }
    }
}

#[derive(Debug, Clone)]
pub struct Question {
    pub mode: Mode,
    pub reason: Reason,
    pub versions: Vec<Version>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Plan {
    Equal,
    Skip,
    Upload,
    Download,
    Ask,
}

pub(super) fn plan(mode: Mode, pc: &Files, cloud: &Files, state: &State) -> Plan {
    if local::same(pc, cloud) {
        if pc.is_empty() {
            return if state.copies().next().is_some() { Plan::Ask } else { Plan::Skip };
        }
        return Plan::Equal;
    }
    if state.pending || matches!(mode, Mode::ForceDownload | Mode::ForceUpload) {
        return Plan::Ask;
    }
    let base = state.confirmed.as_ref().map(|c| &c.files);
    let unchanged = |files: &Files| base.map_or_else(|| files.is_empty(), |old| local::same(old, files));
    // Deletions and new/empty prefixes need a decision, even when the clock says one side is newer.
    let preserves_files = |source: &Files, target: &Files| {
        let source = local::names_for(source, target);
        target.iter().all(|(key, old)| source.get(key).is_some_and(|new| old.size == 0 || new.size != 0))
    };
    if unchanged(cloud) && preserves_files(pc, cloud) {
        if mode == Mode::BeforePlay {
            Plan::Skip
        } else {
            Plan::Upload
        }
    } else if unchanged(pc) && preserves_files(cloud, pc) {
        if mode == Mode::AfterPlay {
            Plan::Skip
        } else {
            Plan::Download
        }
    } else {
        Plan::Ask
    }
}

pub(super) fn covers(source: &Files, target: &Files) -> bool {
    // Never erase an entire location because a path was missing or the prefix changed.
    let folders: std::collections::HashSet<_> = source.keys().filter_map(|k| k.split_once('/').map(|(n, _)| n)).collect();
    !source.is_empty() && target.keys().all(|key| key.split_once('/').is_some_and(|(name, _)| folders.contains(name)))
}

/// Fill only whole missing locations. Never silently merge slots from two game states.
pub(super) fn with_missing_folders(preferred: &Files, other: &Files) -> Files {
    let mut target = preferred.clone();
    for (name, file) in other {
        if let Some((location, _)) = name.split_once('/') {
            let prefix = format!("{location}/");
            if !preferred.range(prefix.clone()..).next().is_some_and(|(key, _)| key.starts_with(&prefix)) {
                target.insert(name.clone(), file.clone());
            }
        }
    }
    target
}

pub(super) fn ask(request: &Request, state: &State, pc: &Files, cloud: &Files) -> Choice {
    let (mut local, mut online) = (None, None);
    let (has_pc, has_cloud) = (covers(pc, cloud), covers(cloud, pc));
    let separate = !has_pc && !has_cloud && !pc.is_empty() && !cloud.is_empty();
    if request.mode != Mode::ForceDownload {
        local = if separate { Some(Choice::CopyPcFolders) } else { has_pc.then_some(Choice::UsePc) };
    }
    if request.mode != Mode::ForceUpload {
        online = if separate { Some(Choice::CopyCloudFolders) } else { has_cloud.then_some(Choice::UseCloud) };
    }
    let versions = vec![Version::new(Source::Pc, pc, cloud, local), Version::new(Source::Cloud, cloud, pc, online)];
    let choice = (request.ask)(Question { mode: request.mode, reason: Reason::compare(state, pc, cloud), versions });
    if Some(choice) == local || Some(choice) == online || (choice == Choice::PlayOffline && request.mode == Mode::BeforePlay) {
        choice
    } else {
        Choice::Later
    }
}
