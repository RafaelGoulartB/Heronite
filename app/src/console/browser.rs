use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::maintenance::human_size;
use heronite_storage::disks::Drive;

use super::kit::{self, u};
use super::list::{ListNav, Outcome, Row};
use super::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::theme;
use heronite_i18n::{tr, trc};

#[derive(Clone, Debug, PartialEq)]
pub enum PickKind {
    Folder,
    /// Files with one of these extensions (lower case, no dot); empty = any.
    File(Vec<String>),
    /// Select several files, then confirm the selection.
    Files(Vec<String>),
}

pub enum BrowserEvent {
    Picked(PathBuf),
    PickedMany(Vec<PathBuf>),
    Cancel,
}

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
}

/// What the picker lists.
enum Shown {
    /// The entries of [`Browser::dir`].
    Folder,
    /// The home folder and the drives (`None` while they are read): above every drive's root, as This PC is in File Explorer.
    Drives(Option<Vec<Drive>>),
}

pub struct Browser {
    title: SharedString,
    kind: PickKind,
    dir: PathBuf,
    entries: Vec<Entry>,
    loading: bool,
    error: Option<String>,
    shown: Shown,
    nav: ListNav,
    selected: Vec<PathBuf>,
}

impl EventEmitter<BrowserEvent> for Browser {}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

fn read_dir(dir: &Path, kind: &PickKind) -> Result<Vec<Entry>, String> {
    let mut out: Vec<Entry> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let path = e.path();
            let dir = path.is_dir();
            let keep = dir
                || match kind {
                    PickKind::Folder => false,
                    PickKind::File(exts) | PickKind::Files(exts) => {
                        exts.is_empty()
                            || path.extension().and_then(|x| x.to_str()).is_some_and(|x| exts.iter().any(|w| w.eq_ignore_ascii_case(x)))
                    }
                };
            keep.then_some(Entry { name, path, dir })
        })
        .collect();
    out.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(out)
}

/// Index of the place in `roots` that holds `dir` most closely (the deepest one it is inside), ignoring case on Windows.
fn holder(dir: &Path, roots: &[PathBuf]) -> Option<usize> {
    let key = |p: &Path| if cfg!(windows) { PathBuf::from(p.to_string_lossy().to_lowercase()) } else { p.to_path_buf() };
    let dir = key(dir);
    roots.iter().enumerate().filter(|(_, r)| dir.starts_with(key(r))).max_by_key(|(_, r)| r.components().count()).map(|(i, _)| i)
}

fn drive_rows(drives: &[Drive]) -> Vec<Row> {
    let mut rows = vec![Row::action("home", trc!("folder", "Home")).icon(Icon::Home)];
    for (i, d) in drives.iter().enumerate() {
        let id = SharedString::from(format!("d{i}"));
        let row = match d.space {
            Some((total, free)) => {
                Row::info(id, d.name.clone(), tr!("{free} free of {total}", free = human_size(free), total = human_size(total)))
            }
            None => Row::action(id, d.name.clone()),
        };
        rows.push(row.icon(Icon::FaHardDrive).desc(d.detail.clone().unwrap_or_default()));
    }
    rows
}

impl Browser {
    /// Starts at `start` (or its closest existing parent, or home).
    pub fn new(title: impl Into<SharedString>, kind: PickKind, start: Option<&Path>, cx: &mut Context<Self>) -> Self {
        let mut dir = start.map(Path::to_path_buf).unwrap_or_else(home);
        while !dir.is_dir() {
            match dir.parent() {
                Some(p) => dir = p.to_path_buf(),
                None => {
                    dir = home();
                    break;
                }
            }
        }
        let mut this = Self {
            title: title.into(),
            kind,
            dir: dir.clone(),
            entries: Vec::new(),
            loading: true,
            error: None,
            shown: Shown::Folder,
            nav: ListNav::default(),
            selected: Vec::new(),
        };
        this.open(dir, cx);
        this
    }

