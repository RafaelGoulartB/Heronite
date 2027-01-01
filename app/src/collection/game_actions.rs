use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::CollectionGame;
use heronite_package::ui_parts::UiPart;

use super::epic::EpicAction;
use super::install_options::WayKind;
use super::CollectionView;
use crate::icons::Icon;
use heronite_i18n::tr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GameAction {
    /// Play, Stop or Install: the focus panel's main button.
    Primary,
    /// Gives the focus to the running game's window ("Back to game").
    BackToGame,
    /// Play an Epic game with one of its ways to start (`None`: the default).
    PlayWith(Option<heronite_epic::launch_options::LaunchOption>),
    /// Runs one of the actions the user added to the game (by id).
    User(String),
    /// Starts the game its own way while the Play button starts one of its actions.
    PlayOwn,
    /// Opens the store client that starts the game (Battle.net, the EA app...).
    OpenClient,
    /// The game settings on Start, where the actions are edited.
    EditActions,
    /// One of the other ways to install (the Install flyout).
    InstallWay(WayKind),
    /// Sets this status (`CompletionStatus::id`).
    Status(String),
    /// Gives this rating (`1..=100`; `None` clears it).
    Rate(Option<u8>),
    /// Puts the game in this custom category, or takes it out.
    Category {
        name: String,
        on: bool,
    },
    Favourite,
    OpenFolder,
    Settings,
    LocalAchievements,
    Mods,
    /// The game settings on the ReShade section.
    Reshade,
    EditGame,
    /// An emulated game played as a PC game from now on (a native port).
    PlayAsPc,
    Metadata,
    /// The game's picture of each cover family and its background.
    Covers,
    Hide,
    RemoveRecent,
    Log,
    /// Why the game closed right after starting, and the fixes.
    Troubleshoot,
    Details,
    EditPlaytime,
    Ludusavi,
    /// The after-play save backup of this game (`on` = turn it on).
    AutoBackup {
        on: bool,
    },
    SteamUninstall,
    /// The Steam copy of a game whose own copy is installed too.
    SteamPlay,
    /// Steam's install of a game owned on Steam from another entry.
    SteamInstall,
    LocalUninstall,
    /// The next version of a recomp.
    RecompUpdate,
    RemoveFromCollection,
    /// Desktop / application menu shortcuts (`add` = create them).
    Shortcuts {
        add: bool,
    },
    /// Non-Steam game shortcut in Steam (`add` = create it).
    Steam {
        add: bool,
    },
    Epic(EpicAction),
    /// Plays (or installs) this copy of the game (a Collection key).
    PlayCopy(String),
    UngroupCopies,
}

#[derive(Clone, Debug)]
pub(super) struct GameActionItem {
    pub action: GameAction,
    pub id: SharedString,
    pub label: SharedString,
    pub icon: Icon,
    /// Extra search words for the palette.
    pub keywords: &'static str,
    pub in_menu: bool,
}

impl GameActionItem {
    pub fn new(
        action: GameAction,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        icon: Icon,
        keywords: &'static str,
    ) -> Self {
        Self { action, id: id.into(), label: label.into(), icon, keywords, in_menu: true }
    }

    pub fn palette_only(mut self) -> Self {
        self.in_menu = false;
        self
    }
}

/// The page and extensions must both offer the game's own store before
/// a second copy in Steam. Only the page also manages linked itch.io files.
pub(super) fn uninstall_from(actions: impl Iterator<Item = GameAction>, itch_links: bool) -> Option<GameAction> {
    use GameAction as A;
    actions
        .filter(|a| {
            matches!(a, A::SteamUninstall | A::LocalUninstall | A::Epic(EpicAction::Uninstall | EpicAction::ManageInLauncher))
                || (itch_links && matches!(a, A::Epic(EpicAction::Files)))
        })
        .min_by_key(|a| match a {
            A::SteamUninstall => 2,
            A::Epic(EpicAction::ManageInLauncher) => 1,
            _ => 0,
        })
}

impl CollectionView {
    /// What the game's menu, the palette and console mode offer for `game`:
    /// [`Self::every_game_action`] but the parts hidden now.
    pub(super) fn game_actions(&mut self, game: &CollectionGame, cx: &mut Context<Self>) -> Vec<GameActionItem> {
        let mut v = self.every_game_action(game, cx);
        if crate::ui::hidden_parts::any() {
            let playing = self.playing.contains_key(&game.app_name);
            v.retain(|i| self.action_part(game, playing, &i.action).is_none_or(|p| !crate::ui::hidden_parts::hidden(p)));
        }
        v
    }

