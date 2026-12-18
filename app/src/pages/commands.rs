use gpui_kit::*;
use heronite_data::settings::EffectiveSettings;

use crate::icons::Icon;

#[derive(Clone, Debug, PartialEq)]
pub struct PageCommand {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub icon: Icon,
    pub keywords: &'static str,
    /// Why it cannot run now: listed dimmed with this text instead of hidden,
    /// so the command can still be found.
    pub disabled: Option<String>,
    /// Shows the page when it runs (otherwise it runs where the user is).
    pub navigate: bool,
}

impl PageCommand {
    pub fn new(id: impl Into<String>, title: impl Into<String>, subtitle: impl Into<String>, icon: Icon) -> Self {
        Self { id: id.into(), title: title.into(), subtitle: subtitle.into(), icon, keywords: "", disabled: None, navigate: true }
    }

    pub fn keywords(mut self, keywords: &'static str) -> Self {
        self.keywords = keywords;
        self
    }

    pub fn disabled(mut self, reason: Option<impl Into<String>>) -> Self {
        self.disabled = reason.map(Into::into);
        self
    }

    /// Runs without leaving the current page.
    pub fn stay(mut self) -> Self {
        self.navigate = false;
        self
    }
}

pub struct CommandCtx<'a> {
    pub settings: Option<&'a EffectiveSettings>,
}

pub trait PaletteCommands: Sized + 'static {
    /// The commands offered now; `page` is `None` while the page was never
    /// shown.
    fn palette_commands(page: Option<&Self>, ctx: &CommandCtx, cx: &App) -> Vec<PageCommand>;

    /// Runs `id` (one of the listed commands).
    fn run_palette_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>);

    /// A dialog or question of the page is open: global shortcuts and the
    /// palette wait for it.
    fn page_modal(&self) -> bool {
        false
    }

    /// Esc: closes the page's dialog or question when one is open.
    fn close_modal(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        false
    }
}

pub fn close_dialog(dialog: &mut Option<AnyView>, sub: &mut Option<Subscription>, window: &mut Window, cx: &mut App) -> bool {
    let Some(view) = dialog.clone() else { return false };
    if !crate::dialogs::handle_escape(&view, window, cx) {
        *dialog = None;
        *sub = None;
    }
    true
}
