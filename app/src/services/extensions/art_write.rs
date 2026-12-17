//! `games.setArt`: the pictures an extension gives games, read from a file of a folder the user granted it (the broker checked the path), checked as a picture Heronite shows and copied into Heronite's own art store as the user's pictures are (`heronite_metadata::ext_art`): before what Heronite finds on its own, which no refresh changes, and never over a picture the user chose. Each call is one entry of the extension's undo history.

use std::time::{SystemTime, UNIX_EPOCH};

use heronite_data::json_store;
use heronite_data::library::CollectionGame;
use heronite_data::models::ArtFile;
use heronite_ext::library_host::{ArtGift, ArtOutcome, PictureSource, SkippedPicture};
use heronite_ext::{FieldDelta, UndoEntry};
use heronite_metadata::art::art_key;
use heronite_metadata::ext_art::{self, Change, Holder, Outcome, Restore};
use heronite_metadata::ArtKind;
use serde_json::Value;

use super::library_host::AppLibraryHost;

/// The start of the field of an undo entry's change that holds a game's picture of a kind (`art.cover`): `before` is the address it showed (`null`: what Heronite found), `after` the one the call gave (`null`: taken back).
pub(super) const ART_FIELD_PREFIX: &str = "art.";

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

const BY_HAND: &str = "the user chose this picture in Heronite";

/// Whether the user typed or locked the game's picture of `kind` in its metadata (the Metadata dialog), which the extension's would hide.
fn chosen_in_metadata(g: &CollectionGame, kind: ArtKind) -> bool {
    g.metadata.as_deref().is_some_and(|m| {
        m.field_sources.get(kind.as_str()).is_some_and(|s| s == "manual") || heronite_metadata::record::is_locked(m, kind.as_str())
    })
}

fn other_extension(ext_id: &str) -> String {
    format!("another extension ({}) gave this picture", crate::ui::hui::ext_display_name(ext_id))
}

fn skip(out: &mut ArtOutcome, kind: &str, why: impl Into<String>) {
    out.skipped.push(SkippedPicture { kind: kind.to_owned(), why: why.into() });
}

