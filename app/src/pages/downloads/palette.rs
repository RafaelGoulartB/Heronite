//! Command palette commands of the Downloads page (see `pages/commands.rs`).

use gpui_kit::*;
use heronite_epic::manager::DmState;
use heronite_epic::queue::DmElement;
use heronite_i18n::{tr, trn};

use super::DownloadsPage;
use crate::icons::Icon;
use crate::pages::commands::{CommandCtx, PageCommand, PaletteCommands};
use crate::pages::shelf::GameArt;

impl PaletteCommands for DownloadsPage {
    fn palette_commands(_page: Option<&Self>, _ctx: &CommandCtx, cx: &App) -> Vec<PageCommand> {
        let Some(svc) = crate::services::downloads_started(cx) else { return Vec::new() };
        let s = svc.read(cx);
        let snap = s.snapshot();
        let lib = GameArt::library(cx);
        let title = |e: &DmElement| {
            let own = lib.as_ref().and_then(|lib| lib.get(&super::play_key(e))).map(|g| g.title.clone());
            own.unwrap_or_else(|| e.params.title())
        };
        let current = snap.queue.first().map(title);
        let idle = current.is_none().then_some(tr!("Nothing is downloading"));
        let what = current.clone().unwrap_or_default();
        let mut v = Vec::new();
        v.push(
            match (current.is_some(), snap.state) {
                (true, DmState::Running) | (false, _) => PageCommand::new("pause", tr!("Pause downloads"), what.clone(), Icon::Pause)
                    .keywords(tr!("hold queue epic"))
                    .disabled(idle),
                (true, _) => PageCommand::new("resume", tr!("Resume downloads"), what.clone(), Icon::PlayArrow)
                    .keywords(tr!("continue start queue epic")),
            }
            .stay(),
        );
        v.push(
            PageCommand::new("stop", tr!("Stop the current download\u{2026}"), what, Icon::Stop)
                .keywords(tr!("cancel abort queue epic"))
                .disabled(idle),
        );
        let updates = super::shown_updates(s, lib.as_deref()).len();
        v.push(
            PageCommand::new(
                "check-updates",
                tr!("Check for updates"),
                tr!("Refresh signed-in store libraries for new updates"),
                Icon::Refresh,
            )
            .keywords(tr!("refresh rescan library epic gog amazon"))
            .disabled(if !s.can_refresh_any(cx) {
                Some(tr!("No store library to refresh"))
            } else if s.is_refreshing_any() {
                Some(tr!("Checking\u{2026}"))
            } else {
                None
            })
            .stay(),
        );
        v.push(
            PageCommand::new(
                "update-all",
                tr!("Update all games"),
                trn!(updates, "{n} update available", "{n} updates available"),
                Icon::Update,
            )
            .keywords(tr!("upgrade patch queue"))
            .disabled((updates == 0).then_some(tr!("No updates available")))
            .stay(),
        );
        v.push(
            PageCommand::new("clear", tr!("Clear completed downloads"), tr!("Empty the download history"), Icon::DeleteOutline)
                .keywords(tr!("history finished done"))
                .disabled(snap.finished.is_empty().then_some(tr!("No completed downloads")))
                .stay(),
        );
        v
    }

    fn run_palette_command(&mut self, id: &str, _window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "pause" => self.svc.update(cx, |s, _| s.pause()),
            "resume" => self.svc.update(cx, |s, _| s.resume()),
            "stop" => self.confirm_stop = self.svc.read(cx).snapshot().queue.first().map(|e| e.params.app_name.clone()),
            "check-updates" => self.svc.update(cx, |s, cx| s.refresh_all_stores(cx)),
            "update-all" => {
                let lib = GameArt::library(cx);
                let apps = super::shown_updates(self.svc.read(cx), lib.as_deref()).iter().map(|key| super::app_of(key)).collect();
                self.svc.update(cx, |s, cx| s.queue_updates_of(apps, cx));
            }
            "clear" => self.svc.update(cx, |s, _| s.clear_finished()),
            _ => {}
        }
        cx.notify();
    }
}
