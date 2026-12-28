//! Browse one read-only card at a time. The file picker and controller
//! browser use the same selection and export actions.

mod console;
mod desktop;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_emulation::memory_cards::{discover, CardError, CardLocation, GameIndex, MemoryCard, Save, System};
use heronite_emulation::HostEnv;
use heronite_i18n::{tr, trn};
use heronite_launch::emulators::UserEmulator;

use super::DialogEvent;
use crate::console::browser::PickKind;
use crate::console::layers::open_browser;
use crate::ui::fields::choose_path;

const BATCH: usize = 32;
const FORMATS: &str = "PS1  .mcd  .mcr  .gme  .vgs  .mem  .psx  →  .mcs     ·     PS2  .ps2  (8/16/32/64 MiB)  →  .psu";

pub struct MemoryCardsDialog {
    paths: DataPaths,
    emulators: Vec<UserEmulator>,
    cards: Vec<CardLocation>,
    manual: Vec<CardLocation>,
    scanning: bool,
    selected: Option<PathBuf>,
    card: Option<Result<Arc<MemoryCard>, CardError>>,
    read: Option<Task<()>>,
    games: GameIndex,
    indexing: Option<Arc<()>>,
    exporting: bool,
    result: Option<Result<PathBuf, String>>,
    card_limit: usize,
    save_limit: usize,
    scroll: ScrollHandle,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
}

impl EventEmitter<DialogEvent> for MemoryCardsDialog {}

fn lead() -> &'static str {
    tr!("Export individual in-game saves. Memory cards are read-only and separate from save states.")
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn location(path: &Path) -> String {
    crate::ui::tilde(path, &crate::env::home().unwrap_or_default())
}

fn size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes.is_multiple_of(1024) {
        format!("{} KiB", bytes / 1024)
    } else {
        format!("{} KiB", heronite_i18n::decimal(bytes as f64 / 1024., 1))
    }
}

fn space(card: &MemoryCard) -> String {
    let Some(free) = card.free else { return tr!("Some entries are damaged.").into() };
    match card.system {
        System::Ps1 => tr!("{free} of {total} blocks free", free = free / 8192, total = card.capacity / 8192),
        System::Ps2 => {
            tr!("{free} free of {total}", free = size(free), total = size(card.capacity))
        }
    }
}

fn error_text(error: &CardError) -> String {
    match error {
        CardError::Read(e) => tr!("Could not read this memory card. {error}", error = e),
        CardError::Changed => tr!("The card changed while it was being read. Wait for saving to finish and refresh.").into(),
        CardError::Corrupt => tr!("This memory card is damaged or incomplete.").into(),
        CardError::Unformatted => tr!("This memory card has not been formatted.").into(),
        CardError::Unsupported => tr!("Unsupported memory card. Choose a PS1 or PS2 card image. Folder cards are not supported.").into(),
    }
}

fn export_label(card: &MemoryCard) -> String {
    tr!("Export .{format}…", format = card.system.extension())
}

