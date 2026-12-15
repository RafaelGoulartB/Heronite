use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
use ashpd::desktop::screenshot::Screenshot;
use ashpd::zbus;
use futures_util::future::{select, Either};
use futures_util::StreamExt;
use heronite_i18n::tr;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Id of the screenshot shortcut in its portal session.
pub const SHORTCUT_ID: &str = "game-screenshot";

const REGISTER_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(20);

/// Hears how the registration went. A desktop behind the portal picks the
/// keys itself (the trigger asked for is a suggestion, and one it remembers
/// from an earlier time wins): `Ok` carries what it says triggers the
/// shortcut, `None` when it names no key.
pub type Ready = Box<dyn FnOnce(Result<Option<String>, String>) + Send>;

static CONNECTION: Mutex<Option<zbus::Connection>> = Mutex::new(None);

fn connection(app_id: Option<&str>) -> Result<zbus::Connection, String> {
    let mut shared = CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(connection) = shared.as_ref() {
        return Ok(connection.clone());
    }
    let (connection, registered) = pollster::block_on(async {
        let connection = zbus::Connection::session().await.map_err(|e| e.to_string())?;
        let registered = match app_id {
            Some(id) => register(&connection, id).await,
            None => true,
        };
        Ok::<_, String>((connection, registered))
    })?;
    if registered {
        *shared = Some(connection.clone());
    }
    Ok(connection)
}

async fn register(connection: &zbus::Connection, id: &str) -> bool {
    let parsed = match id.parse::<ashpd::AppID>() {
        Ok(parsed) => parsed,
        Err(e) => {
            log::warn!("invalid portal app id {id:?}: {e}");
            return false;
        }
    };
    let register = ashpd::register_host_app_with_connection(connection.clone(), parsed);
    match unless(register, async_io::Timer::after(REGISTER_TIMEOUT)).await {
        Some(Ok(())) => {
            log::info!("registered with the desktop portal as {id}");
            true
        }
        Some(Err(e)) => {
            log::warn!("the desktop portal did not register the app as {id}: {e}");
            false
        }
        None => {
            log::warn!("the desktop portal did not answer the registration as {id} in time");
            false
        }
    }
}

fn shortcut_error(error: &ashpd::Error) -> String {
    use ashpd::desktop::ResponseError;
    use ashpd::PortalError;
    match error {
        ashpd::Error::PortalNotFound(_) => tr!("This desktop has no global shortcuts service").into(),
        ashpd::Error::Portal(PortalError::NotAllowed(reason)) if is_missing_app_id(reason) => {
            tr!("The desktop refused the shortcut: it could not tell that Heronite asked for it").into()
        }
        ashpd::Error::Response(ResponseError::Cancelled) => tr!("The shortcut was not approved in the desktop's dialog").into(),
        other => other.to_string(),
    }
}

fn is_missing_app_id(reason: &str) -> bool {
    reason.to_ascii_lowercase().contains("app id")
}

