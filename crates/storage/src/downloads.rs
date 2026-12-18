use std::fs;
use std::path::{Path, PathBuf};

use heronite_i18n::tr;

use crate::leftovers::old_enough;
use crate::{Ctx, Group, Item, Kind, State};

pub(crate) fn items(ctx: &Ctx) -> Vec<Item> {
    let mut out = Vec::new();
    for path in files(&ctx.data_paths.tools_dir().join("bin")) {
        if let Some(name) = unfinished(&path) {
            out.push(download(tr!("Unfinished download of {name}", name), path));
        }
    }
    for path in files(&ctx.data_paths.legendary_redist_dir()) {
        let title = match unfinished(&path) {
            Some(name) => tr!("Unfinished download of {name}", name),
            None => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        };
        out.push(download(title, path));
    }
    out.extend(updates(ctx));
    out
}

fn updates(ctx: &Ctx) -> Option<Item> {
    if ctx.updating {
        return None;
    }
    let paths: Vec<PathBuf> = update_dirs(ctx).into_iter().filter(|p| fs::read_dir(p).is_ok_and(|mut d| d.next().is_some())).collect();
    let mut item = download(tr!("Heronite updates").into(), paths.first()?.clone());
    item.folder = ctx.app.cache.clone();
    item.paths = paths;
    Some(item)
}

pub(crate) fn update_dirs(ctx: &Ctx) -> [PathBuf; 2] {
    [ctx.app.cache.join("updates"), ctx.app.cache.join("update")]
}

fn download(title: String, path: PathBuf) -> Item {
    Item::new(Group::Downloads, Kind::Download, State::Unused, title, path)
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> =
        rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.path()).filter(|p| old_enough(p)).collect();
    out.sort();
    out
}

fn unfinished(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let (stem, rest) = name.split_once(".part")?;
    (rest.is_empty() || rest.starts_with('.')).then(|| stem.to_string()).filter(|s| !s.is_empty())
}
