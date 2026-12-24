use heronite_i18n::{n_, tr};

use crate::dialogs::settings_panel::GlobalView;
use crate::icons::Icon;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    General,
    Appearance,
    QuickLauncher,
    Extensions,
    ConsoleMode,
    Hooks,
    Advanced,
    GameDefaults,
    Downloads,
    Library,
    Launchers,
    Integrations,
    Storage,
    Mods,
    Controls,
    Overlay,
    Replay,
    MangoHud,
    Metadata,
    Achievements,
    Screenshots,
    Saves,
    Backups,
    Cloud,
    Logs,
    About,
}

impl Section {
    pub const GROUPS: [(&'static str, &'static [Section]); 6] = [
        (
            n_!("App"),
            &[Section::General, Section::Appearance, Section::ConsoleMode, Section::Controls, Section::QuickLauncher, Section::Extensions],
        ),
        (n_!("Games"), &[Section::GameDefaults, Section::Downloads, Section::Launchers, Section::Integrations, Section::Mods]),
        (n_!("Collection"), &[Section::Library, Section::Metadata, Section::Achievements]),
        (n_!("While playing"), &[Section::Overlay, Section::Screenshots, Section::Replay, Section::MangoHud]),
        (n_!("Data"), &[Section::Storage, Section::Saves, Section::Backups, Section::Cloud]),
        (n_!("System"), &[Section::Hooks, Section::Advanced, Section::Logs, Section::About]),
    ];

    pub const ALL: [Section; 26] = [
        Section::General,
        Section::Appearance,
        Section::ConsoleMode,
        Section::Controls,
        Section::QuickLauncher,
        Section::Extensions,
        Section::GameDefaults,
        Section::Downloads,
        Section::Launchers,
        Section::Integrations,
        Section::Mods,
        Section::Library,
        Section::Metadata,
        Section::Achievements,
        Section::Overlay,
        Section::Screenshots,
        Section::Replay,
        Section::MangoHud,
        Section::Storage,
        Section::Saves,
        Section::Backups,
        Section::Cloud,
        Section::Hooks,
        Section::Advanced,
        Section::Logs,
        Section::About,
    ];

    /// Whether this system has what the section is about
    /// (`heronite_platform::features`).
    pub fn available(self) -> bool {
        use heronite_platform::{supported, Feature};
        match self {
            Section::Downloads => heronite_platform::features::any_store(),
            Section::Launchers => supported(Feature::LauncherImports),
            Section::Storage => supported(Feature::Storage),
            Section::Overlay => supported(Feature::Overlay),
            Section::Replay => supported(Feature::Replay),
            Section::MangoHud => supported(Feature::Wrappers),
            Section::Screenshots => supported(Feature::Capture),
            Section::Saves => supported(Feature::SaveBackups),
            Section::Mods => supported(Feature::Mods),
            Section::GameDefaults => supported(Feature::Wine),
            _ => true,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Section::General => tr!("General"),
            Section::Appearance => tr!("Appearance"),
            Section::QuickLauncher => tr!("Quick launcher"),
            Section::Extensions => tr!("Extensions"),
            Section::ConsoleMode => tr!("Console mode"),
            Section::Hooks => tr!("Hooks"),
            Section::Advanced => tr!("Advanced"),
            Section::GameDefaults => tr!("Game defaults"),
            Section::Downloads => tr!("Downloads"),
            Section::Library => tr!("Library"),
            Section::Launchers => tr!("Other launchers"),
            Section::Integrations => tr!("Integrations"),
            Section::Storage => tr!("Storage"),
            Section::Mods => tr!("Mods"),
            Section::Controls => tr!("Controller"),
            Section::Overlay => tr!("Overlay"),
            Section::Replay => tr!("Replay"),
            Section::MangoHud => "MangoHud",
            Section::Metadata => tr!("Metadata"),
            Section::Achievements => tr!("Achievements"),
            Section::Screenshots => tr!("Screenshots"),
            Section::Saves => tr!("Saves"),
            Section::Backups => tr!("Backups"),
            Section::Cloud => tr!("Cloud"),
            Section::Logs => tr!("Logs"),
            Section::About => tr!("About"),
        }
    }

