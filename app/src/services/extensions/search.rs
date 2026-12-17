//! The command palette's searches of the extensions (`onSearch`).
//!
//! One `onSearch` of an extension runs at a time. A query asked while one
//! runs waits, and a newer one takes its place (only the latest waits); a
//! call is never stopped half-way: one the palette no longer needs runs to
//! its end and its answer is dropped. A call made unneeded that way is no
//! failure of the extension; a script error, a turn over its budget or a call
//! over its time count as any handler's do (the supervisor counts them).
//!
//! The call carries no user gesture: `onSearch` may ask the host for what
//! its permissions allow (`http`, `games.query`...), but not open a surface,
//! a file chooser or a page. Only the chosen item's command, run as the user
//! chose it, may.

use futures::channel::oneshot;
use gpui_kit::*;
use heronite_ext::search::{self, SearchAnswer};

use super::{disabled_error, ExtensionsService};

/// One extension's searches: whether a call runs, and the query that waits.
#[derive(Default)]
pub(super) struct SearchQueue {
    running: bool,
    next: Option<Queued>,
}

struct Queued {
    search_id: String,
    query: String,
    reply: oneshot::Sender<Result<SearchAnswer, String>>,
}

impl ExtensionsService {
    /// Asks the search `search_id` of `ext_id` about `query` (what the user
    /// typed after its keyword, [`search::query_text`]). The answer's items
    /// that break a rule are left out and logged; a failure is logged too.
    pub fn search(&mut self, ext_id: &str, search_id: &str, query: &str, cx: &mut Context<Self>) -> Task<Result<SearchAnswer, String>> {
        if self.manager.is_none() {
            return Task::ready(Err(disabled_error()));
        }
        let declared = self
            .installed_ext(ext_id)
            .filter(|e| e.enabled())
            .and_then(|e| e.manifest.as_ref())
            .is_some_and(|m| m.contributes.search.iter().any(|s| s.id == search_id));
        if !declared {
            return Task::ready(Err(format!("{ext_id} has no search {search_id}")));
        }
        let (reply, answer) = oneshot::channel();
        let queued = Queued { search_id: search_id.to_owned(), query: query.to_owned(), reply };
        let slot = self.searches.entry(ext_id.to_owned()).or_default();
        if slot.running {
            // The query that waited (if any) gets no answer: its sender is dropped.
            slot.next = Some(queued);
        } else {
            self.run_search(ext_id.to_owned(), queued, cx);
        }
        cx.background_spawn(async move { answer.await.unwrap_or_else(|_| Err("a newer search took its place".to_owned())) })
    }

    fn run_search(&mut self, ext_id: String, queued: Queued, cx: &mut Context<Self>) {
        let manager = self.manager.clone();
        let manifest = self.installed_ext(&ext_id).and_then(|e| e.manifest.clone());
        let (Some(manager), Some(manifest)) = (manager, manifest) else {
            let _ = queued.reply.send(Err(format!("{ext_id} is not installed")));
            return;
        };
        self.searches.entry(ext_id.clone()).or_default().running = true;
        cx.spawn(async move |this, cx| {
            let Queued { search_id, query, reply } = queued;
            let id = ext_id.clone();
            let payload = search::payload(&search_id, &query);
            let result = cx.background_spawn(async move { manager.invoke(&id, search::HANDLER, payload, search::options()) }).await;
            let answer = result.map_err(|e| e.to_string()).and_then(|value| search::read_answer(&manifest, &value));
            // The query is what the user typed: it stays out of the log.
            match &answer {
                Ok(a) => {
                    for why in &a.dropped {
                        log::info!("extension {ext_id}: search {search_id}: an item of its answer was left out: {why}");
                    }
                }
                Err(e) => log::warn!("extension {ext_id}: search {search_id} gave no answer: {e}"),
            }
            let _ = reply.send(answer);
            this.update(cx, |this, cx| {
                let next = this.searches.get_mut(&ext_id).and_then(|slot| {
                    slot.running = false;
                    slot.next.take()
                });
                // Nobody waits for it any more (the palette closed, or left the search): it does not run.
                if let Some(next) = next.filter(|n| !n.reply.is_canceled()) {
                    this.run_search(ext_id, next, cx);
                }
            })
            .ok();
        })
        .detach();
    }
}