impl AppLibraryHost {
    /// Gives each game of `games` the pictures `ext_id` brings for it: each file read and checked here, one at a time, copied into the game's art folder, then every picture put in place in one write (checked again there against what the user may have chosen meanwhile). Gives the undo entry and what became of each game's pictures.
    pub(super) fn write_art(&self, ext_id: &str, label: &str, games: Vec<ArtGift>) -> Result<(UndoEntry, Vec<ArtOutcome>), String> {
        let planned = games.into_iter().map(|gift| Ok((self.game(&gift.key)?, gift))).collect::<Result<Vec<_>, String>>()?;
        let art: ArtFile = json_store::read(&self.paths.art()).map_err(err)?;
        let mut outcomes: Vec<ArtOutcome> = Vec::with_capacity(planned.len());
        // The change of each picture to put in place, with its game and kind.
        let mut changes: Vec<Change> = Vec::new();
        let mut slots: Vec<(usize, &str)> = Vec::new();
        let written = |changes: &[Change]| changes.iter().filter_map(|c| c.file.clone()).collect::<Vec<_>>();
        for (i, (g, gift)) in planned.iter().enumerate() {
            let mut out = ArtOutcome { key: g.key.clone(), ..Default::default() };
            let entry = art.games.get(&art_key(&g.runner, &g.app_name));
            for p in &gift.pictures {
                let kind = ArtKind::from_field(&p.kind).ok_or_else(|| format!("\"{}\" is not a kind of picture", p.kind))?;
                match ext_art::holder(entry, kind) {
                    Holder::User => {
                        skip(&mut out, &p.kind, BY_HAND);
                        continue;
                    }
                    Holder::Extension(other) if other != ext_id => {
                        skip(&mut out, &p.kind, other_extension(&other));
                        continue;
                    }
                    _ => {}
                }
                let file = match &p.source {
                    PictureSource::TakeBack => None,
                    _ if chosen_in_metadata(g, kind) => {
                        skip(&mut out, &p.kind, BY_HAND);
                        continue;
                    }
                    PictureSource::Unusable(why) => {
                        skip(&mut out, &p.kind, why.clone());
                        continue;
                    }
                    PictureSource::File(file) => match file.read() {
                        Ok(picture) => match ext_art::write_file(&self.paths, &g.runner, &g.app_name, kind, &picture.bytes, picture.ext) {
                            Ok(path) => Some(path),
                            Err(e) => {
                                remove_files(&written(&changes));
                                return Err(format!("the picture could not be copied into Heronite's art store: {e:#}"));
                            }
                        },
                        Err(why) => {
                            skip(&mut out, &p.kind, why);
                            continue;
                        }
                    },
                };
                changes.push(Change { runner: g.runner.clone(), app_name: g.app_name.clone(), kind, file });
                slots.push((i, p.kind.as_str()));
            }
            outcomes.push(out);
        }
        let results = match ext_art::apply(&self.paths, ext_id, &changes) {
            Ok(results) => results,
            Err(e) => {
                remove_files(&written(&changes));
                return Err(err(e));
            }
        };
        let mut deltas = Vec::new();
        for ((i, kind), result) in slots.into_iter().zip(results) {
            let out = &mut outcomes[i];
            let field = format!("{ART_FIELD_PREFIX}{kind}");
            let delta = |before: Option<String>, after: Option<String>| FieldDelta {
                game_key: out.key.clone(),
                field: field.clone(),
                before: before.map_or(Value::Null, Value::String),
                after: after.map_or(Value::Null, Value::String),
            };
            match result {
                Outcome::Given { before, after } => {
                    deltas.push(delta(before, Some(after)));
                    out.set.push(kind.to_owned());
                }
                Outcome::Taken { before } => {
                    deltas.push(delta(Some(before), None));
                    out.removed.push(kind.to_owned());
                }
                Outcome::ChosenByHand => skip(out, kind, BY_HAND),
                Outcome::OtherExtension(other) => skip(out, kind, other_extension(&other)),
                Outcome::NothingToTakeBack => skip(out, kind, "this extension gave the game no such picture to take back"),
            }
        }
        let created_at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let entry = UndoEntry {
            id: format!("{created_at:x}{nanos:08x}"),
            ext_id: ext_id.to_owned(),
            label: label.to_owned(),
            created_at,
            changes: deltas,
        };
        Ok((entry, outcomes))
    }

    /// Undoes the pictures among `changes` (each game gets back the picture it showed before), where the picture is still the one the call gave. Gives whether any was put back.
    pub(super) fn revert_art(&self, ext_id: &str, changes: &[&FieldDelta]) -> Result<bool, String> {
        if changes.is_empty() {
            return Ok(false);
        }
        let lib = self.library()?;
        let mut restores = Vec::new();
        for d in changes.iter().rev() {
            let Some(g) = lib.get(&d.game_key) else {
                log::info!("extension {ext_id}: undo skips the pictures of {}: no longer in the library", d.game_key);
                continue;
            };
            let Some(kind) = d.field.strip_prefix(ART_FIELD_PREFIX).and_then(ArtKind::from_field) else { continue };
            restores.push(Restore {
                runner: g.runner.clone(),
                app_name: g.app_name.clone(),
                kind,
                before: d.before.as_str().map(str::to_owned),
                after: d.after.as_str().map(str::to_owned),
            });
        }
        let done = ext_art::restore(&self.paths, ext_id, &restores).map_err(err)?;
        for (r, put_back) in restores.iter().zip(&done) {
            if !put_back {
                log::info!(
                    "extension {ext_id}: undo leaves the {} of {}: the user chose another picture since",
                    r.kind.as_str(),
                    r.app_name
                );
            }
        }
        Ok(done.contains(&true))
    }
}

/// Removes the files a call wrote before it failed.
fn remove_files(files: &[std::path::PathBuf]) {
    for f in files {
        let _ = std::fs::remove_file(f);
    }
}

#[cfg(test)]
#[path = "art_write_tests.rs"]
mod tests;
