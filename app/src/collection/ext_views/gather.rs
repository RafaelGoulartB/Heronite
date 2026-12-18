//! When the extensions' collections, filters and sort orders are gathered
//! again: [`BuiltFrom`] tells, with one comparison a frame and a fingerprint
//! of what they read once that may have changed.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::*;
use heronite_ext::manifest::Manifest;
use heronite_ext::ExtSnapshot;

use super::{build, holds_in, read_keys};
use crate::collection::CollectionView;
use crate::ui::hui;

/// For each scope of the published data the contributions read: the epoch
/// that moves with it, and a fingerprint of what they read of it (whether
/// their `when`s hold, the values of their keys, their lists).
const SCOPES: [(fn(&ExtSnapshot) -> u64, fn(&[Arc<Manifest>], &ExtSnapshot) -> u64); 3] =
    [(|s| s.global_epoch, print_whens), (|s| s.game_epoch, print_values), (|s| s.lists_epoch, print_lists)];

fn print_whens(manifests: &[Arc<Manifest>], snapshot: &ExtSnapshot) -> u64 {
    let holds = holds_in(snapshot);
    let mut h = DefaultHasher::new();
    for m in manifests {
        let c = &m.contributes;
        let whens = c.collections.iter().map(|x| &x.when).chain(c.filters.iter().map(|x| &x.when)).chain(c.sorts.iter().map(|x| &x.when));
        for when in whens {
            holds(m, when.as_deref()).hash(&mut h);
        }
    }
    h.finish()
}

fn print_values(manifests: &[Arc<Manifest>], snapshot: &ExtSnapshot) -> u64 {
    // A handful of keys: compared as they are, cheaper than hashing each
    // of the many published ones.
    let keys: Vec<String> = read_keys(manifests).into_iter().collect();
    let mut h = DefaultHasher::new();
    if !keys.is_empty() {
        snapshot.game.iter().filter(|((_, key), _)| keys.contains(key)).for_each(|entry| entry.hash(&mut h));
    }
    h.finish()
}

fn print_lists(manifests: &[Arc<Manifest>], snapshot: &ExtSnapshot) -> u64 {
    let mut h = DefaultHasher::new();
    for m in manifests {
        for c in &m.contributes.collections {
            snapshot.get_list(&m.id, &c.from).hash(&mut h);
        }
    }
    h.finish()
}

/// What [`ExtViews`](super::ExtViews) were last gathered from.
#[derive(Default)]
pub(in crate::collection) struct BuiltFrom {
    /// The running extensions' manifests (as pointers), the generation of
    /// the user's switches and the library (as a pointer).
    inputs: (Vec<usize>, u64, usize),
    /// Each of [`SCOPES`]: its epoch and fingerprint as last read.
    scopes: [(u64, u64); 3],
}

impl BuiltFrom {
    /// Notes what the views would be gathered from now; true when it is not
    /// what they were gathered from last. A scope's fingerprint is taken
    /// again only once its epoch moved (or the extensions changed): a
    /// publish moves the epoch of its scope whatever it changed.
    pub fn update(&mut self, manifests: &[Arc<Manifest>], snapshot: &ExtSnapshot, prefs: u64, library: usize) -> bool {
        let inputs = (manifests.iter().map(|m| Arc::as_ptr(m) as usize).collect::<Vec<_>>(), prefs, library);
        let other_manifests = inputs.0 != self.inputs.0;
        let mut changed = inputs != self.inputs;
        for ((epoch_of, print), (epoch, last)) in SCOPES.iter().zip(&mut self.scopes) {
            let now = epoch_of(snapshot);
            if other_manifests || now != *epoch {
                *epoch = now;
                let fresh = print(manifests, snapshot);
                changed |= fresh != *last;
                *last = fresh;
            }
        }
        self.inputs = inputs;
        changed
    }
}

impl CollectionView {
    /// Drops the picks of what is gone (`ext_picks.rs`), then gathers the
    /// views again when what they read changed (one check a frame, from
    /// `render`) and lists the games again when that changes what the
    /// user's picks list.
    pub(in crate::collection) fn sync_ext_views(&mut self, cx: &mut Context<Self>) {
        self.sync_ext_picks(cx);
        let snapshot = hui::cached_snapshot();
        let manifests = hui::cached_manifests();
        let library = self.lib.as_ref().map_or(0, |l| Arc::as_ptr(l) as usize);
        if !self.ext_views_from.update(&manifests, &snapshot, hui::slots::generation(), library) {
            return;
        }
        let lib = self.lib.clone();
        let in_library = |key: &str| lib.as_ref().is_some_and(|l| l.get(key).is_some());
        let views = Rc::new(build(&manifests, &snapshot, &hui::slots::prefs(), &in_library, &self.ext_views));
        let relist = views.changes_list(&self.ext_views, &self.ui);
        self.ext_views = views;
        if relist {
            // A smart category's rules read no extension data: their members stay.
            self.refresh_search();
        }
    }
}