    /// The Uninstall `game`'s menu has (Heronite's own, its store's, else
    /// Steam's), also while `action.uninstall` hides it: hiding is a matter
    /// of looks, and another extension's `launch.uninstall` still opens it.
    /// Steam's comes last: for a game whose Steam copy is installed too, it
    /// uninstalls that copy, not this one.
    pub(super) fn uninstall_action(&mut self, game: &CollectionGame, cx: &mut Context<Self>) -> Option<GameAction> {
        uninstall_from(self.every_game_action(game, cx).into_iter().map(|item| item.action), false)
    }

    /// Every action of `game`, hidden parts included.
    fn every_game_action(&mut self, game: &CollectionGame, cx: &mut Context<Self>) -> Vec<GameActionItem> {
        use GameAction as A;
        let item = GameActionItem::new;
        let playing = self.playing.contains_key(&game.app_name);
        let mut v = Vec::new();

        let (label, ic, kw) = if playing {
            (tr!("Stop"), Icon::Stop, "quit close kill end exit parar fechar encerrar sair")
        } else if game.installed {
            (tr!("Play"), Icon::PlayArrow, "launch run start jogar iniciar executar")
        } else {
            (tr!("Install"), Icon::Download, "download get setup instalar baixar")
        };
        v.push(item(A::Primary, "primary", label, ic, kw).palette_only());
        // The focused Epic game's other ways to start (read with its facts).
        if game.installed && !playing && self.selected.as_deref() == Some(game.key.as_str()) {
            for (i, choice) in super::launch_options::choices(&self.facts.launch_options).into_iter().enumerate() {
                if self.facts.launch_options.is_empty() {
                    break;
                }
                let label = tr!("Play with: {option}", option = super::launch_options::choice_label(&choice));
                v.push(
                    GameActionItem::new(
                        A::PlayWith(choice),
                        format!("play-with-{i}"),
                        label,
                        Icon::PlayArrow,
                        "launch option mode vr editor dlc jogar opcao modo",
                    )
                    .palette_only(),
                );
            }
        }
        // Its client installs, updates and uninstalls it (and lets the user
        // sign in): the way to it is one click away.
        if let Some(client) = game.client() {
            v.push(GameActionItem::new(
                A::OpenClient,
                "open-client",
                tr!("Open {client}", client = client.name()),
                Icon::Storefront,
                "store client launcher sign in install update loja cliente entrar instalar atualizar abrir",
            ));
        }
        let next = crate::services::recomps::started(cx).and_then(|s| s.read(cx).update_of(&game.app_name).map(|(_, b)| b.version.clone()));
        if let Some(version) = next.filter(|_| game.installed && !playing) {
            let label = tr!("Update to {version}", version);
            v.push(GameActionItem::new(
                A::RecompUpdate,
                "recomp-update",
                label,
                Icon::Download,
                "upgrade new version recomp atualizar nova versao",
            ));
        }
        if game.installed && !playing && self.main_action(&game.key).is_some() {
            v.push(
                GameActionItem::new(
                    A::PlayOwn,
                    "play-own",
                    self.own_way_label(game),
                    Icon::PlayArrow,
                    "launch run start store usual jogar iniciar loja",
                )
                .palette_only(),
            );
        }
        for a in self.actions_of(&game.key).to_vec() {
            // One that plays waits for the game to end.
            if a.plays() && playing {
                continue;
            }
            // The context menu has them in the flyout of its Play row.
            v.push(
                GameActionItem::new(
                    A::User(a.id.clone()),
                    format!("action-{}", a.id),
                    a.name.clone(),
                    crate::ui::game_actions::icon_of(&a),
                    "action run open tool mod acao executar abrir ferramenta",
                )
                .palette_only(),
            );
        }
        v.push(
            item(A::EditActions, "edit-actions", tr!("Edit actions\u{2026}"), Icon::Edit, "actions add launch acoes adicionar iniciar")
                .palette_only(),
        );
        if !playing {
            v.extend(self.install_way_actions(game, cx));
        }

        v.push(if game.favourite {
            item(
                A::Favourite,
                "fav",
                tr!("Remove from favourites"),
                Icon::Favorite,
                "unfavourite unfavorite star desfavoritar favorito estrela",
            )
        } else {
            item(
                A::Favourite,
                "fav",
                tr!("Add to favourites"),
                Icon::FavoriteBorder,
                "favourite favorite star like favoritar favorito estrela curtir",
            )
        });
        if game.installed {
            // A folder that is gone (or on a disconnected drive) cannot be opened.
            let presence = crate::services::launch_blocker::game_presence(cx, game);
            if !matches!(
                presence,
                heronite_data::install_health::InstallPresence::StorageUnavailable { .. }
                    | heronite_data::install_health::InstallPresence::Missing(heronite_data::install_health::MissingReason::FolderGone)
            ) {
                v.push(item(
                    A::OpenFolder,
                    "folder",
                    tr!("Open install folder"),
                    Icon::FolderOpen,
                    "directory files browse pasta diretorio arquivos abrir",
                ));
            }
            v.push(item(
                A::Settings,
                "settings",
                tr!("Settings"),
                Icon::Tune,
                "config configure options wine proton launch configuracoes opcoes ajustes",
            ));
            if self.reshade_fits(&game.key, cx) {
                v.push(item(
                    A::Reshade,
                    "reshade",
                    "ReShade",
                    Icon::Palette,
                    "reshade shaders preset filters effects sharpen filtros efeitos nitidez",
                ));
            }
        }
        // Emulated games have no mods; console mode builds no manager.
        if crate::services::mods::available()
            && game.installed
            && game.launch_kind.as_deref() != Some("emulator")
            && !crate::console::active()
        {
            v.push(item(
                A::Mods,
                "mods",
                tr!("Mods"),
                Icon::AutoAwesome,
                "mod mods nexus thunderstore plugin plugins fomod load order modificacoes complementos",
            ));
        }
        // Sideloaded programs and browser games; not Steam/emulated entries,
        // nor the ones another launcher or a store client starts.
        if game.runner == "sideload"
            && !matches!(
                game.launch_kind.as_deref(),
                Some(
                    "steam-uri"
                        | "emulator"
                        | heronite_data::launchers::LAUNCH_KIND
                        | heronite_data::clients::LAUNCH_KIND
                        | heronite_data::xbox::LAUNCH_KIND
                        | heronite_data::software::LAUNCH_KIND
                )
            )
        {
            v.push(item(
                A::EditGame,
                "edit-game",
                tr!("Edit game"),
                Icon::Edit,
                "change executable path editar alterar executavel caminho",
            ));
        }
        if game.runner == "sideload" && game.launch_kind.as_deref() == Some("emulator") {
            v.push(item(
                A::PlayAsPc,
                "as-pc",
                tr!("Play as a PC game\u{2026}"),
                Icon::SportsEsports,
                "native port pc version executable linux windows nativo versao pc executavel",
            ));
        }
        v.push(item(
            A::Metadata,
            "metadata",
            tr!("Metadata"),
            Icon::TravelExplore,
            "igdb cover art genre description source match metadados capa arte genero descricao fonte",
        ));
        v.push(
            item(
                A::Covers,
                "covers",
                tr!("Covers\u{2026}"),
                Icon::Collections,
                "cover art square wide banner picture capa arte imagem quadrada",
            )
            .palette_only(),
        );
        v.push(if game.hidden {
            item(A::Hide, "hide", tr!("Unhide"), Icon::Visibility, "show reexibir mostrar exibir")
        } else {
            item(A::Hide, "hide", tr!("Hide"), Icon::VisibilityOff, "conceal ocultar esconder")
        });
        if game.recent {
            v.push(item(
                A::RemoveRecent,
                "recent",
                tr!("Remove from recent"),
                Icon::History,
                "history forget recentes historico esquecer remover",
            ));
        }
        v.push(item(A::Log, "log", tr!("View log"), Icon::Description, "logs debug output ver registro depuracao saida"));
        // What Steam starts has no launch log of ours.
        if game.installed && crate::diagnosis::reads(game) && heronite_platform::supported(heronite_platform::Feature::Wine) {
            v.push(item(
                A::Troubleshoot,
                "troubleshoot",
                tr!("Troubleshoot"),
                Icon::Build,
                "troubleshoot launch crash fix error not starting closes problem diagnose falha erro nao abre fecha problema corrigir diagnostico solucionar",
            ));
        }
        v.extend(self.extras_actions(game));
        v.extend(self.steam_copy_actions(game));
        v.extend(self.copies_actions(game));
        v.extend(self.epic_actions(game, cx));
        v.extend(self.system_actions(game, cx));

        if let Some(lib) = self.lib.clone() {
            for st in lib.statuses.iter().filter(|st| st.id != game.status_id) {
                let label = tr!("Status: {name}", name = heronite_data::status::status_label(&st.name));
                v.push(
                    GameActionItem::new(
                        A::Status(st.id.clone()),
                        format!("st-{}", st.id),
                        label,
                        Icon::Flag,
                        "status mark set marcar definir estado",
                    )
                    .palette_only(),
                );
            }
        }
        let rating = self.facts.rating(&game.key);
        let scale = heronite_data::ratings::scale();
        let steps = (1..=10u8).rev().map(|n| Some(n * 10)).chain(rating.is_some().then_some(None));
        for step in steps.filter(|r| r.is_none() || r.map(|r| scale.text(r)) != rating.map(|r| scale.text(r))) {
            v.push(
                GameActionItem::new(
                    A::Rate(step),
                    step.map_or("rate-clear".into(), |r| format!("rate-{r}")),
                    step.map_or(tr!("Clear rating").into(), |r| tr!("Rate {rating}", rating = scale.label(r))),
                    if step.is_some() { Icon::Star } else { Icon::StarBorder },
                    "rate rating stars score grade avaliar avaliacao nota estrelas pontuacao",
                )
                .palette_only(),
            );
        }
        for name in self.categories.names() {
            let on = self.categories.contains(name, &game.runner, &game.app_name);
            let label = if on { tr!("Remove from category: {name}", name) } else { tr!("Add to category: {name}", name) };
            v.push(
                GameActionItem::new(
                    A::Category { name: name.to_string(), on: !on },
                    format!("cat-{name}"),
                    label,
                    Icon::Label,
                    "category categories tag group categoria categorias grupo",
                )
                .palette_only(),
            );
        }
        v
    }