    fn open(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.dir = dir.clone();
        self.shown = Shown::Folder;
        self.loading = true;
        self.nav.reset();
        let kind = self.kind.clone();
        cx.spawn(async move |this, cx| {
            let d = dir.clone();
            let read = cx.background_spawn(async move { read_dir(&d, &kind) }).await;
            this.update(cx, |this, cx| {
                if this.dir != dir {
                    return;
                }
                this.loading = false;
                match read {
                    Ok(list) => {
                        this.entries = list;
                        this.error = None;
                    }
                    Err(e) => {
                        this.entries.clear();
                        this.error = Some(e);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Lists the drives, read again each time (a USB stick may have come or gone); the focus goes to the place the folder shown was in.
    fn open_drives(&mut self, cx: &mut Context<Self>) {
        self.shown = Shown::Drives(None);
        self.nav.reset();
        cx.spawn(async move |this, cx| {
            let drives = cx.background_spawn(async move { heronite_storage::disks::drives() }).await;
            this.update(cx, |this, cx| {
                if !matches!(this.shown, Shown::Drives(None)) {
                    return;
                }
                let roots: Vec<PathBuf> = std::iter::once(home()).chain(drives.iter().map(|d| d.root.clone())).collect();
                let rows = drive_rows(&drives);
                if let Some(i) = holder(&this.dir, &roots) {
                    this.nav.focus_id(&rows, &rows[i].id);
                }
                this.shown = Shown::Drives(Some(drives));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn rows(&self) -> Vec<Row> {
        match &self.shown {
            Shown::Drives(drives) => drives.as_deref().map(drive_rows).unwrap_or_default(),
            Shown::Folder => {
                let mut rows = Vec::new();
                if self.kind == PickKind::Folder {
                    rows.push(Row::action("use", tr!("Use this folder")).icon(Icon::Check));
                }
                let multiple = matches!(self.kind, PickKind::Files(_));
                if multiple {
                    let count = self.selected.len();
                    rows.push(Row::action("done", tr!("Add tracks")).icon(Icon::Check).desc(count.to_string()).enabled(count > 0));
                }
                for (i, e) in self.entries.iter().enumerate() {
                    let mut row = Row::action(SharedString::from(format!("e{i}")), e.name.clone()).icon(if e.dir {
                        Icon::Folder
                    } else if multiple {
                        Icon::MusicNote
                    } else {
                        Icon::Description
                    });
                    if multiple && !e.dir && self.selected.contains(&e.path) {
                        row = row.action_icon(Icon::Check);
                    }
                    rows.push(row);
                }
                rows
            }
        }
    }

    /// Up to the parent; from a drive's root (`C:\`, `/`, `\\server\share`) to the drives.
    fn up(&mut self, cx: &mut Context<Self>) {
        match self.dir.parent() {
            Some(p) => self.open(p.to_path_buf(), cx),
            None => self.open_drives(cx),
        }
    }

    fn activate(&mut self, id: &str, cx: &mut Context<Self>) {
        if id == "done" && !self.selected.is_empty() {
            cx.emit(BrowserEvent::PickedMany(self.selected.clone()));
        } else if id == "use" {
            cx.emit(BrowserEvent::Picked(self.dir.clone()));
        } else if id == "home" {
            self.open(home(), cx);
        } else if let Some(i) = id.strip_prefix('d').and_then(|i| i.parse::<usize>().ok()) {
            let root = match &self.shown {
                Shown::Drives(Some(drives)) => drives.get(i).map(|d| d.root.clone()),
                _ => None,
            };
            if let Some(root) = root {
                self.open(root, cx);
            }
        } else if let Some(e) = id.strip_prefix('e').and_then(|i| i.parse::<usize>().ok()).and_then(|i| self.entries.get(i).cloned()) {
            if e.dir {
                self.open(e.path, cx);
            } else if matches!(self.kind, PickKind::Files(_)) {
                if let Some(at) = self.selected.iter().position(|p| p == &e.path) {
                    self.selected.remove(at);
                } else {
                    self.selected.push(e.path);
                }
            } else {
                cx.emit(BrowserEvent::Picked(e.path));
            }
        }
    }
}

impl PadTarget for Browser {
    fn on_pad(&mut self, pad: Pad, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let drives = matches!(self.shown, Shown::Drives(_));
        match pad {
            // Nothing is above the drives: B leaves, as it did on a root before.
            Pad::B if drives => cx.emit(BrowserEvent::Cancel),
            Pad::B => self.up(cx),
            Pad::Y if drives => self.open(home(), cx),
            Pad::Y => self.open_drives(cx),
            Pad::X if self.kind == PickKind::Folder && !drives => cx.emit(BrowserEvent::Picked(self.dir.clone())),
            Pad::X if matches!(self.kind, PickKind::Files(_)) && !self.selected.is_empty() => {
                cx.emit(BrowserEvent::PickedMany(self.selected.clone()));
            }
            Pad::Start => cx.emit(BrowserEvent::Cancel),
            _ => {
                let rows = self.rows();
                match self.nav.on_pad(pad, &rows) {
                    Outcome::Activate(id) => self.activate(&id, cx),
                    Outcome::Ignored => return false,
                    _ => {}
                }
            }
        }
        cx.notify();
        true
    }

    fn hints(&self, _: &App) -> Vec<Hint> {
        if matches!(self.shown, Shown::Drives(_)) {
            return vec![hint(Btn::A, tr!("Open")), hint(Btn::Y, trc!("folder", "Home")), hint(Btn::B, tr!("Cancel"))];
        }
        let multiple = matches!(self.kind, PickKind::Files(_));
        let mut h = vec![hint(Btn::A, if multiple { tr!("Select") } else { tr!("Open") })];
        if multiple {
            h.push(hint(Btn::X, tr!("Add tracks")));
        }
        if self.kind == PickKind::Folder {
            h.push(hint(Btn::X, tr!("Use this folder")));
        }
        h.extend([hint(Btn::Y, tr!("Drives")), hint(Btn::B, tr!("Up")), hint(Btn::Start, tr!("Cancel"))]);
        h
    }
}

impl Render for Browser {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows();
        let (loading, place) = match &self.shown {
            Shown::Drives(drives) => (drives.is_none(), tr!("Drives").to_string()),
            Shown::Folder => (self.loading, self.dir.display().to_string()),
        };
        let body: AnyElement = if loading {
            kit::body_text(tr!("Reading\u{2026}")).px(u(22.)).into_any_element()
        } else if let (Shown::Folder, Some(err)) = (&self.shown, &self.error) {
            kit::body_text(tr!("Cannot open this folder: {err}", err)).px(u(22.)).into_any_element()
        } else {
            self.nav.render("console-browser", &rows, true).flex_1().min_h_0().into_any_element()
        };
        div().absolute().inset_0().child(kit::scrim()).child(
            div().absolute().inset_0().flex().justify_center().py(u(40.)).child(kit::panel_in(
                "browser-panel",
                div()
                    .w(u(860.))
                    .flex()
                    .flex_col()
                    .gap(u(12.))
                    .p(u(24.))
                    .rounded(u(24.))
                    .bg(theme::console_sidebar())
                    .border_1()
                    .border_color(kit::ink(0.1))
                    .child(kit::title(self.title.clone(), 24.))
                    .child(div().text_size(u(14.)).text_color(theme::text_muted()).truncate().child(place))
                    .shadow(kit::shadow(0.5, 18., 48.))
                    .child(div().flex().flex_col().flex_1().min_h_0().child(body)),
            )),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use heronite_data::maintenance::human_size;
    use heronite_i18n::tr;
    use heronite_storage::disks::Drive;

    use super::{drive_rows, holder};
    use crate::console::list::Value;

    #[test]
    fn the_drives_list_focuses_the_place_holding_the_folder() {
        let (home, c, e) = if cfg!(windows) {
            (PathBuf::from(r"C:\Users\jox"), PathBuf::from(r"C:\"), PathBuf::from(r"E:\"))
        } else {
            (PathBuf::from("/home/jox"), PathBuf::from("/"), PathBuf::from("/run/media/jox/E"))
        };
        let roots = [home.clone(), c.clone(), e.clone()];
        assert_eq!(holder(&home.join("Games"), &roots), Some(0), "home is deeper than its drive");
        assert_eq!(holder(&e.join("Games"), &roots), Some(2));
        assert_eq!(holder(&c.join("Program Files"), &roots), Some(1));
        assert_eq!(holder(&e, &roots), Some(2));
        if cfg!(windows) {
            assert_eq!(holder(Path::new(r"e:\games"), &roots), Some(2), "a drive letter in either case");
            assert_eq!(holder(Path::new(r"\\nas\roms"), &roots), None);
        }
    }

    #[test]
    fn a_drive_shows_its_space_and_where_it_is() {
        let drive = |space| Drive {
            root: PathBuf::from("/run/media/deck/SD"),
            name: "SD".into(),
            detail: Some("/run/media/deck/SD".into()),
            space,
        };
        let rows = drive_rows(&[drive(Some((2048, 1024))), drive(None)]);
        assert_eq!(rows.iter().map(|r| r.id.as_ref()).collect::<Vec<_>>(), ["home", "d0", "d1"]);
        let space = tr!("{free} free of {total}", free = human_size(1024), total = human_size(2048));
        assert_eq!(rows[1].value, Value::Info(space.into()));
        assert_eq!(rows[1].desc.as_deref(), Some("/run/media/deck/SD"));
        // A network drive is not asked its space: a plain row.
        assert_eq!(rows[2].value, Value::Action);
    }
}
