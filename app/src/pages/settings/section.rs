use heronite_i18n::{n_, tr};

use crate::dialogs::settings_panel::GlobalView;
use crate::icons::Icon;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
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

/// Sections that share one item of the list, that item's own first: the
/// header has a tab for each.
const FAMILIES: [&[Section]; 3] =
    [&[Section::Launchers, Section::Integrations], &[Section::Screenshots, Section::Replay], &[Section::Advanced, Section::Hooks]];

impl Section {
    /// The list: an item stands for its whole [`family`](Self::family).
    pub const GROUPS: [(&'static str, &'static [Section]); 6] = [
        (
            n_!("App"),
            &[Section::General, Section::Appearance, Section::QuickLauncher, Section::ConsoleMode, Section::Controls, Section::Extensions],
        ),
        (n_!("Collection"), &[Section::Library, Section::Metadata, Section::Achievements, Section::Launchers]),
        (n_!("Games"), &[Section::GameDefaults, Section::Downloads, Section::Mods]),
        (n_!("While playing"), &[Section::Overlay, Section::Screenshots, Section::MangoHud]),
        (n_!("Data"), &[Section::Storage, Section::Backups, Section::Saves, Section::Cloud]),
        (n_!("System"), &[Section::Advanced, Section::Logs, Section::About]),
    ];

    /// Every section, in the list's order.
    pub const ALL: [Section; 26] = [
        Section::General,
        Section::Appearance,
        Section::QuickLauncher,
        Section::ConsoleMode,
        Section::Controls,
        Section::Extensions,
        Section::Library,
        Section::Metadata,
        Section::Achievements,
        Section::Launchers,
        Section::Integrations,
        Section::GameDefaults,
        Section::Downloads,
        Section::Mods,
        Section::Overlay,
        Section::Screenshots,
        Section::Replay,
        Section::MangoHud,
        Section::Storage,
        Section::Backups,
        Section::Saves,
        Section::Cloud,
        Section::Advanced,
        Section::Hooks,
        Section::Logs,
        Section::About,
    ];

    /// The item of the list the section is under.
    pub fn home(self) -> Section {
        FAMILIES.iter().find(|f| f.contains(&self)).map_or(self, |f| f[0])
    }

    /// The available sections under the same item of the list, in tab order.
    pub(super) fn family(self) -> impl Iterator<Item = Section> {
        let own = FAMILIES.into_iter().find(|f| f.contains(&self));
        let alone = own.is_none().then_some(self);
        own.into_iter().flatten().copied().chain(alone).filter(|s| s.available())
    }

    /// The list's items this system has something for, by group.
    pub(super) fn listed() -> impl Iterator<Item = (&'static str, Vec<Section>)> {
        Self::GROUPS
            .into_iter()
            .map(|(group, items)| (group, items.iter().copied().filter(|s| s.family().next().is_some()).collect::<Vec<_>>()))
            .filter(|(_, items)| !items.is_empty())
    }

    /// Name and icon of the section's item of the list, and its page's title.
    pub(super) fn item(self) -> (&'static str, Icon) {
        match self.home() {
            Section::Launchers => (tr!("Connected apps"), Icon::Link),
            Section::Screenshots if Section::Replay.available() => (tr!("Screenshots and replay"), Icon::PhotoCamera),
            Section::Saves => (tr!("Game saves"), Icon::Save),
            s => (s.label(), s.icon()),
        }
    }

    /// Name and icon of the section's tab beside its family's.
    pub(super) fn tab(self) -> (&'static str, Icon) {
        match self {
            Section::Integrations => (tr!("Sunshine or Apollo"), Icon::Lan),
            Section::Advanced => (tr!("Maintenance"), Icon::Build),
            s => (s.label(), s.icon()),
        }
    }

