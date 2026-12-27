//! Read cached add-on indexes as soon as the library opens, then check the
//! lists that supplied installed packages. General extensions have their own
//! schedule because they also check for revoked versions.
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_themes::console::{self, ConsoleListCopy, ConsoleLists, InstalledConsoleTheme, HERONITE_CONSOLE_THEMES_LIST};
use heronite_themes::lists::ListLocation;

use crate::dialogs::metadata_update::hub::HubGlobal;

const FIRST_CHECK: Duration = Duration::from_secs(15);
pub(super) const RETRY: Duration = Duration::from_secs(5 * 60);
pub(super) const CHECK_EVERY: Duration = Duration::from_secs(12 * 60 * 60);
const RECENT: Duration = Duration::from_secs(60 * 60);

/// Manual refreshes read every configured list. An automatic check never
/// contacts a list with no installation from it, or one just read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Read {
    Cache,
    Installed,
    All,
}

impl Read {
    pub fn from_network(network: bool) -> Self {
        if network {
            Self::All
        } else {
            Self::Cache
        }
    }
}

/// Only a configured list that supplied a package is eligible. A clock
/// correction must not suppress update checks indefinitely.
pub(crate) fn due<'a>(url: &str, read_at: Option<SystemTime>, mut origins: impl Iterator<Item = &'a str>) -> bool {
    read_at.and_then(|t| t.elapsed().ok()).is_none_or(|age| age >= RECENT) && origins.any(|s| s == url)
}

fn own_list() -> String {
    if let Some(text) = crate::env::value("HERONITE_CONSOLE_THEMES_INDEX") {
        return match ListLocation::of(&text) {
            ListLocation::File(path) => ListLocation::File(std::path::absolute(&path).unwrap_or(path)).key(),
            address => address.key(),
        };
    }
    match checkout_index() {
        Some(index) => ListLocation::File(index).key(),
        None => HERONITE_CONSOLE_THEMES_LIST.to_owned(),
    }
}

/// `heronite-addons/mirror/themes/console/index.json` beside the folder of
/// the repository this build was made from (never in a release build).
#[cfg(debug_assertions)]
pub(crate) fn checkout_index() -> Option<PathBuf> {
    let addons = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent()?.parent()?.join("heronite-addons");
    Some(addons.join("mirror").join("themes").join("console").join("index.json")).filter(|p| p.is_file())
}

#[cfg(not(debug_assertions))]
pub(crate) fn checkout_index() -> Option<PathBuf> {
    None
}

/// Shared by the navigation menu and the console theme gallery. Install and
/// removal change the installed side independently of any ongoing download.
pub(crate) struct ConsoleCatalog {
    data: DataPaths,
    pub lists: ConsoleLists,
    pub copy: Option<ConsoleListCopy>,
    pub reading: bool,
    installed: Vec<InstalledConsoleTheme>,
    revision: u64,
    pub updates: usize,
}

struct GlobalCatalog(Entity<ConsoleCatalog>);
impl Global for GlobalCatalog {}

pub(crate) fn console_catalog(cx: &mut App) -> Entity<ConsoleCatalog> {
    if let Some(g) = cx.try_global::<GlobalCatalog>() {
        return g.0.clone();
    }
    let catalog = cx.new(|cx| {
        let mut c = ConsoleCatalog {
            data: DataPaths::detect(),
            lists: ConsoleLists::new(own_list(), heronite_metadata::http::Http::default()),
            copy: None,
            reading: false,
            installed: Vec::new(),
            revision: 0,
            updates: 0,
        };
        c.reload(cx);
        if !crate::env::flag("HERONITE_NO_UPDATE_CHECK") && !crate::env::flag("HERONITE_DISABLE_IDLE_JOBS") {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FIRST_CHECK).await;
                // A desktop can start before its connection is ready. A
                // second pass skips fresh lists and catches slow startups.
                for delay in [RETRY, CHECK_EVERY - RETRY].into_iter().cycle() {
                    if this.update(cx, |c, cx| c.check(cx)).is_err() {
                        break;
                    }
                    cx.background_executor().timer(delay).await;
                }
            })
            .detach();
        }
        c
    });
    cx.set_global(GlobalCatalog(catalog.clone()));
    catalog
}

impl ConsoleCatalog {
    fn check(&mut self, cx: &mut Context<Self>) {
        if due(&self.lists.list, self.copy.as_ref().and_then(|c| c.read_at), self.installed.iter().filter_map(|t| t.list())) {
            self.refresh(cx);
        }
        if let Some(themes) = super::themes_started(cx) {
            themes.update(cx, |t, cx| t.check_updates(cx));
        }
        if let Some(hub) = cx.try_global::<HubGlobal>().map(|g| g.0.clone()) {
            hub.update(cx, |h, cx| h.check_source_updates(cx));
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.updates = self.copy.as_ref().map_or(0, |copy| console::updates(copy, &self.installed).len());
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        let rev = self.revision;
        let (data, lists) = (self.data.clone(), self.lists.clone());
        let first = self.copy.is_none();
        cx.spawn(async move |this, cx| {
            let (installed, copy) =
                cx.background_spawn(async move { (console::list_installed(&data), first.then(|| lists.cached(&data))) }).await;
            this.update(cx, |c, cx| {
                if rev == c.revision {
                    c.installed = installed;
                    if c.copy.is_none() {
                        c.copy = copy;
                    }
                    c.changed(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.reading {
            return;
        }
        self.reading = true;
        let (data, lists) = (self.data.clone(), self.lists.clone());
        cx.spawn(async move |this, cx| {
            let copy = cx.background_spawn(async move { lists.refresh(&data) }).await;
            this.update(cx, |c, cx| {
                c.reading = false;
                c.copy = Some(copy);
                c.changed(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{due, SystemTime, RECENT};

    #[test]
    fn background_reads_only_stale_lists_that_supplied_an_install() {
        let source = "https://example.org/addons.json";
        let other = "https://example.net/addons.json";
        let now = SystemTime::now();
        let origins = || [None, Some(other), Some(source)].into_iter().flatten();
        assert!(!due(source, None, std::iter::empty()));
        assert!(!due(source, None, [other].into_iter()));
        assert!(!due(source, Some(now), origins()));
        assert!(due(source, None, origins()));
        assert!(due(source, Some(now - RECENT), origins()));
        assert!(due(source, Some(now + RECENT), origins()));
    }
}
