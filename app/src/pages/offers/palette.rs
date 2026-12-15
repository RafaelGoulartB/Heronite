//! Command palette commands of the Offers page (see `pages/commands.rs`).

use gpui_kit::*;
use heronite_i18n::tr;

use super::OffersPage;
use crate::icons::Icon;
use crate::pages::commands::{CommandCtx, PageCommand, PaletteCommands};

const KEYWORDS: &str = "offers free games claim deals epic steam gog itch ofertas gratis promocoes angebot";

impl PaletteCommands for OffersPage {
    fn palette_commands(page: Option<&Self>, _ctx: &CommandCtx, _cx: &App) -> Vec<PageCommand> {
        let loading = page.is_some_and(|p| p.loading);
        vec![
            PageCommand::new("open", tr!("Show the free games"), tr!("The free-to-claim shelf"), Icon::Label).keywords(KEYWORDS),
            PageCommand::new("reload", tr!("Reload the free games"), tr!("Read the free games of every store again"), Icon::Refresh)
                .keywords(KEYWORDS)
                .disabled(loading.then(|| tr!("Reading\u{2026}")))
                .stay(),
        ]
    }

    fn run_palette_command(&mut self, id: &str, _window: &mut Window, cx: &mut Context<Self>) {
        // "open" only navigates (the command's default): the page loads
        // itself when shown.
        if id == "reload" {
            self.load(true, cx);
        }
        cx.notify();
    }
}