    /// Name and icon of the section among what a search found: the tab it
    /// opens, or the item when it is the item's first.
    pub(super) fn found_as(self) -> (&'static str, Icon) {
        if self.home() == self {
            self.item()
        } else {
            self.tab()
        }
    }

    /// Its name with the item it is a tab of ("Connected apps › Sunshine or Apollo").
    pub fn full_name(self) -> String {
        let item = self.item().0;
        if self.home() == self {
            item.to_owned()
        } else {
            format!("{item} \u{203a} {}", self.tab().0)
        }
    }

    /// Where directions say the section is ("Settings → Connected apps →
    /// Sunshine or Apollo"). Console mode lists every section by its own name.
    pub fn place(self) -> String {
        let mut way = vec![tr!("Settings")];
        if crate::console::active() {
            way.push(self.label());
        } else {
            way.push(self.item().0);
            way.extend((self.home() != self).then(|| self.tab().0));
        }
        way.join(" \u{2192} ")
    }

    /// Whether the section starts with a card or a bar, not a caption, which
    /// brings its own room above it.
    pub(super) fn starts_with_card(self) -> bool {
        use Section as S;
        matches!(
            self,
            S::Launchers
                | S::Achievements
                | S::Storage
                | S::Metadata
                | S::Mods
                | S::Controls
                | S::ConsoleMode
                | S::Extensions
                | S::MangoHud
                | S::Cloud
                | S::Logs
        )
    }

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
            Section::General => Icon::Settings,
            Section::Appearance => Icon::Palette,
            Section::QuickLauncher => Icon::PlayArrow,
            Section::Extensions => Icon::Extension,
            Section::ConsoleMode => Icon::Tv,
            Section::Hooks => Icon::Terminal,
            Section::Advanced => Icon::Build,
            Section::GameDefaults => Icon::Tune,
            Section::Downloads => Icon::Download,
            Section::Library => Icon::Collections,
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
            Section::Appearance => "appearance window buttons controls title bar minimize maximize close botoes da janela barra de titulo minimizar maximizar fechar background blur dim darkening saturation cover aspect grey uninstalled artwork glass opacity transparent transparency solid interface panels menus dialogs colour tint collection accent contrast zoom scale scaling size bigger smaller larger dpi hidpi 4k tv accessibility font density corners badges categories category tags ribbon strip bookmarks hover screenshot slideshow picture animations motion layout sections profile theme light dark mode system import export aparencia plano de fundo desfoque escurecer saturacao capa cinza nao instalados arte vidro opacidade transparente transparencia solido paineis cor colecao destaque contraste zoom escala tamanho maior menor ampliar aumentar diminuir acessibilidade fonte densidade cantos selos categorias categoria etiquetas fita faixa marcadores estrela animacoes movimento secoes perfil tema claro escuro modo sistema importar exportar imagem",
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
            Section::Overlay => "overlay mixer audio output input game chat microphone volume canais saida microfone guide button controller gamepad keyboard in-game volume screenshot shortcut botao guia controle teclado sobreposicao no jogo volume captura atalho",
            Section::Replay => "replay audio tracks mix microphone faixas som clipe clip video record recording buffer last seconds guide gpu-screen-recorder memory ram vram vulkan nvenc vaapi encoder disk gravar gravacao clipe video ultimos segundos memoria codificador disco",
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

#[cfg(test)]
mod tests {
    use super::Section;

    #[test]
    fn every_section_is_under_one_item_of_the_list() {
        let listed: Vec<Section> = Section::GROUPS.iter().flat_map(|(_, items)| items.iter().copied()).collect();
        for s in Section::ALL {
            assert_eq!(listed.iter().filter(|l| **l == s.home()).count(), 1, "{s:?}");
        }
        assert!(listed.iter().all(|s| s.home() == *s), "an item is its family's first section");
        assert_eq!(Section::Replay.home(), Section::Screenshots);
        assert_eq!(Section::About.family().collect::<Vec<_>>(), [Section::About]);
    }
}
