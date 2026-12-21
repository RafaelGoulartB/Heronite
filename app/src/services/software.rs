//! The software tools the user added (`heronite_data::software`): the list
//! the ☰ menu, the Software page and console mode show, the programs found
//! on the computer to pick more from, and their icons.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui_kit::*;
use heronite_data::software::{sync_library, Launch, SoftwareFile, Tool};
use heronite_data::{AppPaths, DataPaths, Library};
use heronite_i18n::tr;
use heronite_software::{icons, Games, Program};

/// Pixels of an icon held in memory: 32 points on a 2x screen.
const ICON: u32 = 64;

pub enum SoftwareEvent {
    /// The tools listed in the Collection changed.
    LibraryChanged,
    /// What to tell the user, and whether it is an error.
    Toast(String, bool),
}

pub struct Software {
    paths: DataPaths,
    icon_dir: PathBuf,
    file: SoftwareFile,
    /// The last change applied (see [`Applied::order`]).
    order: u64,
    /// The programs of this computer; `None` until they were looked for.
    found: Option<Vec<Program>>,
    scanning: bool,
    error: Option<String>,
    icons: HashMap<String, Arc<RenderImage>>,
}

impl EventEmitter<SoftwareEvent> for Software {}

/// The file as a change left it.
struct Applied {
    /// Changes run one at a time, but end on the UI thread in any order: the
    /// highest is the newest.
    order: u64,
    file: SoftwareFile,
    icons: Vec<(String, Arc<RenderImage>)>,
    library: bool,
}

/// Changes `software.json`, then draws what the new tools need and has the
/// Collection follow. Blocking.
fn apply(paths: &DataPaths, icon_dir: &Path, change: impl FnOnce(&mut SoftwareFile)) -> anyhow::Result<Applied> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    static ORDER: AtomicU64 = AtomicU64::new(0);
    let _running = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let file = SoftwareFile::update(paths, change)?;
    let icons = file.tools.iter().filter_map(|t| Some((t.id.clone(), load_icon(icon_dir, &t.id, &t.launch, None)?))).collect();
    let library = sync_library(paths, |id| icons::ensure_cover(icon_dir, id).map(|p| p.to_string_lossy().into_owned()))?;
    Ok(Applied { order: ORDER.fetch_add(1, Ordering::SeqCst) + 1, file, icons, library })
}

fn load_icon(dir: &Path, id: &str, launch: &Launch, named: Option<&str>) -> Option<Arc<RenderImage>> {
    let picture = image::open(icons::ensure(dir, id, launch, named)?).ok()?;
    let mut picture = picture.resize(ICON, ICON, image::imageops::FilterType::Lanczos3).into_rgba8();
    // GPUI draws BGRA.
    picture.pixels_mut().for_each(|p| p.0.swap(0, 2));
    Some(Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(picture)])))
}

impl Software {
    pub fn new(paths: DataPaths, cx: &mut Context<Self>) -> Self {
        let icon_dir = icons::dir(&AppPaths::for_data(&paths));
        let file = SoftwareFile::load(&paths);
        let mut this = Self { paths, icon_dir, file, order: 0, found: None, scanning: false, error: None, icons: HashMap::new() };
        if !this.file.tools.is_empty() {
            // The icons, and the covers when the cache was emptied.
            this.change(|_| {}, cx);
        }
        this
    }

    pub fn tools(&self) -> &[Tool] {
        &self.file.tools
    }

    pub fn in_library(&self) -> bool {
        self.file.in_library
    }

    pub fn found(&self) -> Option<&[Program]> {
        self.found.as_deref()
    }

    pub fn scanning(&self) -> bool {
        self.scanning
    }