/// A live GlobalShortcuts session on its own thread.
pub struct PortalShortcut {
    stop: Option<futures_channel::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PortalShortcut {
    /// Binds `trigger` as the shortcut `id` and calls `on_activated` for
    /// each press. `on_ready` receives the registration result once, or
    /// never when the shortcut is stopped before the desktop answered.
    pub fn start(
        app_id: Option<String>,
        (id, description): (&'static str, &'static str),
        trigger: String,
        on_activated: Arc<dyn Fn() + Send + Sync>,
        on_ready: Ready,
    ) -> Self {
        let (stop_tx, stop_rx) = futures_channel::oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("heronite-shortcut-portal".into())
            .spawn(move || match connection(app_id.as_deref()) {
                Ok(connection) => pollster::block_on(run(connection, id, description, trigger, on_activated, on_ready, stop_rx)),
                Err(e) => on_ready(Err(e)),
            })
            .ok();
        Self { stop: Some(stop_tx), thread }
    }

    /// Closes the portal session and joins the thread.
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for PortalShortcut {
    fn drop(&mut self) {
        self.stop();
    }
}

fn bound_trigger<'a>(bound: impl IntoIterator<Item = (&'a str, &'a str)>, id: &str) -> Option<String> {
    bound.into_iter().find(|(bound_id, _)| *bound_id == id).map(|(_, trigger)| trigger.trim().to_owned()).filter(|t| !t.is_empty())
}

async fn unless<T, O>(future: impl Future<Output = T>, other: impl Future<Output = O> + Unpin) -> Option<T> {
    futures_util::pin_mut!(future);
    match select(future, other).await {
        Either::Left((value, _)) => Some(value),
        Either::Right(_) => None,
    }
}

fn refused(id: &str, on_ready: Ready, error: &ashpd::Error) {
    log::warn!("the desktop portal refused the shortcut {id}: {error}");
    on_ready(Err(shortcut_error(error)));
}

async fn run(
    connection: zbus::Connection,
    id: &'static str,
    description: &'static str,
    trigger: String,
    on_activated: Arc<dyn Fn() + Send + Sync>,
    on_ready: Ready,
    mut stop: futures_channel::oneshot::Receiver<()>,
) {
    let setup = async {
        let shortcuts = GlobalShortcuts::with_connection(connection).await?;
        let session = shortcuts.create_session(Default::default()).await?;
        Ok::<_, ashpd::Error>((shortcuts, session))
    };
    let (shortcuts, session) = match unless(setup, &mut stop).await {
        Some(Ok(v)) => v,
        Some(Err(e)) => return refused(id, on_ready, &e),
        None => return,
    };
    let bind = async {
        let activated = shortcuts.receive_activated().await?;
        let request = shortcuts
            .bind_shortcuts(
                &session,
                &[NewShortcut::new(id, description).preferred_trigger(trigger.as_str())],
                None,
                BindShortcutsOptions::default(),
            )
            .await?;
        let trigger = bound_trigger(request.response()?.shortcuts().iter().map(|s| (s.id(), s.trigger_description())), id);
        Ok::<_, ashpd::Error>((activated, trigger))
    };
    match unless(bind, &mut stop).await {
        Some(Ok((mut activated, trigger))) => {
            on_ready(Ok(trigger));
            while let Either::Left((Some(a), _)) = select(activated.next(), &mut stop).await {
                if a.shortcut_id() == id {
                    on_activated();
                }
            }
        }
        Some(Err(e)) => refused(id, on_ready, &e),
        // Stopped while the desktop still held the bind.
        None => {}
    }
    match unless(session.close(), async_io::Timer::after(CLOSE_TIMEOUT)).await {
        Some(Ok(())) => {}
        Some(Err(e)) => log::debug!("closing the session of the shortcut {id}: {e}"),
        None => log::warn!("the desktop portal did not close the session of the shortcut {id} in time"),
    }
}

/// `org.freedesktop.portal.Screenshot` (non-interactive): path of the PNG the
/// portal wrote. `app_id`: see [`connection`] (the desktop keeps the
/// permission to capture under it). Gives up after [`SCREENSHOT_TIMEOUT`].
pub fn screenshot(app_id: Option<&str>) -> Result<PathBuf, String> {
    let connection = connection(app_id)?;
    pollster::block_on(async {
        let request = async { Screenshot::request().interactive(false).connection(Some(connection)).send().await?.response() };
        let response = match unless(request, async_io::Timer::after(SCREENSHOT_TIMEOUT)).await {
            Some(response) => response.map_err(|e| e.to_string())?,
            None => return Err(tr!("The desktop did not answer in time (it may be asking for permission in a dialog)").into()),
        };
        file_uri_to_path(response.uri().as_str()).ok_or_else(|| format!("unsupported screenshot uri {}", response.uri()))
    })
}

/// `file:///a%20b.png` -> `/a b.png`.
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = (bytes[i] == b'%' && i + 2 < bytes.len())
            .then(|| std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()))
            .flatten();
        if let Some(b) = decoded {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_ends_when_it_is_stopped_or_late() {
        let never = std::future::pending::<u8>;
        let (stop, mut stopped) = futures_channel::oneshot::channel::<()>();
        stop.send(()).unwrap();
        assert_eq!(pollster::block_on(unless(never(), &mut stopped)), None);
        let (stop, mut stopped) = futures_channel::oneshot::channel::<()>();
        drop(stop);
        assert_eq!(pollster::block_on(unless(never(), &mut stopped)), None);
        assert_eq!(pollster::block_on(unless(never(), async_io::Timer::after(Duration::from_millis(20)))), None);
        assert_eq!(pollster::block_on(unless(async { 7 }, async_io::Timer::after(Duration::from_secs(30)))), Some(7));
    }
}
