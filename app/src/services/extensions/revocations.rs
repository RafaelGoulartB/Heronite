//! The kill switch: a list revokes versions of extensions. Every way a
//! revocation reaches an installed extension ends in
//! [`ExtensionsService::apply_revocations`], which stops it, closes what it
//! showed, writes why in its install record and tells the user.
//!
//! A list that cannot be read keeps the revocations known before
//! ([`merge_revoked`]): going offline never un-revokes anything.

use gpui_kit::*;
use heronite_ext::lists::{self, ListCopy};
use heronite_package::revocation::{revoked, RevokedEntry};

use super::{ExtensionsEvent, ExtensionsService};

/// The start of `stopped_reason` of a revoked extension.
pub(super) const REVOKED_PREFIX: &str = "Revoked: ";

/// The revocations to hold after reading `copies`, given those held before.
/// A list that could not be read (and has no offline copy) says nothing, so
/// what was held stays; when every list was read the lists are the truth
/// (a list may take a revocation back).
pub(super) fn merge_revoked(previous: &[RevokedEntry], copies: &[ListCopy]) -> Vec<RevokedEntry> {
    let mut out = lists::all_revoked(copies);
    if copies.iter().any(|c| c.index.is_none()) {
        for entry in previous {
            if !out.contains(entry) {
                out.push(entry.clone());
            }
        }
    }
    out
}

/// Why `version` of `id` is revoked by `list`, in one line.
pub(super) fn reason_of(list: &[RevokedEntry], id: &str, version: &str) -> Option<String> {
    let entry = revoked(list, id, version)?;
    let reason = heronite_package::id::one_line(&entry.reason);
    Some(if reason.is_empty() { "withdrawn by its list".to_owned() } else { reason })
}

/// What stops one installed extension.
struct Hit {
    id: String,
    name: String,
    reason: String,
    /// Its record already says so: the user was told before.
    recorded: bool,
}

impl ExtensionsService {
    /// Stops every installed extension whose version a list revokes:
    /// unregisters it (its process ends), closes its surfaces and withdraws
    /// its grid proposal, writes `stopped_reason` in its install record and
    /// tells the user, once. The extension stays installed, so it can be
    /// updated or removed; enabling it again is refused while it is revoked.
    pub(super) fn apply_revocations(&mut self, cx: &mut Context<Self>) {
        let Some(manager) = self.manager.clone() else { return };
        let hits: Vec<Hit> = self
            .installed
            .iter()
            .filter_map(|ext| {
                let version =
                    ext.manifest.as_ref().map(|m| m.version.to_string()).or_else(|| ext.record.as_ref().map(|r| r.version.clone()))?;
                let reason = reason_of(&self.revoked, &ext.id, &version)?;
                let recorded = ext.record.as_ref().and_then(|r| r.stopped_reason.as_deref()).is_some_and(|r| r.starts_with(REVOKED_PREFIX));
                Some(Hit { id: ext.id.clone(), name: ext.name().to_owned(), reason, recorded })
            })
            .collect();
        if hits.is_empty() {
            return;
        }
        for hit in &hits {
            self.forget_ext(&hit.id, cx);
        }
        cx.spawn(async move |this, cx| {
            let hits = cx
                .background_spawn(async move {
                    for hit in &hits {
                        log::warn!("extension {} was revoked: {}", hit.id, hit.reason);
                        manager.unregister(&hit.id);
                        if !hit.recorded {
                            let why = format!("{REVOKED_PREFIX}{}", hit.reason);
                            if let Err(e) = manager.store().update_record(&hit.id, |r| r.stopped_reason = Some(why)) {
                                log::warn!("extension {}: its record could not say it was revoked: {e}", hit.id);
                            }
                        }
                    }
                    hits
                })
                .await;
            this.update(cx, |s, cx| {
                for hit in hits.iter().filter(|h| !h.recorded) {
                    cx.emit(ExtensionsEvent::Notice(format!("{} was turned off: {}", hit.name, hit.reason)));
                }
                s.refresh_installed(cx);
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use heronite_ext::index::Index;
    use heronite_ext::lists::ListCopy;
    use heronite_package::revocation::RevokedEntry;

    use super::{merge_revoked, reason_of};

    fn entry(id: &str, versions: &[&str], reason: &str) -> RevokedEntry {
        RevokedEntry { id: id.into(), versions: versions.iter().map(|v| (*v).to_owned()).collect(), reason: reason.into() }
    }

    fn copy(index: Option<Vec<RevokedEntry>>) -> ListCopy {
        ListCopy {
            key: PathBuf::from("/lists/a/index.json").display().to_string(),
            index: index.map(|revoked| Index { revoked, ..Default::default() }),
            read_at: None,
            from_cache: false,
            error: None,
        }
    }

    #[test]
    fn a_list_that_could_not_be_read_keeps_what_was_known() {
        let before = [entry("bad", &["1.0.0"], "steals")];
        let merged = merge_revoked(&before, &[copy(Some(vec![entry("worse", &[], "")])), copy(None)]);
        assert!(merged.contains(&before[0]) && merged.iter().any(|e| e.id == "worse"));
    }

    #[test]
    fn lists_that_all_read_may_take_a_revocation_back() {
        let before = [entry("bad", &["1.0.0"], "steals")];
        assert!(merge_revoked(&before, &[copy(Some(Vec::new()))]).is_empty());
    }

    #[test]
    fn the_reason_is_one_line() {
        let list = [entry("bad", &["1.0.0"], "steals\ntokens"), entry("any", &[], "")];
        let reason = reason_of(&list, "bad", "1.0.0").unwrap();
        assert!(!reason.contains('\n') && reason.starts_with("steals") && reason.ends_with("tokens"));
        assert_eq!(reason_of(&list, "bad", "1.0.1"), None);
        assert_eq!(reason_of(&list, "any", "9.9.9").as_deref(), Some("withdrawn by its list"));
    }
}