impl MemoryCardsDialog {
    pub fn new(paths: DataPaths, emulators: Vec<UserEmulator>, initial: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            paths,
            emulators,
            cards: vec![],
            manual: vec![],
            scanning: false,
            selected: None,
            card: None,
            read: None,
            games: GameIndex::default(),
            indexing: None,
            exporting: false,
            result: None,
            card_limit: BATCH,
            save_limit: BATCH,
            scroll: ScrollHandle::new(),
            console_list: Default::default(),
            layer: Default::default(),
        };
        this.scan(cx);
        if let Some(path) = initial {
            this.open(path, cx);
        }
        this
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        let emulators = self.emulators.clone();
        cx.spawn(async move |this, cx| {
            let mut cards = cx.background_spawn(async move { discover(&HostEnv::for_host_emulators(), &emulators) }).await;
            this.update(cx, |this, cx| {
                this.scanning = false;
                for manual in &this.manual {
                    if !cards.iter().any(|c| c.path == manual.path) {
                        cards.push(manual.clone());
                    }
                }
                this.cards = cards;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        self.indexing = None;
        self.games = GameIndex::default();
        if let Some(path) = self.selected.clone() {
            if self.card.is_some() {
                self.open(path, cx);
            }
        } else {
            self.scan(cx);
        }
    }

    fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        if !self.cards.iter().any(|c| c.path == path) {
            let manual = CardLocation { path: path.clone(), system: None };
            self.manual.push(manual.clone());
            self.cards.push(manual);
        }
        self.selected = Some(path.clone());
        self.card = None;
        self.result = None;
        self.save_limit = BATCH;
        self.scroll.set_offset(Point::default());
        self.console_list.reset();
        // Dropping the previous task also drops its completion callback.
        self.read = Some(cx.spawn(async move |this, cx| {
            let card = cx.background_spawn(async move { MemoryCard::open(&path).map(Arc::new) }).await;
            this.update(cx, |this, cx| {
                if let Ok(card) = &card {
                    for item in this.cards.iter_mut().chain(&mut this.manual) {
                        if Some(&item.path) == this.selected.as_ref() {
                            item.system = Some(card.system);
                        }
                    }
                    if card.saves().iter().any(|s| s.serial.is_some()) {
                        this.load_titles(cx);
                    }
                }
                this.card = Some(card);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// A slow disc or a missing library never delays access to the saves.
    fn load_titles(&mut self, cx: &mut Context<Self>) {
        if self.indexing.is_some() {
            return;
        }
        let (paths, emulators) = (self.paths.clone(), self.emulators.clone());
        // Refresh and close both drop the request. A running lookup can
        // then stop between discs even if a filesystem read was in flight.
        let job = Arc::new(());
        let request = Arc::downgrade(&job);
        self.indexing = Some(job);
        cx.spawn(async move |this, cx| {
            let worker = request.clone();
            let games = cx
                .background_spawn(async move {
                    GameIndex::load(&paths, &HostEnv::for_host_emulators(), &emulators, &|| worker.strong_count() == 0)
                })
                .await;
            this.update(cx, |this, cx| {
                if request.strong_count() == 0 {
                    return;
                }
                this.games = games;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.selected.take() else { return false };
        self.exporting = false;
        self.read = None;
        self.card = None;
        self.result = None;
        self.scroll.set_offset(Point::default());
        self.console_list.reset();
        if crate::console::active() {
            if let Some(i) = self.cards.iter().position(|c| c.path == path) {
                self.console_list.focus_id(&self.console_rows(), &format!("card-{i}"));
            }
        }
        cx.notify();
        true
    }

    fn pick_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = tr!("Open memory card");
        if crate::console::active() {
            open_browser(&mut self.layer, prompt, PickKind::File(vec![]), None, window, cx, |this: &mut Self, path, _, cx| {
                this.open(path, cx)
            });
        } else {
            choose_path(window, cx, false, prompt, |this, path, _, cx| this.open(path.into(), cx));
        }
    }

    fn pick_destination(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(card)) = &self.card else { return };
        if self.exporting || !card.saves().get(index).is_some_and(Save::can_export) {
            return;
        }
        let prompt = tr!("Choose an export folder");
        let card = card.clone();
        if crate::console::active() {
            open_browser(&mut self.layer, prompt, PickKind::Folder, None, window, cx, move |this: &mut Self, path, _, cx| {
                this.export(card.clone(), index, path, cx);
            });
        } else {
            choose_path(window, cx, true, prompt, move |this, path, _, cx| this.export(card, index, path.into(), cx));
        }
    }

    fn export(&mut self, card: Arc<MemoryCard>, index: usize, path: PathBuf, cx: &mut Context<Self>) {
        if self.exporting || !matches!(&self.card, Some(Ok(current)) if Arc::ptr_eq(current, &card)) {
            return;
        }
        self.result = None;
        self.exporting = true;
        cx.spawn(async move |this, cx| {
            let snapshot = card.clone();
            let result = cx.background_spawn(async move { snapshot.export(index, &path) }).await;
            this.update(cx, |this, cx| {
                if !matches!(&this.card, Some(Ok(current)) if Arc::ptr_eq(current, &card)) {
                    return;
                }
                this.result = Some(result.map_err(|e| tr!("Could not export the save. {error}", error = e)));
                this.exporting = false;
                this.scroll.set_offset(Point::default());
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn save_text(&self, card: &MemoryCard, save: &Save) -> (String, String) {
        if save.is_damaged() {
            let status = tr!("Damaged save");
            return if save.identifier.is_empty() { (status.into(), String::new()) } else { (save.identifier.clone(), status.into()) };
        }
        let game = save.serial.as_deref().and_then(|serial| self.games.title(card.system, serial));
        let title = match (game, save.title.as_deref()) {
            (Some(game), Some(name)) if name.starts_with(game) => name.to_owned(),
            (Some(game), Some(name)) if !game.eq_ignore_ascii_case(name) => format!("{game} · {name}"),
            _ => game.or(save.title.as_deref()).unwrap_or(&save.identifier).to_string(),
        };
        let mut details = vec![];
        if title != save.identifier {
            details.push(save.identifier.clone());
        }
        if !save.can_export() {
            details.push(tr!("PSU cannot include subfolders.").to_string());
        } else {
            if let Some(n) = save.blocks() {
                details.push(trn!(n, "{n} block", "{n} blocks"));
            }
            if let Some(n) = save.file_count() {
                details.push(trn!(n, "{n} file", "{n} files"));
            }
            details.push(size(save.bytes));
        }
        (title, details.join("  ·  "))
    }

    fn show_more(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_some() {
            self.save_limit += BATCH;
        } else {
            self.card_limit += BATCH;
        }
        cx.notify();
    }
}

impl Render for MemoryCardsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            self.render_console()
        } else {
            self.render_desktop(cx)
        }
    }
}