    /// The part (`action.play`, `action.install`, `action.uninstall`) that
    /// hides `action` of `game` wherever it is offered; Stop and the rest
    /// have none.
    fn action_part(&self, game: &CollectionGame, playing: bool, action: &GameAction) -> Option<UiPart> {
        use GameAction as A;
        let installed = |key: &str| self.lib.as_ref().and_then(|l| l.get(key)).is_some_and(|g| g.installed);
        match action {
            A::LocalAchievements => Some(UiPart::Achievements),
            A::Primary if playing => None,
            A::Primary if game.installed => Some(UiPart::Play),
            A::Primary => Some(UiPart::Install),
            A::PlayWith(_) | A::PlayOwn | A::SteamPlay => Some(UiPart::Play),
            A::User(id) => self.actions_of(&game.key).iter().any(|a| a.id == *id && a.plays()).then_some(UiPart::Play),
            A::PlayCopy(copy) if installed(copy) => Some(UiPart::Play),
            A::PlayCopy(_) | A::InstallWay(_) | A::SteamInstall | A::Epic(EpicAction::Import) => Some(UiPart::Install),
            A::SteamUninstall | A::LocalUninstall | A::Epic(EpicAction::Uninstall) => Some(UiPart::Uninstall),
            _ => None,
        }
    }

