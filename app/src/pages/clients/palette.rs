use gpui_kit::*;
use heronite_data::clients::Client;
use heronite_i18n::tr;

use super::{ClientKind, ClientPage};
use crate::icons::Icon;
use crate::pages::commands::{close_dialog, CommandCtx, PageCommand, PaletteCommands};
use crate::services::clients::{Activity, ClientState};

/// Extra search words (English and Portuguese).
fn keywords(client: Client) -> &'static str {
    match client {
        Client::BattleNet => "battle.net battlenet blizzard wow overwatch diablo loja entrar conta jogos",
        Client::Ea => "ea app origin electronic arts loja entrar conta jogos",
        Client::Ubisoft => "ubisoft connect uplay loja entrar conta jogos",
        Client::Rockstar => "rockstar games launcher social club gta red dead loja entrar conta jogos",
    }
}

/// Why `st` is busy, for a command that cannot run meanwhile.
fn busy_reason(st: &ClientState) -> Option<&'static str> {
    match st.activity {
        Activity::Idle => None,
        Activity::SettingUp(_) => Some(tr!("Setting up\u{2026}")),
        Activity::Opening => Some(tr!("Opening\u{2026}")),
        Activity::Closing => Some(tr!("Closing\u{2026}")),
        Activity::Adopting | Activity::Forgetting => Some(tr!("Working\u{2026}")),
    }
}

/// The commands of `client`; `st` is `None` before anything is known.
fn commands(client: Client, st: Option<&ClientState>, reading_off: Option<String>) -> Vec<PageCommand> {
    let name = client.name();
    let default = ClientState::default();
    let st = st.unwrap_or(&default);
    let first = || (!st.installed()).then(|| tr!("Set up {client} first", client = name));
    let busy = || busy_reason(st).map(str::to_string);
    let native = heronite_clients::native();
    let (setup_line, close_line) = if native {
        (tr!("Download its installer and install it"), tr!("Closes it and its helper programs"))
    } else {
        (tr!("Download its installer and install it with Wine"), tr!("Closes it and what runs in its Wine prefix"))
    };
    let mut commands = vec![
        PageCommand::new("setup", tr!("Set up {client}", client = name), setup_line, Icon::Download).keywords(keywords(client)).disabled(
            busy()
                .or_else(|| st.installed().then(|| tr!("Already set up").to_string()))
                .or_else(|| st.status.is_none().then(|| tr!("Looking\u{2026}").to_string())),
        ),
        PageCommand::new("open", tr!("Open {client}", client = name), tr!("Sign in and install games"), Icon::OpenInNew)
            .keywords(keywords(client))
            .disabled(first().or_else(busy)),
        PageCommand::new("close", tr!("Close {client}", client = name), close_line, Icon::Stop)
            .keywords(keywords(client))
            .disabled(
                first()
                    .or_else(busy)
                    .or_else(|| (!st.running).then(|| tr!("{client} is not running", client = name)))
                    .or_else(|| st.game_running.then(|| tr!("A game is running: close it first.").to_string())),
            )
            .stay(),
        PageCommand::new(
            "sync",
            tr!("Refresh {client} games", client = name),
            tr!("Bring its installed games into the Collection"),
            Icon::Refresh,
        )
        .keywords(keywords(client))
        .disabled(reading_off.or_else(first).or_else(busy).or_else(|| st.syncing.then(|| tr!("Refreshing\u{2026}").to_string())))
        .stay(),
    ];
    // The clients under Wine only: on Windows the installer makes them.
    if !native {
        let sc = st.shortcuts;
        let busy_or_writing = || busy().or_else(|| st.shortcut_busy.then(|| tr!("Working\u{2026}").to_string()));
        let all_there = sc.menu && (sc.desktop || !sc.has_desktop);
        commands.push(
            PageCommand::new(
                "shortcuts-add",
                tr!("Add {client} shortcuts", client = name),
                tr!("On the Desktop and in the application menu"),
                Icon::Add,
            )
            .keywords(keywords(client))
            .disabled(first().or_else(busy_or_writing).or_else(|| all_there.then(|| tr!("Already added").to_string())))
            .stay(),
        );
        commands.push(
            PageCommand::new(
                "shortcuts-remove",
                tr!("Remove {client} shortcuts", client = name),
                tr!("From the Desktop and the application menu"),
                Icon::DeleteOutline,
            )
            .keywords(keywords(client))
            .disabled(busy_or_writing().or_else(|| (!sc.desktop && !sc.menu).then(|| tr!("No shortcuts yet").to_string())))
            .stay(),
        );
    }
    commands
}

impl<K: ClientKind> PaletteCommands for ClientPage<K> {
    fn palette_commands(_page: Option<&Self>, _ctx: &CommandCtx, cx: &App) -> Vec<PageCommand> {
        let svc = crate::services::clients_started(cx);
        let st = svc.as_ref().map(|s| s.read(cx).state(K::CLIENT));
        let source = heronite_data::store_libraries::Source::Client(K::CLIENT);
        commands(K::CLIENT, st, crate::pages::store_reading::disabled_reason(source, cx))
    }

    fn run_palette_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.run_action(id, window, cx);
    }

    fn page_modal(&self) -> bool {
        self.reading.is_open() || self.dialog.is_some()
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let closed = self.reading.back(window, cx) || close_dialog(&mut self.dialog, &mut self.dialog_sub, window, cx);
        cx.notify();
        closed
    }
}
