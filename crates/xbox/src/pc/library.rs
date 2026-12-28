use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{anyhow, ensure, Result};
use heronite_data::install_health::{MountCache, Mounts};
use heronite_data::models::{LocalGameMeta, LocalMetaFile};
use heronite_data::removed_games::{self, Origin, RemovedGame};
use heronite_data::store_libraries::Source;
use heronite_data::xbox::PcRecord;
use heronite_data::{json_store, xbox, DataPaths};
use heronite_i18n::tr;
use heronite_launch::xbox::pc::{root, INSTALLED, PENDING};

use super::Product;
use crate::collection::{self, Report};
use crate::XboxGame;

pub fn download_bytes(meta: &LocalGameMeta) -> Option<u64> {
    meta.extra.get(collection::DOWNLOAD_BYTES)?.as_u64()
}

pub(super) fn game_key(id: &str) -> String {
    format!("sideload_xbox_pc_{}", id.to_ascii_lowercase())
}

fn transfer(row: &PcRecord) -> Option<&'static str> {
    if !row.owned() {
        return row.installed_at.is_none().then_some("offline");
    }
    if xbox::pc_game_files(&row.dir) {
        // The client may finish just before our process exits. Re-run it
        // on retry before promoting an interrupted first download.
        return row.installed_at.is_none().then_some("retry");
    }
    if row.dir.join(xbox::PC_PARTIAL).symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Some("retry");
    }
    Some("cleanup")
}

pub(super) fn pending(paths: &DataPaths, id: &str) -> PathBuf {
    root(paths).join(PENDING).join(format!("{}.json", id.to_ascii_uppercase()))
}

pub(super) fn installed(paths: &DataPaths, id: &str) -> PathBuf {
    root(paths).join(INSTALLED).join(format!("{}.json", id.to_ascii_uppercase()))
}

/// Consult only records for this product. Ignore a replaced folder even
/// if it happens to contain another valid Xodus game.
pub(super) fn record(paths: &DataPaths, id: &str) -> Result<Option<PcRecord>> {
    ensure!(xbox::valid_product_id(id), "Invalid Xbox product ID");
    for (file, complete) in [(installed(paths, id), true), (pending(paths, id), false)] {
        let Some(row) = PcRecord::read(&file, id, complete).map_err(|_| anyhow!(tr!("Invalid install path")))? else { continue };
        if row.owned() || Mounts::current().unmounted_hint(&row.dir, MountCache::load(paths).get(&game_key(id))).is_some() {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

type Snapshot = (Report, Vec<XboxGame>);

/// Upstream provides no account-library export. Refresh the games the user
/// added locally, including recovery of paused jobs while offline.
pub fn sync(paths: &DataPaths, online: bool) -> Result<Snapshot> {
    if online && !Source::Xbox.enabled(paths) {
        return Ok(Snapshot::default());
    }
    refresh(paths, Vec::new())
}

/// A single game the user chose from Game Pass or the Store.
pub fn add(paths: &DataPaths, product: Product) -> Result<Snapshot> {
    if !Source::Xbox.enabled(paths) {
        return Ok(Snapshot::default());
    }
    restore(paths, product)
}

/// A manual restore stays local and works even when store reading is off.
pub fn restore(paths: &DataPaths, mut product: Product) -> Result<Snapshot> {
    ensure!(xbox::valid_product_id(&product.id) && !product.name.trim().is_empty(), "Invalid Xbox product");
    product.id.make_ascii_uppercase();
    let app_name = collection::app_name(&format!("pc_{}", product.id));
    removed_games::release(paths, &RemovedGame { app_name, origin: Origin::Xbox, title: None })?;
    refresh(paths, vec![product])
}

pub(super) fn refresh(paths: &DataPaths, additions: Vec<Product>) -> Result<Snapshot> {
    // A background scan and a completed transfer can each produce a full
    // snapshot. Serialize just the local read and write, never the download.
    static SYNC: Mutex<()> = Mutex::new(());
    let _lock = SYNC.lock().unwrap_or_else(|e| e.into_inner());
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let mut games = BTreeMap::<String, Product>::new();
    for (app, meta) in &metas.games {
        if let Some(id) = xbox::product_id(meta).filter(|_| *app == meta.app_name) {
            games.insert(id.to_owned(), Product { id: id.into(), name: meta.title.clone(), ..Default::default() });
        }
    }
    for mut product in additions {
        if let Some(existing) = games.get(&product.id).filter(|g| !g.name.is_empty()) {
            product.name.clone_from(&existing.name);
        }
        games.insert(product.id.clone(), product);
    }
    if games.is_empty() {
        return Ok(Snapshot::default());
    }
    let mut rows = Vec::with_capacity(games.len());
    for product in games.into_values() {
        let mut game = XboxGame {
            family: format!("pc_{}", product.id),
            title: product.name,
            cover: product.cover,
            download_bytes: product.bytes,
            ..Default::default()
        };
        let record = record(paths, &product.id).unwrap_or_else(|_| {
            log::warn!("Ignoring invalid Xbox install record for {}", product.id);
            None
        });
        if let Some(r) = record {
            game.transfer = transfer(&r);
            game.folder = r.dir;
            game.package = r.installed_at.unwrap_or_default();
        }
        game.store_id = Some(product.id);
        rows.push(game);
    }
    let report = collection::sync_games(paths, &rows, &metas, true)?;
    rows.retain(XboxGame::installed);
    Ok((report, rows))
}
