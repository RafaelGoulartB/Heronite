//! Questions a script asks the user through a host call (`files.pick`,
//! `files.saveAs`, an optional permission): the worker thread that asks
//! blocks on a [`Reply`] until the interface answers.
//!
//! The pickers are the platform's file dialogs, shown by the service itself
//! (they need no view); the permission question is the Collection's
//! (`collection/ext_glue.rs`), and is refused at once when no window is open.

use std::path::{Path, PathBuf};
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
/// Dropping every clone without answering tells the asker nobody will.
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

/// How a question ended without an answer.
pub(super) enum Unanswered {
    TimedOut,
    /// Every holder of the [`Reply`] dropped it.
    Dismissed,
}

/// Waits for the answer of `rx`, at most [`ANSWER_TIMEOUT`].
pub(super) fn wait<T>(rx: &Receiver<T>) -> Result<T, Unanswered> {
    rx.recv_timeout(ANSWER_TIMEOUT).map_err(|e| match e {
        RecvTimeoutError::Timeout => Unanswered::TimedOut,
        RecvTimeoutError::Disconnected => Unanswered::Dismissed,
    })
}

/// Whether `path` has one of `filters` as its extension (lowercase, no dot);
/// no filters accept anything.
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

/// The save dialog's answer: `path` with the first filter as its extension
/// when it has none.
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
    use std::path::{Path, PathBuf};

    use super::{matches_filters, plain_file_name, wait, with_extension, Reply, Unanswered};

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
    fn dropping_every_reply_dismisses_the_question() {
        let (reply, rx) = Reply::<bool>::channel();
        drop(reply);
        assert!(matches!(wait(&rx), Err(Unanswered::Dismissed)));
    }

    #[test]
    fn filters_compare_extensions_without_case_or_dot() {
        let zip = vec!["zip".to_owned()];
        assert!(matches_filters(Path::new("/a/b.ZIP"), &zip));
        assert!(!matches_filters(Path::new("/a/b.txt"), &zip));
        assert!(!matches_filters(Path::new("/a/b"), &zip));
        assert!(matches_filters(Path::new("/a/b"), &[]));
        assert!(matches_filters(Path::new("/a/b.json"), &[".json".to_owned()]));
    }

    #[test]
    fn a_saved_name_gets_the_first_filter_when_it_has_no_extension() {
        let json = vec!["json".to_owned()];
        assert_eq!(with_extension(PathBuf::from("/x/out"), &json), PathBuf::from("/x/out.json"));
        assert_eq!(with_extension(PathBuf::from("/x/out.txt"), &json), PathBuf::from("/x/out.txt"));
        assert_eq!(with_extension(PathBuf::from("/x/out"), &[]), PathBuf::from("/x/out"));
    }

    #[test]
    fn a_suggested_name_never_names_a_folder() {
        assert_eq!(plain_file_name("../../etc/passwd"), "passwd");
        assert_eq!(plain_file_name("backup.zip"), "backup.zip");
        assert_eq!(plain_file_name(""), "file");
    }
}