    pub(super) fn icon(self) -> Icon {
        match self {
            Section::General => Icon::Tune,
            Section::Appearance => Icon::Palette,
            Section::QuickLauncher => Icon::FaSearch,
            Section::Extensions => Icon::Extension,
            Section::ConsoleMode => Icon::Tv,
            Section::Hooks => Icon::Terminal,
            Section::Advanced => Icon::Build,
            Section::GameDefaults => Icon::Settings,
            Section::Downloads => Icon::Download,
            Section::Library => Icon::GridView,
            Section::Launchers => Icon::CallMerge,
            Section::Integrations => Icon::Link,
            Section::Storage => Icon::FaHardDrive,
            Section::Mods => Icon::AutoAwesome,
            Section::Controls => Icon::SportsEsports,
            Section::Overlay => Icon::ViewSidebar,
            Section::Replay => Icon::Videocam,
            Section::MangoHud => Icon::BarChart,
            Section::Metadata => Icon::TravelExplore,
            Section::Achievements => Icon::Trophy,
            Section::Screenshots => Icon::PhotoCamera,
            Section::Saves => Icon::Save,
            Section::Backups => Icon::History,
            Section::Cloud => Icon::CloudSync,
            Section::Logs => Icon::Description,
            Section::About => Icon::InfoOutlined,
        }
    }

