use gpui_kit::*;
use heronite_i18n::{tr, trn};

use super::{RecompsPage, View};
use crate::icons::Icon;
use crate::pages::commands::{CommandCtx, PageCommand, PaletteCommands};
use crate::services::recomps;

const KEYWORDS: &str = "recomp recomps recompiled recompilation native port decomp recompilacao portes nativos recompilacion";

impl PaletteCommands for RecompsPage {
    fn palette_commands(_page: Option<&Self>, _ctx: &CommandCtx, cx: &App) -> Vec<PageCommand> {
        let mut out = vec![PageCommand::new("browse", tr!("Browse recomps"), tr!("Console games rebuilt for the PC"), Icon::TravelExplore)
            .keywords(KEYWORDS)];
        out.push(
            PageCommand::new("import", tr!("Import recomps"), tr!("Installed with RecompLauncher or Quiver Launcher"), Icon::FolderOpen)
                .keywords(KEYWORDS),
        );
        let updates = recomps::started(cx).map_or(0, |s| s.read(cx).update_count());
        if updates > 0 {
            let line = trn!(updates, "{n} update available", "{n} updates available");
            out.push(PageCommand::new("update-all", tr!("Update all recomps"), line, Icon::Update).keywords(KEYWORDS));
        }
        out
    }

    fn run_palette_command(&mut self, id: &str, _window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "browse" => self.go(View::Browse, cx),
            "import" => self.go(View::Import, cx),
            "update-all" => self.update_all(cx),
            _ => {}
        }
    }

    fn page_modal(&self) -> bool {
        false
    }

    fn close_modal(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        false
    }
}