    /// Runs `action` on the game under `key` (closing the context menu).
    pub(super) fn run_game_action(&mut self, key: &str, action: &GameAction, window: &mut Window, cx: &mut Context<Self>) {
        use GameAction as A;
        self.context_menu = None;
        match action {
            A::Primary => self.install_or_play(key, window, cx),
            A::BackToGame => {
                if let Some(app_name) = self.lib.as_ref().and_then(|l| l.get(key)).map(|g| g.app_name.clone()) {
                    self.back_to_game(&app_name, cx);
                }
            }
            A::PlayWith(choice) => self.play_with(key, choice.clone(), cx),
            A::OpenClient => self.open_client_of(key, cx),
            A::User(id) => self.run_user_action(key, id, cx),
            A::PlayOwn => self.play_now(key, cx),
            A::EditActions => self.open_actions_editor(key, window, cx),
            A::InstallWay(kind) => self.run_way(key, *kind, window, cx),
            A::Status(id) => self.set_status(key, id.clone(), cx),
            A::Rate(rating) => self.set_rating(key, *rating, cx),
            A::Category { name, on } => self.set_game_category(key, name, *on, cx),
            A::Favourite => self.toggle_favourite_of(key, cx),
            A::Hide => self.toggle_hidden_of(key, cx),
            A::RemoveRecent => self.edit_game_lists(key, cx, |paths, g| heronite_data::config_games::remove_recent(paths, &g.app_name)),
            A::OpenFolder => self.open_install_folder(key, cx),
            A::Settings => {
                let (Some(ctx), Some(g)) = (self.dialog_ctx(), self.lib.as_ref().and_then(|l| l.get(key)).cloned()) else { return };
                let tab = crate::dialogs::game_settings::Tab::settings_start(&g);
                let view = cx.new(|cx| crate::dialogs::game_settings::GameSettingsDialog::new(ctx, g, tab, window, cx));
                self.open_dialog(view, cx);
            }
            A::LocalAchievements => self.open_achievement_files(key, window, cx),
            A::Mods => self.open_mods(key, window, cx),
            A::Reshade => self.open_reshade(key, window, cx),
            A::EditGame => {
                self.open_edit_game(key, window, cx);
            }
            A::PlayAsPc => self.open_play_as_pc(key, window, cx),
            A::Metadata => self.open_metadata_for(key, window, cx),
            A::Covers => self.open_covers_for(key, window, cx),
            A::Log => self.open_game_log(key, cx),
            A::Troubleshoot => self.troubleshoot_launch(key, None, cx),
            A::Details => self.open_details(key, cx),
            A::EditPlaytime => self.open_playtime_settings(key, window, cx),
            A::Ludusavi => self.open_ludusavi_backup(key, cx),
            A::AutoBackup { on } => self.set_auto_backup(key, *on, window, cx),
            A::SteamUninstall => self.open_steam_uninstall(key, window, cx),
            A::SteamPlay => self.play_with_steam(key, cx),
            A::SteamInstall => self.install_with_steam(key, cx),
            A::LocalUninstall => self.open_sideload_uninstall(key, window, cx),
            A::RecompUpdate => self.update_recomp(key, cx),
            A::RemoveFromCollection => self.open_remove_game(key, cx),
            A::Shortcuts { add } => self.run_shortcuts(key, *add, cx),
            A::Steam { add } => self.run_steam_shortcut(key, *add, cx),
            A::Epic(a) => self.run_epic_action(key, *a, cx),
            A::PlayCopy(copy) => self.play_copy(copy, window, cx),
            A::UngroupCopies => self.ungroup_copies(key, cx),
        }
        cx.notify();
    }