    /// Why the programs of this computer could not be listed.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn icon(&self, id: &str) -> Option<Arc<RenderImage>> {
        self.icons.get(id).cloned()
    }

    /// Whether a tool already starts `program`.
    pub fn has(&self, program: &Program) -> bool {
        let key = program.launch.key();
        self.file.tools.iter().any(|t| t.id == program.id || t.launch.key() == key)
    }

    /// Looks for the programs of this computer (`again`: also when they were
    /// already).
    pub fn scan(&mut self, again: bool, cx: &mut Context<Self>) {
        if self.scanning || (self.found.is_some() && !again) {
            return;
        }
        self.scanning = true;
        self.error = None;
        let (paths, dir) = (self.paths.clone(), self.icon_dir.clone());
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    let games = Library::load(&paths).map(|l| Games::of(&l)).unwrap_or_default();
                    heronite_software::installed(&games)
                })
                .await;
            let programs = match found {
                Ok(programs) => programs,
                Err(e) => {
                    log::warn!("software: {e:#}");
                    this.update(cx, |this, cx| {
                        this.scanning = false;
                        this.error = Some(format!("{e:#}"));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            // The names first: the icons of a hundred programs take seconds the first time.
            let wanted = programs.clone();
            if this
                .update(cx, |this, cx| {
                    this.found = Some(programs);
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            for batch in wanted.chunks(12) {
                let (batch, dir) = (batch.to_vec(), dir.clone());
                let icons: Vec<(String, Arc<RenderImage>)> = cx
                    .background_spawn(async move {
                        batch.iter().filter_map(|p| Some((p.id.clone(), load_icon(&dir, &p.id, &p.launch, p.icon.as_deref())?))).collect()
                    })
                    .await;
                let gone = this.update(cx, |this, cx| {
                    for (id, icon) in icons {
                        this.icons.entry(id).or_insert(icon);
                    }
                    cx.notify();
                });
                if gone.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                this.scanning = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn change(&mut self, change: impl FnOnce(&mut SoftwareFile) + Send + 'static, cx: &mut Context<Self>) {
        self.change_after(|_, _| false, change, cx);
    }

    /// [`Self::change`], with `before` run first, off the UI thread too: true
    /// when it changed the Collection.
    fn change_after(
        &mut self,
        before: impl FnOnce(&DataPaths, &Path) -> bool + Send + 'static,
        change: impl FnOnce(&mut SoftwareFile) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let (paths, dir) = (self.paths.clone(), self.icon_dir.clone());
        cx.spawn(async move |this, cx| {
            let applied = cx
                .background_spawn(async move {
                    let library = before(&paths, &dir);
                    apply(&paths, &dir, change).map(|a| Applied { library: a.library || library, ..a })
                })
                .await;
            this.update(cx, |this, cx| {
                match applied {
                    Ok(applied) => {
                        if applied.order > this.order {
                            this.order = applied.order;
                            this.file = applied.file;
                            this.icons.extend(applied.icons);
                        }
                        if applied.library {
                            cx.emit(SoftwareEvent::LibraryChanged);
                        }
                    }
                    Err(e) => {
                        log::warn!("software: {e:#}");
                        cx.emit(SoftwareEvent::Toast(tr!("Could not save the software list: {err}", err = format!("{e:#}")), true));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn add(&mut self, name: String, launch: Launch, cx: &mut Context<Self>) {
        self.change(
            move |f| {
                f.add(&name, launch);
            },
            cx,
        );
    }

    /// Changes the name of the tool `id` and how it starts.
    pub fn edit(&mut self, id: String, name: String, launch: Launch, cx: &mut Context<Self>) {
        let moved = self.file.tool(&id).is_some_and(|t| t.launch.target != launch.target);
        let tool = id.clone();
        self.change_after(
            move |_, dir| {
                if moved {
                    icons::forget(dir, &tool);
                }
                false
            },
            move |f| {
                if let Some(t) = f.tools.iter_mut().find(|t| t.id == id) {
                    t.name = name;
                    t.launch = launch;
                }
            },
            cx,
        );
    }

    /// Takes the tool `id` off the list, and what the Collection kept of it.
    /// The program stays on the computer.
    pub fn remove(&mut self, id: String, cx: &mut Context<Self>) {
        let app = id.clone();
        self.change_after(
            move |paths, _| {
                let known = heronite_data::json_store::read::<heronite_data::models::LocalMetaFile>(&paths.local_meta())
                    .is_ok_and(|m| m.games.contains_key(&app));
                if known {
                    if let Err(e) = crate::dialogs::remove_game::remove_from_collection(paths, "sideload", &app) {
                        log::warn!("software: taking {app} out of the Collection: {e:#}");
                    }
                }
                known
            },
            move |f| f.tools.retain(|t| t.id != id),
            cx,
        );
    }

    /// The tools are listed in the Collection like games, or open from the ☰
    /// menu alone.
    pub fn set_in_library(&mut self, on: bool, cx: &mut Context<Self>) {
        self.file.in_library = on;
        self.change(move |f| f.in_library = on, cx);
        cx.notify();
    }

    /// Opens the tool `id`.
    pub fn open(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(tool) = self.file.tool(id).cloned() else { return };
        cx.emit(SoftwareEvent::Toast(tr!("Opening {title}\u{2026}", title = &tool.name), false));
        cx.spawn(async move |this, cx| {
            let launch = tool.launch.clone();
            let opened = cx.background_spawn(async move { heronite_launch::software::open(&launch) }).await;
            if let Err(err) = opened {
                log::warn!("opening {} ({}): {err}", tool.name, heronite_launch::software::describe(&tool.launch));
                let text = tr!("Could not open {title}: {err}", title = &tool.name, err);
                this.update(cx, |_, cx| cx.emit(SoftwareEvent::Toast(text, true))).ok();
            }
        })
        .detach();
    }
}
