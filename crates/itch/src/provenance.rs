//! Source evidence that survives a missing Heronite picks file.

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use heronite_data::json_store;
use serde::{Deserialize, Serialize};

use crate::db::Cave;
use crate::files::Picks;

const MAX_RECEIPT_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct LocalProgram {
    pub relative: Option<PathBuf>,
    pub windows: bool,
}

#[derive(Serialize, Deserialize)]
struct Marker {
    game_id: i64,
    upload_id: i64,
    program: LocalProgram,
}

pub(crate) fn write_local(folder: &Path, game_id: i64, upload_id: i64, program: &LocalProgram) -> Result<()> {
    json_store::write(&marker(folder), &Marker { game_id, upload_id, program: program.clone() })
}

fn marker(folder: &Path) -> PathBuf {
    folder.join(".itch/heronite-local.json")
}

pub(crate) fn local_program(cave: &Cave) -> Option<LocalProgram> {
    const MAX_MARKER_BYTES: u64 = 16 * 1024;
    let file = open_metadata(&marker(&cave.folder), MAX_MARKER_BYTES).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_MARKER_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_MARKER_BYTES {
        return None;
    }
    let info: Marker = serde_json::from_slice(&bytes).ok()?;
    (info.game_id == cave.game_id && info.upload_id == cave.upload_id).then_some(info.program)
}

pub(crate) fn receipt_path(folder: &Path) -> PathBuf {
    folder.join(".itch/receipt.json.gz")
}

#[derive(Deserialize)]
struct ReceiptId {
    id: i64,
}

#[derive(Deserialize)]
struct Receipt {
    game: ReceiptId,
    upload: ReceiptId,
    #[serde(rename = "installerName", default)]
    installer: String,
    files: Vec<String>,
}

fn open_metadata(path: &Path, max: u64) -> Result<File> {
    anyhow::ensure!(
        fs::symlink_metadata(path.parent().context("missing itch.io metadata directory")?)?.is_dir(),
        "invalid itch.io metadata directory"
    );
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let info = file.metadata()?;
    anyhow::ensure!(info.is_file() && info.len() <= max, "invalid or oversized itch.io install metadata");
    Ok(file)
}

fn receipt(cave: &Cave) -> Result<Receipt> {
    let file = open_metadata(&receipt_path(&cave.folder), MAX_RECEIPT_BYTES)?;
    let mut bytes = Vec::new();
    GzDecoder::new(file).take(MAX_RECEIPT_BYTES + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= MAX_RECEIPT_BYTES, "the itch.io install receipt is too large");
    let receipt: Receipt = serde_json::from_slice(&bytes).context("reading the itch.io install receipt")?;
    anyhow::ensure!(
        receipt.game.id == cave.game_id && receipt.upload.id == cave.upload_id,
        "the itch.io install receipt is for a different upload"
    );
    Ok(receipt)
}

pub(crate) fn is_adopted(cave: &Cave) -> bool {
    receipt(cave).is_ok_and(|receipt| receipt.installer.is_empty() && receipt.files.is_empty())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Local,
    Managed,
    Unknown,
}

pub(crate) fn source(cave: &Cave, picks: &Picks) -> Source {
    if picks.is_local(cave) {
        return Source::Local;
    }
    match fs::symlink_metadata(marker(&cave.folder)) {
        Ok(_) => return Source::Local,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Source::Unknown,
    }
    match receipt(cave) {
        Ok(receipt) if receipt.installer.is_empty() && receipt.files.is_empty() => Source::Local,
        Ok(receipt) if !receipt.installer.is_empty() && !receipt.files.is_empty() => Source::Managed,
        _ => Source::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use serde_json::json;

    #[test]
    fn only_a_managed_receipt_allows_api_updates() {
        let dir = tempfile::tempdir().unwrap();
        let cave = Cave {
            id: "cave".into(),
            game_id: 51,
            upload_id: 21,
            file: String::new(),
            folder: dir.path().into(),
            program: None,
            tagged_windows: None,
            size: 0,
        };
        fs::create_dir(cave.folder.join(".itch")).unwrap();
        let picks = Picks::default();
        let write = |installer, files| {
            let file = File::create(receipt_path(&cave.folder)).unwrap();
            let mut gzip = GzEncoder::new(file, flate2::Compression::fast());
            serde_json::to_writer(
                &mut gzip,
                &json!({"game": {"id": 51}, "upload": {"id": 21}, "installerName": installer, "files": files}),
            )
            .unwrap();
            gzip.finish().unwrap();
        };
        assert_eq!(source(&cave, &picks), Source::Unknown);
        write("archive", vec!["game.exe"]);
        assert_eq!(source(&cave, &picks), Source::Managed);
        write("", Vec::<&str>::new());
        assert_eq!(source(&cave, &picks), Source::Local);
        write_local(&cave.folder, 51, 21, &LocalProgram { relative: Some("game.exe".into()), windows: true }).unwrap();
        fs::remove_file(receipt_path(&cave.folder)).unwrap();
        assert_eq!(source(&cave, &picks), Source::Local);
        assert_eq!(local_program(&cave).unwrap().relative, Some("game.exe".into()));
    }
}