    /// Short description under the section title.
    pub(super) fn blurb(self) -> &'static str {
        match self {
            Section::General if !heronite_platform::supported(heronite_platform::Feature::Wine) => tr!("Language, folders, the tray and shortcuts."),
            Section::General => tr!("Language, folders, the tray, shortcuts and where Wine and Proton are looked for."),
            Section::Appearance => tr!("Profiles, the theme and its colours, menus and panels, the picture behind the Collection, covers, text and layout."),
            Section::QuickLauncher => tr!("The command palette in a small window of its own: open it from anywhere with a key, type a few letters and press Enter to play, without opening Heronite."),
            Section::Extensions => tr!("Installed add-ons, their configuration, permissions, runtime grants and activity."),
            Section::ConsoleMode => tr!("The controller-first TV mode: its themes, tabs and shelves, covers, background, interface and controls. Changes show at once; ☰ → Customize in console mode has the same options."),
            Section::Hooks => tr!("Your own programs or scripts, run when Heronite opens or closes, when it comes to the front or leaves it, and when any game starts or ends. Heronite starts them and does not wait for them."),
            Section::Advanced => tr!("Logs, folders and cache."),
            Section::GameDefaults => tr!(
                "What new games start with. To change a game you already have, open its own settings. Steam games start with their launch options in Steam, which their own settings change."
            ),
            Section::Downloads => tr!("Downloads and updates of Epic Games, GOG and Amazon Games games."),
            Section::Library => tr!("What the Collection shows: hidden games, ratings, favourites and recent games."),
            Section::Launchers if cfg!(windows) => {
                tr!("Bring in the games of Heroic and Playnite. While on, a game added there shows up here too.")
            }
            Section::Launchers => tr!("Bring in the games of Heroic, Lutris, Bottles and Faugus. While on, a game added there shows up here too."),
            Section::Integrations => {
                tr!("Sunshine or Apollo keeps your games in its list, with their covers, so Moonlight can start them from a phone, a TV or another computer.")
            }
            Section::Storage => tr!("What your games take on disk, and what can go."),
            Section::Mods => tr!("Your Nexus Mods account, the download buttons of the mod sites, and what Heronite needs to apply mods when a game starts. Each game's mods are managed from its own Mods."),
            Section::Controls => tr!("What every button does, where it works, and what you can change."),
            Section::Overlay => crate::overlay::labels::section_blurb(),
            Section::Replay => tr!("The last seconds of a game kept in memory and saved as a moment with Guide + X, and the memory that takes."),
            Section::MangoHud => tr!(
                "What MangoHud's HUD shows over every game (frame rate, temperatures, load) and how it looks. Each game turns it on in its own settings."
            ),
            Section::Metadata => tr!("Where the details and pictures of your games come from. Sources are asked from the top of each list down; a field stays with the first one that has it."),
            Section::Achievements => tr!("Achievements from Steam, GOG, Epic Games and RetroAchievements. Heronite keeps its own copy of them, so your history stays even if a store or an account goes away."),
            Section::Screenshots => tr!("Where your captures live, the in-game shortcut and the preview cache of the gallery."),
            Section::Saves => tr!("Game saves backed up with Ludusavi after you close a game, and the folders a game's Saves tab restores them from."),
            Section::Backups => tr!("Scheduled backups of your Collection, play history and settings, and putting one back."),
            Section::Cloud => tr!("One account for the library synced between your PCs, your backups, game saves and screenshots: Google Drive, Dropbox, OneDrive, a server or a shared folder."),
            Section::Logs => tr!("The logs of this app, the runners and every game you launched. Logging is turned off in Advanced (Turn off logs) and made more detailed per game (Detailed logs)."),
            Section::About => tr!("Updates, help and feedback, this app's data folders and the system it runs on."),
        }
    }

    /// Extra words the command palette matches.
    pub fn keywords(self) -> &'static str {
        match self {
            Section::General => "general folders tray shortcuts wine proton language theme time clock geral pastas bandeja atalhos idioma tema hora relogio",
            Section::Appearance => "appearance background blur dim darkening saturation cover aspect grey uninstalled artwork glass opacity transparent transparency solid interface panels menus dialogs colour tint collection accent contrast zoom scale scaling size bigger smaller larger dpi hidpi 4k tv accessibility font density corners badges categories category tags ribbon strip bookmarks hover screenshot slideshow picture animations motion layout sections profile theme light dark mode system import export aparencia plano de fundo desfoque escurecer saturacao capa cinza nao instalados arte vidro opacidade transparente transparencia solido paineis cor colecao destaque contraste zoom escala tamanho maior menor ampliar aumentar diminuir acessibilidade fonte densidade cantos selos categorias categoria etiquetas fita faixa marcadores estrela animacoes movimento secoes perfil tema claro escuro modo sistema importar exportar imagem",
            Section::QuickLauncher => "quick launcher launch run play search spotlight palette command global shortcut hotkey key anywhere tray lancador rapido iniciar jogar buscar paleta comando atalho global tecla",
            Section::Extensions => "extensions addons add-ons plugins scripts settings permissions grants revoke activity undo extensoes complementos",
            Section::ConsoleMode => "console mode tv couch controller gamepad theme themes tabs shelves layout covers background font scale clock accent colours glyphs hints menu startup customize export import preset modo console televisao sofa controle tema temas abas prateleiras capas fundo fonte tamanho relogio destaque cores botoes dicas menu personalizar exportar importar perfil",
            Section::Hooks => "hooks scripts script powershell bash command commands programs run start stop launch exit close background foreground automation game ganchos comandos programas executar iniciar fechar segundo plano primeiro plano automacao jogo",
            Section::Advanced => "advanced cache folders copy settings avancado pastas copiar configuracoes",
            Section::GameDefaults => "game defaults wine proton version prefix dxvk nvapi esync fsync sync wayland wow64 gpu performance fps frame generation fg mako lossless scaling lsfg gamescope launch options new games geracao de quadros padroes dos jogos versao prefixo desempenho opcoes de inicializacao novos jogos",
            Section::Downloads => "downloads epic updates install atualizacoes instalar baixar",
            Section::Library => "library hidden favourites favorites recent rating ratings stars score grade biblioteca ocultos favoritos recentes avaliacao avaliacoes nota notas estrelas",
            Section::Launchers => "other launchers import heroic lutris bottles faugus playnite sync bring in outros launchers importar sincronizar trazer",
            Section::Integrations => "integrations sunshine apollo moonlight stream streaming remote play tv phone couch integracoes transmitir transmissao jogar remotamente celular sofa",
            Section::Storage => "storage disk space free up clean cleanup size prefixes proton cache leftovers uninstall armazenamento disco espaco liberar limpar limpeza tamanho prefixos sobras desinstalar",
            Section::Mods => "mods nexus thunderstore nxm ror2mm api key account premium links fuse overlayfs fomod mod manager modding mods conta chave link modificacoes gerenciador",
            Section::Controls => "controls controller gamepad buttons shortcuts guide back start chord bindings console checks steam input conflict controles controle botoes atalhos conflito",
            Section::Overlay => "overlay guide button controller gamepad keyboard in-game volume screenshot shortcut botao guia controle teclado sobreposicao no jogo volume captura atalho",
            Section::Replay => "replay clip video record recording buffer last seconds guide gpu-screen-recorder memory ram vram vulkan nvenc vaapi encoder disk gravar gravacao clipe video ultimos segundos memoria codificador disco",
            Section::MangoHud => "mangohud hud fps counter frame rate frametime graph temperature temperatures gpu cpu load ram vram overlay osd stats statistics benchmark log vsync position colours colors font contador quadros temperatura carga desempenho estatisticas cores fonte posicao",
            Section::Achievements => "achievements trophies retroachievements retro emulator rom steam gog epic unlocked rare points hardcore web api key conquistas trofeus emulador desbloqueadas raras pontos chave",
            Section::Metadata => "metadata sources igdb twitch steam lutris steamgriddb howlongtobeat protondb tags covers backgrounds fill download update images order priority age ratings metadados fontes capas fundos preencher baixar atualizar imagens ordem prioridade classificacao etaria",
            Section::Screenshots => "screenshots capture shortcut hotkey folder thumbnails cache gallery capturas de tela atalho pasta miniaturas galeria",
            Section::Saves => "saves ludusavi backup restore retention locked differential zip compression game list manifest salvamentos restaurar retencao travado diferencial compressao lista de jogos",
            Section::Cloud => "cloud sync synchronize upload backup saves screenshots google drive dropbox onedrive box ftp smb webdav rclone syncthing dual boot windows linux other pc devices space restore sincronizar sincronizacao nuvem outro computador dispositivos enviar backup capturas espaco restaurar",
            Section::Backups => "backups backup restore data folder config copy schedule retention sign-ins artwork pasta de dados copia agendar agendamento restaurar retencao logins arte",
            Section::Logs => "logs log viewer debug registros visualizador depurar",
            Section::About => "about version system info update upgrade new release changelog sobre versao sistema atualizacao atualizar novidades",
        }
    }

    pub(super) fn global_view(self) -> Option<GlobalView> {
        match self {
            Section::General => Some(GlobalView::General),
            Section::Downloads => Some(GlobalView::Downloads),
            Section::Advanced => Some(GlobalView::Advanced),
            _ => None,
        }
    }

    pub fn parse(s: &str) -> Option<Section> {
        match s {
            "general" => Some(Section::General),
            "appearance" => Some(Section::Appearance),
            "quick-launcher" | "quick-launch" => Some(Section::QuickLauncher),
            "extensions" | "addons" | "plugins" => Some(Section::Extensions),
            "console-mode" | "console" => Some(Section::ConsoleMode),
            "hooks" | "scripts" => Some(Section::Hooks),
            "advanced" => Some(Section::Advanced),
            "defaults" => Some(Section::GameDefaults),
            "downloads" => Some(Section::Downloads),
            "library" => Some(Section::Library),
            "launchers" | "import" => Some(Section::Launchers),
            "integrations" | "sunshine" | "apollo" => Some(Section::Integrations),
            "storage" | "disk" => Some(Section::Storage),
            "mods" | "nexus" => Some(Section::Mods),
            "controls" | "shortcuts" | "controller" => Some(Section::Controls),
            "overlay" => Some(Section::Overlay),
            "replay" => Some(Section::Replay),
            "mangohud" | "hud" => Some(Section::MangoHud),
            "metadata" => Some(Section::Metadata),
            "achievements" | "retroachievements" => Some(Section::Achievements),
            "screenshots" => Some(Section::Screenshots),
            "saves" | "ludusavi" => Some(Section::Saves),
            "backups" | "backup" => Some(Section::Backups),
            "cloud" | "sync" => Some(Section::Cloud),
            "logs" => Some(Section::Logs),
            "about" => Some(Section::About),
            _ => None,
        }
    }
}