    /// Opens the window of the store client that owns the game under `key`.
    pub(super) fn open_client_of(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(client) = self.lib.as_ref().and_then(|l| l.get(key)).and_then(|g| g.client()) else { return };
        let svc = crate::services::clients(cx);
        svc.update(cx, |s, cx| s.open(client, cx));
    }

    /// Favourites, hidden and recent lists: one write, then a reload.
    fn edit_game_lists<T>(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&heronite_data::DataPaths, &CollectionGame) -> anyhow::Result<T>,
    ) {
        let Some(g) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        if let Err(err) = edit(&self.data_paths, &g) {
            self.show_toast(format!("{err:#}"), true, cx);
        }
        self.reload(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{uninstall_from, EpicAction, GameAction};

    #[test]
    fn uninstall_uses_the_current_store_even_with_another_copy_in_steam() {
        use GameAction as A;
        for action in [A::Epic(EpicAction::ManageInLauncher), A::Epic(EpicAction::Uninstall), A::LocalUninstall] {
            let actions = [A::Primary, A::SteamUninstall, action.clone()];
            assert_eq!(uninstall_from(actions.into_iter(), false), Some(action));
        }
        let v2 = [A::SteamUninstall, A::Epic(EpicAction::ManageInLauncher), A::Epic(EpicAction::Uninstall)];
        assert_eq!(uninstall_from(v2.into_iter(), false), Some(A::Epic(EpicAction::Uninstall)));
        let files = A::Epic(EpicAction::Files);
        assert_eq!(uninstall_from([files.clone()].into_iter(), false), None);
        assert_eq!(uninstall_from([files.clone()].into_iter(), true), Some(files));
        assert_eq!(uninstall_from([A::SteamUninstall].into_iter(), false), Some(A::SteamUninstall));
    }
}
