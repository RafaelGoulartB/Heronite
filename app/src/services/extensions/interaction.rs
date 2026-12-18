use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::*;
use heronite_ext::library_host::{PickRequest, SaveAsRequest};
use heronite_ext::manifest::PickKind;

use super::ExtensionsService;

/// How long a worker thread waits for the user.
pub(super) const ANSWER_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The way back of a question: whoever shows it sends the answer once.
pub struct Reply<T>(Arc<Mutex<Option<SyncSender<T>>>>);

impl<T> Reply<T> {
    pub(super) fn channel() -> (Self, Receiver<T>) {
        let (tx, rx) = sync_channel(1);
        (Self(Arc::new(Mutex::new(Some(tx)))), rx)
    }

    /// Gives the answer (only the first one counts).
    pub fn send(&self, answer: T) {
        if let Some(tx) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(answer);
        }
    }
}

impl<T> Clone for Reply<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> PartialEq for Reply<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> std::fmt::Debug for Reply<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reply")
    }
}

/// The questions the host's worker threads wait on, by extension: an extension that goes away has its own dismissed at once.
#[derive(Default)]
pub(super) struct UserWaits {
    next: AtomicU64,
    open: Mutex<Vec<(u64, String, Box<dyn Fn() + Send>)>>,
}

impl UserWaits {
    /// Notes that `ext_id` waits on `reply` until the guard drops. Only a weak hold: the question still ends, dismissed, when whoever shows it drops it.
    pub(super) fn open<T: Send + 'static>(&self, ext_id: &str, reply: &Reply<T>) -> OpenWait<'_> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let weak = Arc::downgrade(&reply.0);
        // The sender dropped: the one who waits sees the question dismissed, and a later answer goes nowhere.
        let dismiss = move || {
            if let Some(tx) = weak.upgrade() {
                drop(tx.lock().unwrap_or_else(|e| e.into_inner()).take());
            }
        };
        self.open.lock().unwrap_or_else(|e| e.into_inner()).push((id, ext_id.to_owned(), Box::new(dismiss)));
        OpenWait { waits: self, id }
    }

    /// Dismisses every question `ext_id` waits on; gives how many.
    pub(super) fn dismiss(&self, ext_id: &str) -> usize {
        let gone: Vec<_> = {
            let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
            let (gone, kept) = std::mem::take(&mut *open).into_iter().partition(|(_, id, _)| id == ext_id);
            *open = kept;
            gone
        };
        for (_, _, dismiss) in &gone {
            dismiss();
        }
        gone.len()
    }
}

/// A question waited on ([`UserWaits::open`]).
pub(super) struct OpenWait<'a> {
    waits: &'a UserWaits,
    id: u64,
}

impl Drop for OpenWait<'_> {
    fn drop(&mut self) {
        self.waits.open.lock().unwrap_or_else(|e| e.into_inner()).retain(|(id, ..)| *id != self.id);
    }
}

pub(super) enum Unanswered {
    TimedOut,
    /// Every holder of the [`Reply`] dropped it, or its extension went away ([`UserWaits::dismiss`]).
    Dismissed,
}

/// Waits for the answer of `rx`, at most [`ANSWER_TIMEOUT`].
pub(super) fn wait<T>(rx: &Receiver<T>) -> Result<T, Unanswered> {
    rx.recv_timeout(ANSWER_TIMEOUT).map_err(|e| match e {
        RecvTimeoutError::Timeout => Unanswered::TimedOut,
        RecvTimeoutError::Disconnected => Unanswered::Dismissed,
    })
}

/// Whether `path` has one of `filters` as its extension (lowercase, no dot); no filters accept anything.
pub(super) fn matches_filters(path: &Path, filters: &[String]) -> bool {
    if filters.is_empty() {
        return true;
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    filters.iter().any(|f| f.trim_start_matches('.').eq_ignore_ascii_case(&ext))
}

/// `name` as a file name: no folder, never empty.
pub(super) fn plain_file_name(name: &str) -> String {
    Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "file".into())
}

/// The save dialog's answer: `path` with the first filter as its extension when it has none.
pub(super) fn with_extension(path: PathBuf, filters: &[String]) -> PathBuf {
    match (path.extension(), filters.first()) {
        (None, Some(ext)) => path.with_extension(ext.trim_start_matches('.')),
        _ => path,
    }
}

impl ExtensionsService {
    /// Shows the platform's folder or file chooser for `req` and answers `reply`.
    pub(super) fn pick_path(&mut self, req: PickRequest, reply: Reply<Result<Option<PathBuf>, String>>, cx: &mut Context<Self>) {
        let directory = req.kind == PickKind::Folder;
        // A parent grant always says so: the script's title cannot hide it.
        let prompt = match req.title.clone().filter(|t| !t.is_empty() && !req.grant_parent) {
            Some(t) => t,
            None => crate::ui::hui::effects::pick_prompt(directory, req.grant_parent).to_owned(),
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |_, _| {
            let answer = match rx.await {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(p) if !directory && !matches_filters(&p, &req.filters) => {
                        Err(format!("choose a file of type {}", req.filters.join(", ")))
                    }
                    other => Ok(other),
                },
                Ok(Ok(None)) => Ok(None),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("the file chooser was closed".to_owned()),
            };
            reply.send(answer);
        })
        .detach();
    }

    /// Shows the platform's save dialog for `req` and answers `reply`.
    pub(super) fn save_as(&mut self, req: SaveAsRequest, reply: Reply<Result<Option<PathBuf>, String>>, cx: &mut Context<Self>) {
        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
        let name = plain_file_name(&req.suggested_name);
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn(async move |_, _| {
            let answer = match rx.await {
                Ok(Ok(Some(path))) => Ok(Some(with_extension(path, &req.filters))),
                Ok(Ok(None)) => Ok(None),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("the save dialog was closed".to_owned()),
            };
            reply.send(answer);
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring `gpui_kit`'s own `test` macro over `#[test]`.

    use super::{plain_file_name, wait, Reply, Unanswered, UserWaits};

    #[test]
    fn an_extension_that_goes_away_has_its_own_questions_dismissed() {
        let waits = UserWaits::default();
        let (mine, my_rx) = Reply::<u8>::channel();
        let (other, other_rx) = Reply::<u8>::channel();
        let _mine = waits.open("gone", &mine);
        let _other = waits.open("stays", &other);
        assert_eq!(waits.dismiss("gone"), 1);
        assert!(matches!(wait(&my_rx), Err(Unanswered::Dismissed)), "answered at once");
        mine.send(1);
        other.send(2);
        assert!(matches!(wait(&other_rx), Ok(2)), "another extension's question stays");
        assert_eq!(waits.dismiss("gone"), 0);
        drop(_other);
        assert_eq!(waits.dismiss("stays"), 0, "a question answered is no longer waited on");

        let (dropped, rx) = Reply::<u8>::channel();
        let _waiting = waits.open("shown", &dropped);
        drop(dropped);
        assert!(matches!(wait(&rx), Err(Unanswered::Dismissed)), "closed by whoever showed it: not held open by the list");
    }

    #[test]
    fn the_first_answer_is_the_only_one() {
        let (reply, rx) = Reply::channel();
        let clone = reply.clone();
        assert_eq!(reply, clone);
        clone.send(1);
        reply.send(2);
        assert!(matches!(wait(&rx), Ok(1)));
    }

    #[test]
    fn a_suggested_name_never_names_a_folder() {
        assert_eq!(plain_file_name("../../etc/passwd"), "passwd");
        assert_eq!(plain_file_name("backup.zip"), "backup.zip");
        assert_eq!(plain_file_name(""), "file");
    }
}
