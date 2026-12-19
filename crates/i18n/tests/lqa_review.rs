use heronite_i18n::{self as i18n, tr, Lang};

#[test]
fn reviewed_catalog_uses_verified_translations() {
    i18n::set(Lang::Pl);
    assert_eq!(i18n::tr("Custom: record a combination"), "Niestandardowe: zarejestruj skrót", "V027");
    assert_eq!(i18n::tr("Custom: {keys}"), "{keys} (Niestandardowe)", "V028");
    assert_eq!(i18n::plural_key(&1_usize, "Stops in {n} second", "Stops in {n} seconds"), "Koniec za {n} sekundę");
    assert_eq!(i18n::plural_key(&2_usize, "Stops in {n} second", "Stops in {n} seconds"), "Koniec za {n} sekundy");
    assert_eq!(i18n::plural_key(&5_usize, "Stops in {n} second", "Stops in {n} seconds"), "Koniec za {n} sekund");
    assert_eq!(i18n::plural_key(&12_usize, "Stops in {n} second", "Stops in {n} seconds"), "Koniec za {n} sekund");
    assert_eq!(i18n::plural_key(&22_usize, "Stops in {n} second", "Stops in {n} seconds"), "Koniec za {n} sekundy");
    assert_eq!(i18n::plural_key(&1.5_f64, "Stops in {n} second", "Stops in {n} seconds"), "Koniec za {n} sekundy");
    assert_eq!(i18n::tr("Choose where and connect"), "Wybierz miejsce i połącz się", "G001");
    assert_eq!(i18n::tr("Manual"), "Ręcznie", "G003");
    assert_eq!(i18n::tr("Common"), "Częste", "C00019");
    assert_eq!(i18n::tr("Find them by itself again"), "Przywróć automatyczne wyszukiwanie", "C00031");
    assert_eq!(i18n::tr("For DRM-free and offline copies that keep their Steam achievements next to the game, as the open-source Steam API emulators do. Heronite only reads them; names and icons may come from Steam's public pages."), "Dotyczy kopii bez DRM i kopii działających offline, w których osiągnięcia Steam są zapisane obok plików gry. Tak działają emulatory API Steam o otwartym kodzie źródłowym. Heronite jedynie odczytuje osiągnięcia. Nazwy i ikony mogą pochodzić z publicznych stron Steam.", "C00034");
    assert_eq!(
        i18n::tr("Games update by themselves when you open them and after you play."),
        "Dane osiągnięć gier odświeżają się automatycznie po otwarciu strony gry oraz po zakończeniu rozgrywki.",
        "C00042"
    );
    assert_eq!(
        i18n::tr("Open now: it is signed in once it closes"),
        "Emulator jest uruchomiony: logowanie nastąpi po jego zamknięciu",
        "C00068"
    );
    assert_eq!(i18n::tr("Shows the Achievements section on each game's page and keeps them up to date. Off, the section, the Timeline days, the updates and the notifications stop. It is the same switch as Achievements in Settings → Appearance → Game sections."), "Pokazuje sekcję „Osiągnięcia” na stronie każdej gry i odświeża jej dane. Po wyłączeniu Heronite ukrywa sekcję i wpisy o osiągnięciach na osi czasu oraz wstrzymuje odświeżanie i powiadomienia o osiągnięciach. To ten sam przełącznik „Osiągnięcia”, który znajdziesz w sekcji Ustawienia → Wygląd → Sekcje gry.", "C00109");
    assert_eq!(i18n::tr("Update every game now"), "Odśwież teraz dane osiągnięć wszystkich gier", "C00144");
    assert_eq!(i18n::tr("Also show games with no rating"), "Pokaż też gry bez kategorii wiekowej", "C00188");
    assert_eq!(
        i18n::tr("The game's files belong to the Amazon Games app: move the game there"),
        "Plikami tej gry zarządza aplikacja Amazon Games. Przenieś grę w tej aplikacji.",
        "C00251"
    );
    assert_eq!(i18n::tr("A again backs up what you have now, restarts and puts this backup back whole."), "Naciśnij ponownie A: Heronite utworzy kopię zapasową bieżących danych, uruchomi się ponownie i przywróci dane z wybranej kopii w całości.", "C00263");
    assert_eq!(i18n::tr("Bring its installed games into the Collection"), "Dodaj zainstalowane gry tego klienta do kolekcji", "C00327");
    assert_eq!(
        i18n::tr("No Wine or Proton is installed. Get one in the Wine Manager."),
        "Nie zainstalowano Wine ani Protona. Zainstaluj jedną z dostępnych wersji w Menedżerze Wine.",
        "C00364"
    );
    assert_eq!(i18n::tr("Empty it, then leave it"), "Wyczyść pole, a potem wyjdź z niego", "C00564");
    assert_eq!(i18n::tr("Only what you change is written. Empty fields differ between the games and stay as they are. A dashed tag is on some of them: click it to give it to all; × takes a tag out of all of them."), "Zapisywane są tylko wprowadzone zmiany. Puste pola oznaczają, że wartości różnią się między grami. Jeśli zostawisz pole puste, jego wartości się nie zmienią. Myślnik oznacza, że tag jest przypisany tylko do niektórych gier. Kliknij go, aby przypisać tag wszystkim. Przycisk × usuwa tag ze wszystkich gier.", "C00720");
    assert_eq!(i18n::tr("Push"), "Przesuwanie siatki", "C00749");
    assert_eq!(i18n::tr("Show in Downloads"), "Pokaż w sekcji „Pobieranie”", "C00811");
    assert_eq!(i18n::tr("Updated {n} game"), "Zaktualizowano metadane {n} gry", "C00893");
    assert_eq!(i18n::tr("Updated {n} games"), "Zaktualizowano metadane {n} gier", "C00894");
    assert_eq!(i18n::tr("Updating {n} game"), "Aktualizowanie metadanych {n} gry", "C00896");
    assert_eq!(i18n::tr("Updating {n} games"), "Aktualizowanie metadanych {n} gier", "C00897");
    assert_eq!(
        i18n::tr("Ask shows a notice in the corner of the screen, even with Heronite in the tray."),
        "Opcja „Pytaj” wyświetla powiadomienie w rogu ekranu, nawet gdy Heronite jest w zasobniku systemowym.",
        "C01334"
    );
    assert_eq!(
        i18n::tr("Hold it for a second, from any app. Not while a game runs."),
        "Przytrzymaj przez sekundę. Działa w każdej aplikacji, ale nie podczas gry.",
        "C01341"
    );
    assert_eq!(i18n::tr("As I left it"), "W ostatnio używanym trybie", "C01486");
    assert_eq!(
        i18n::tr("Automatic: east on Nintendo controllers (their A), south on the others."),
        "Automatycznie: prawy przycisk (A) na kontrolerach Nintendo, dolny przycisk na pozostałych.",
        "C01490"
    );
    assert_eq!(i18n::tr("Cabin"), "Cabin", "C01496");
    assert_eq!(i18n::tr("East (Nintendo A)"), "Prawy przycisk (Nintendo A)", "C01535");
    assert_eq!(
        i18n::tr("Not part of a theme: these stay on this PC."),
        "Te ustawienia nie są częścią motywu i pozostają na tym komputerze.",
        "C01600"
    );
    assert_eq!(i18n::tr("Only the current one, large at the left"), "Tylko nazwa bieżącej karty, dużym tekstem po lewej", "C01604");
    assert_eq!(i18n::tr("Plays"), "Uruchamia grę", "C01616");
    assert_eq!(i18n::tr("South (Xbox A, PlayStation ✕)"), "Dolny przycisk (Xbox A, PlayStation ✕)", "C01652");
    assert_eq!(i18n::tr("Text on the focus colour"), "Tekst na tle podświetlenia", "C01665");
    assert_eq!(
        i18n::tr("Text on the focus colour: buttons and the item in focus."),
        "Tekst na tle podświetlenia: na przyciskach i zaznaczonym elemencie.",
        "C01748"
    );
    assert_eq!(
        i18n::tr("Pinned: every update uses this game"),
        "Przypięte: każda aktualizacja metadanych używa tego dopasowania",
        "C02048"
    );
    assert_eq!(i18n::tr("Post-game tasks (backups, cloud saves) are still running. If you quit now they are interrupted."), "Zadania wykonywane po zakończeniu gry (kopie zapasowe, synchronizacja zapisów w chmurze) nadal trwają. Jeśli teraz zamkniesz Heronite, zostaną przerwane.", "C02051");
    assert_eq!(
        i18n::tr("Post-game tasks of another game are also still running and would be interrupted."),
        "Zadania po zakończeniu innej gry również jeszcze trwają. Zamknięcie Heronite także je przerwie.",
        "C02052"
    );
    assert_eq!(
        i18n::tr("Unlinked: pick its game to use this source again."),
        "Brak powiązania: wybierz odpowiadający tej grze wpis, aby ponownie skorzystać z tego źródła.",
        "C02206"
    );
    assert_eq!(i18n::tr("Update {n} game"), "Zaktualizuj metadane {n} gry", "C02211");
    assert_eq!(i18n::tr("Update {n} games"), "Zaktualizuj metadane gier ({n})", "C02212");
    assert_eq!(i18n::tr("Updated {updated} of {n} game"), "Gry z zaktualizowanymi metadanymi: {updated} z {n}", "C02213");
    assert_eq!(i18n::tr("Updated {updated} of {n} games"), "Gry z zaktualizowanymi metadanymi: {updated} z {n}", "C02214");
    assert_eq!(i18n::tr("{subject} are still running. Heronite records the playtime and runs the post-game tasks (backups, cloud saves) when they end. If you quit now, the playtime so far is saved and the game keeps running, but those tasks will not run."), "Nadal działają: {subject}. Po ich zamknięciu Heronite zapisze czas gry i wykona zadania końcowe (kopie zapasowe, synchronizację zapisów w chmurze). Jeśli zamkniesz teraz aplikację, dotychczasowy czas gry zostanie zapisany, a gry pozostaną uruchomione, ale te zadania nie zostaną wykonane.", "C02378");
    assert_eq!(
        i18n::tr("Keeping the files, it can go on later where it stopped."),
        "Pobrane pliki zostaną zachowane, więc później można wznowić pobieranie od miejsca przerwania.",
        "C02405"
    );
    assert_eq!(
        i18n::tr("Paused or closed the app: it goes on where it stopped."),
        "Po wstrzymaniu pobierania lub zamknięciu aplikacji można je wznowić od miejsca przerwania.",
        "C02411"
    );
    assert_eq!(
        i18n::tr("Paused. What is downloaded stays: it goes on where it stopped, even after closing the app."),
        "Wstrzymano. Pobrane dane zostają zachowane: pobieranie można wznowić od miejsca przerwania, nawet po zamknięciu aplikacji.",
        "C02412"
    );
    assert_eq!(i18n::tr("Stop {title}?"), "Zatrzymać {title}?", "C02418");
    assert_eq!(i18n::tr("Heronite signs in on EA's own page and only reads the list of your games: it never sees your password, and never buys, installs or changes anything in your account. If EA changes its service, your installed games keep showing as they do now."), "Logowanie odbywa się na oficjalnej stronie EA. Heronite tylko odczytuje listę Twoich gier: nigdy nie widzi Twojego hasła, niczego nie kupuje ani nie instaluje i nie zmienia niczego na Twoim koncie. Jeśli EA zmieni swoją usługę, zainstalowane gry nadal będą wyświetlane jak dotąd.", "C02459");
    assert_eq!(i18n::tr("Backed up after playing any game of this emulator. Empty backs up each game under its own name."), "Po zakończeniu gry w tym emulatorze Heronite tworzy kopię zapisów ze wskazanego wpisu Ludusavi. Jeśli pozostawisz pole puste, zapisy każdej gry będą kopiowane pod jej własną nazwą.", "C02516");
    assert_eq!(
        i18n::tr("Pick an image from the web for the background (cover/hero art). It is used as a link; nothing is downloaded."),
        "Wybierz z sieci grafikę tła (okładkę lub główną grafikę gry). Heronite użyje jej adresu.",
        "C02663"
    );
    assert_eq!(i18n::tr("Switch (skip [UPD] / [DLC])"), "Nintendo Switch (pomiń [UPD] / [DLC])", "C02744");
    assert_eq!(i18n::tr("Switch subfolders ([BASE] NSP / XCI)"), "Podfoldery Nintendo Switch ([BASE] NSP / XCI)", "C02745");
    assert_eq!(i18n::tr("The name of a game or custom entry in Ludusavi that holds the saves of every game this emulator runs. After playing any of them, that entry is backed up. Leave empty to back up each game under its own name."), "Nazwa gry lub niestandardowego wpisu w Ludusavi obejmującego zapisy gier uruchamianych przez ten emulator. Gdy skończysz grać w dowolną z tych gier, Heronite utworzy kopię zapisów ze wskazanego wpisu. Jeśli pozostawisz pole puste, zapisy każdej gry będą kopiowane pod jej własną nazwą.", "C02751");
    assert_eq!(
        i18n::tr("Select file (its whole folder is shared)"),
        "Wybierz plik (rozszerzenie uzyska dostęp do całego folderu zawierającego ten plik)",
        "C03435"
    );
    assert_eq!(i18n::tr("Sensitive access"), "Dostęp o podwyższonym ryzyku", "C03584");
    assert_eq!(i18n::tr("Update permission changes"), "Zmiany uprawnień wprowadzane przez aktualizację", "C03610");
    assert_eq!(i18n::tr("Hidden games stay out of sight until the PIN is typed, and again once the switch is off or Heronite restarts. This keeps them private in Heronite; their files are not encrypted."), "Ukryte gry pojawią się po wpisaniu kodu PIN. Heronite ponownie je ukryje po wyłączeniu tej opcji lub ponownym uruchomieniu aplikacji. Ukrycie działa tylko w Heronite. Pliki gier nie są szyfrowane.", "C03764");
    assert_eq!(i18n::tr("This game uses {anticheat}, which works on Linux with Proton and its anti-cheat runtime. The game runs with plain Wine now."), "Gra korzysta z {anticheat}. Ten system działa w Linuksie z Protonem i jego środowiskiem obsługi zabezpieczeń anti-cheat. Obecnie gra jest uruchamiana przez samo Wine.", "C04085");
    assert_eq!(
        i18n::tr("A copy of what the restore may have replaced is kept: Undo puts it back."),
        "Zachowano kopię plików, które mogły zostać zastąpione podczas przywracania. Opcja „Cofnij” pozwala je odzyskać.",
        "C04130"
    );
    assert_eq!(i18n::tr("Fully overridden"), "Żaden plik moda nie ma pierwszeństwa", "C04423");
    assert_eq!(i18n::tr("Loses files to {n} mod"), "Konflikty plików: pierwszeństwo innych modów (liczba: {n})", "C04435");
    assert_eq!(i18n::tr("Loses files to {n} mods"), "Konflikty plików: pierwszeństwo innych modów (liczba: {n})", "C04436");
    assert_eq!(i18n::tr("Wins files from {n} mod"), "Ma pierwszeństwo przed plikami innego moda ({n})", "C04513");
    assert_eq!(i18n::tr("Wins files from {n} mods"), "Ma pierwszeństwo przed plikami innych modów ({n})", "C04514");
    assert_eq!(i18n::tr("Guide and the keyboard shortcut open it at any time Heronite is running, with the volume, the controllers and a way back to Heronite. Heronite then reads the controllers all the time, and Guide is the overlay's even outside games."), "Gdy Heronite działa, w każdej chwili możesz otworzyć nakładkę przyciskiem Guide lub skrótem klawiaturowym, aby zmienić głośność, sprawdzić kontrolery lub wrócić do Heronite. W tym trybie Heronite cały czas odczytuje dane z kontrolerów, a przycisk Guide jest zarezerwowany dla nakładki także poza grą.", "C04658");
    assert_eq!(i18n::tr("The add-on version lets add-ons change the game's image. Anti-cheats look for it more often, so use it in single-player games only."), "Wersja z obsługą dodatków pozwala im zmieniać obraz gry. Systemy anti-cheat częściej sprawdzają, czy jest używana. Korzystaj z niej tylko w grach jednoosobowych.", "C05046");
    assert_eq!(
        i18n::tr("{name} · not available with anti-cheat"),
        "{name} · niedostępne w tej grze ze względu na zabezpieczenia anti-cheat",
        "C05085"
    );
    assert_eq!(
        i18n::tr("{n} other games use the ReShade in this folder; removing it here keeps their files."),
        "Z ReShade w tym folderze korzystają też inne gry ({n}). Po usunięciu ReShade dla bieżącej gry wspólne pliki pozostaną na miejscu.",
        "C05091"
    );
    assert_eq!(i18n::tr("Outside the sandbox, as before: your scripts before and after launch, cloud saves and the store's own tools (legendary, gogdl, nile)."), "Poza piaskownicą, tak jak wcześniej, działają Twoje skrypty wykonywane przed uruchomieniem gry i po jej zamknięciu, synchronizacja zapisów w chmurze oraz narzędzia sklepu (legendary, gogdl, nile).", "C05117");
    assert_eq!(
        i18n::tr("{pct}% on {year} ({time}), and the year is not over."),
        "Zmiana czasu gry: {pct}% względem roku {year} ({time} w tamtym roku). Bieżący rok jeszcze się nie skończył.",
        "C07077"
    );
    assert_eq!(i18n::tr("{pct}% on {year} ({time})."), "Zmiana czasu gry: {pct}% względem roku {year} ({time} w tamtym roku).", "C07078");
    assert_eq!(i18n::tr("Deleted"), "Do trwałego usunięcia", "C07116");
    assert_eq!(
        i18n::tr("Deleted. Games compile them again as they run, and stutter for a while until they do."),
        "Te pliki zostaną usunięte. Gry skompilują je ponownie podczas działania, co może chwilowo powodować przycięcia.",
        "C07117"
    );
    assert_eq!(
        i18n::tr("Deleted. They are rebuilt by themselves when needed."),
        "Te pliki zostaną usunięte. W razie potrzeby zostaną odtworzone automatycznie.",
        "C07118"
    );
    assert_eq!(i18n::tr("Keep the same library on every PC you play on, and a copy of your Heronite backups, game saves and screenshots. Each PC writes only its own files, so nothing is overwritten."), "Korzystaj z tej samej biblioteki na każdym komputerze, na którym grasz. Możesz też przechowywać w chmurze kopie zapisów gier i zrzutów ekranu oraz dodatkowe egzemplarze kopii zapasowych Heronite. Każdy komputer zapisuje własne pliki i nie nadpisuje plików innych komputerów.", "C07465");
    assert_eq!(i18n::tr("Sort by playtime"), "Sortuj według czasu gry", "C07713");
    // C07994: upstream PR #642 replaced the controller/overlay key.
    assert_eq!(i18n::tr("Windows cannot block the controller: the game also receives Back + Start. The open panel takes the focus, which keeps its buttons out of most games; games that read the controller in the background still receive them."), "Windows cannot block the controller: the game also receives Back + Start. The open panel takes the focus, which keeps its buttons out of most games; games that read the controller in the background still receive them.", "C07994 retired");
    assert_eq!(i18n::tr("Windows cannot block the controller: the game also receives {held}. The open panel takes the focus, which keeps its buttons out of most games; games that read the controller in the background still receive them."), "System Windows nie może zablokować sygnałów z kontrolera, więc naciśnięcie {held} trafia również do gry. Po otwarciu panel staje się aktywnym oknem. Większość gier nie odbiera wtedy naciśnięć przycisków używanych do obsługi panelu. Gry odczytujące sygnały z kontrolera w tle nadal je odbierają.", "C07994 successor");
    // C00005: PR #639 replaced the old achievement-notice keys.
    assert_eq!(
        i18n::tr("A desktop notification when a game unlocks something, while it runs and after it ends."),
        "A desktop notification when a game unlocks something, while it runs and after it ends.",
        "C00005 retired key 1"
    );
    assert_eq!(
        i18n::tr("Turn on the overlay in Settings → Overlay."),
        "Turn on the overlay in Settings → Overlay.",
        "C00005 retired key 2"
    );
    assert_eq!(i18n::tr("While a game runs, its game files are checked every few seconds and what it unlocks shows over it. Needs the overlay (Settings → Overlay)."), "While a game runs, its game files are checked every few seconds and what it unlocks shows over it. Needs the overlay (Settings → Overlay).", "C00005 retired key 3");
    assert_eq!(i18n::tr("A desktop notification for new achievements that don't show over the game: the ones found after a game ends, and every one when the option above is off."), "Powiadomienie na pulpicie o nowych osiągnięciach, które nie są wyświetlane nad grą: wykrytych po jej zakończeniu oraz wszystkich nowych osiągnięciach, gdy powyższa opcja jest wyłączona.", "C00005 successor 1");
    assert_eq!(i18n::tr("What a game unlocks while it runs shows in a card over it, with the overlay on or off. Where nothing can be drawn over the game (a desktop without layer-shell, or a game in exclusive fullscreen), a desktop notification shows instead."), "Osiągnięcia odblokowane podczas gry pojawiają się na karcie nad grą niezależnie od tego, czy nakładka jest włączona. Gdy wyświetlanie nad grą jest niemożliwe (środowisko graficzne bez obsługi layer-shell lub gra w wyłącznym trybie pełnoekranowym), zamiast karty pojawia się powiadomienie na pulpicie.", "C00005 successor 2");
    assert_eq!(i18n::tr("Achievements from Steam, GOG, Epic Games and RetroAchievements. Heronite keeps its own copy of them, so your history stays even if a store or an account goes away."), "Osiągnięcia ze Steam, GOG, Epic Games i RetroAchievements. Heronite przechowuje ich kopię, więc zachowasz historię, nawet jeśli sklep przestanie działać lub konto przestanie istnieć.", "C00007");
    assert_eq!(
        i18n::tr("Adds the time of unlocks made before you connected."),
        "Dodaje daty i godziny odblokowań sprzed połączenia konta.",
        "C00009"
    );
    assert_eq!(
        i18n::tr("Adds the time of unlocks made before you connected. It is at retroachievements.org → Settings → Keys."),
        "Dodaje daty i godziny odblokowań sprzed połączenia konta. Klucz znajdziesz na retroachievements.org → Settings → Keys.",
        "C00010"
    );
    assert_eq!(
        i18n::tr("Counts include DLC sets whether or not you own the DLC; Steam counts only the DLC you own."),
        "Liczby obejmują zestawy osiągnięć z DLC bez względu na to, czy masz dane DLC. Steam uwzględnia tylko DLC, które masz.",
        "C00025"
    );
    assert_eq!(
        i18n::tr("No save states, rewind or cheats; earns hardcore points."),
        "Bez zapisów stanu, cofania rozgrywki i cheatów. Tryb pozwala zdobywać punkty hardcore.",
        "C00059"
    );
    assert_eq!(i18n::tr("On one line, cut when it is long."), "W jednym wierszu, z obcięciem zbyt długiego tekstu.", "C00063");
    assert_eq!(
        i18n::tr("RetroAchievements no longer accepts the saved sign-in (the password changed?). Sign in again."),
        "RetroAchievements odrzuciło zapisany token logowania. Być może hasło się zmieniło. Zaloguj się ponownie.",
        "C00089"
    );
    assert_eq!(i18n::tr("Uncommon"), "Niezbyt częste", "C00137");
    assert_eq!(i18n::tr("Updated just now"), "Odświeżono przed chwilą", "C00146");
    assert_eq!(i18n::tr("Updated {date}"), "Odświeżono: {date}", "C00147");
    assert_eq!(i18n::tr("Updated {n} h ago"), "Odświeżono {n} godz. temu", "C00148");
    assert_eq!(i18n::tr("Updated {n} min ago"), "Odświeżono {n} min temu", "C00149");
    assert_eq!(i18n::tr("All ages"), "Dla wszystkich grup wiekowych", "C00187");
    assert_eq!(i18n::tr("In a game's facts and Details."), "W informacjach o grze i w sekcji „Szczegóły”.", "C00197");
    assert_eq!(i18n::tr("Rating board shown first"), "Preferowany system klasyfikacji wiekowej", "C00200");
    assert_eq!(i18n::tr("Rating pending"), "Oczekuje na klasyfikację wiekową", "C00201");
    assert_eq!(i18n::tr("Show age ratings"), "Pokaż kategorie wiekowe", "C00202");
    assert_eq!(i18n::tr("Shown in a game's facts and used by the View menu's “Ages up to”. When this board did not rate a game, the next one that did is shown."), "Kategoria wiekowa jest widoczna w informacjach o grze i służy do filtrowania opcją „Wiek do” w menu Widok. Jeśli preferowany system nie sklasyfikował gry, Heronite pokaże kategorię z pierwszego kolejnego systemu, który ją sklasyfikował.", "C00203");
    assert_eq!(i18n::tr("Unrated"), "Bez kategorii wiekowej", "C00207");
    assert_eq!(
        i18n::tr("Signed in, but the account information could not be read"),
        "Zalogowano, ale nie udało się odczytać informacji o koncie",
        "C00224"
    );
    assert_eq!(i18n::tr("Could not restore the backup: {error}"), "Nie udało się przywrócić danych z kopii zapasowej: {error}", "C00273");
    assert_eq!(i18n::tr("Each backup is a dated folder you can open and browse. Files that did not change are shared with the previous backup, so a new one only takes the space of what changed. Scheduled backups run while Heronite is open, never during a game."), "Każda kopia zapasowa to folder z datą, który możesz otworzyć i przejrzeć. Pliki bez zmian są współdzielone z poprzednią kopią, więc dodatkowego miejsca wymagają tylko nowe i zmienione pliki. Zaplanowane kopie powstają, gdy Heronite jest uruchomiony, nigdy podczas gry.", "C00276");
    assert_eq!(
        i18n::tr("Game saves are backed up by Ludusavi (Settings → Saves). Installed games are not backed up."),
        "Kopie zapasowe zapisów gier tworzy Ludusavi (Ustawienia → Zapisy). Zainstalowane gry nie są objęte kopią zapasową.",
        "C00279"
    );
    assert_eq!(i18n::tr("logs"), "dzienników", "C00311");
    assert_eq!(i18n::tr("mods and their downloads"), "modów i ich pobranych plików", "C00312");
    assert_eq!(i18n::tr("{size} ({new} new)"), "{size} (nowe dane: {new})", "C00317");
    assert_eq!(i18n::tr("Not set up"), "Nieskonfigurowany", "C00368");
    assert_eq!(i18n::tr("50 to 100 hours"), "50–100 godzin", "C00443");
    assert_eq!(
        i18n::tr("A view with this name exists. Replace it with the current filters, or type another name."),
        "Widok o tej nazwie już istnieje. Zapisz w nim bieżące filtry lub wpisz inną nazwę.",
        "C00452"
    );
    assert_eq!(i18n::tr("Could not change status: {err}"), "Nie udało się zmienić statusu: {err}", "C00523");
    assert_eq!(
        i18n::tr("Do you want to uninstall \"{title}\"?\nIt stays in Collection with its playtime and status, marked as not installed."),
        "Odinstalować „{title}”?\nGra pozostanie w kolekcji z dotychczasowym czasem gry i statusem, oznaczona jako niezainstalowana.",
        "C00555"
    );
    assert_eq!(i18n::tr("From your ROM folders."), "Z Twoich folderów z plikami ROM.", "C00585");
    assert_eq!(i18n::tr("Group by developer"), "Grupuj według twórcy gry", "C00595");
    assert_eq!(i18n::tr("No store page is known for this game."), "Brak adresu strony tej gry w sklepie.", "C00696");
    assert_eq!(i18n::tr("Not emulated"), "Nieemulowane", "C00699");
    assert_eq!(i18n::tr("Restore default presets"), "Przywróć domyślne zestawy ustawień", "C00783");
    assert_eq!(i18n::tr("Status: {name}"), "Status: {name}", "C00832");
    assert_eq!(
        i18n::tr("stores the current filters, sort and grouping in the preset."),
        "zapisuje bieżące filtry, sortowanie i grupowanie w zestawie ustawień.",
        "C00944"
    );
    assert_eq!(i18n::tr("Developer"), "Twórca gry", "C01090");
    assert_eq!(i18n::tr("Logs"), "Dzienniki", "C01144");
    assert_eq!(
        i18n::tr("Update with your AUR helper, for example yay -Syu"),
        "Zaktualizuj za pomocą programu do obsługi AUR, na przykład yay -Syu",
        "C01244"
    );
    assert_eq!(i18n::tr("The art behind the game in console mode"), "Grafika w tle gry w trybie konsoli", "C01333");
    assert_eq!(
        i18n::tr("It is in use: console mode goes back to Heronite's own look."),
        "Ten motyw jest w użyciu: tryb konsoli wróci do domyślnego wyglądu Heronite.",
        "C01382"
    );
    assert_eq!(i18n::tr("No picture of its own, not even the sources'"), "Bez własnej grafiki, nawet tej ze źródeł", "C01403");
    assert_eq!(i18n::tr("{n} picture"), "Grafiki: {n}", "C01411");
    assert_eq!(i18n::tr("{n} pictures"), "Grafiki: {n}", "C01412");
    assert_eq!(i18n::tr("A dashboard first: what you play, the week, downloads and a pick; the menu always at hand."), "Na początku panel główny z ostatnio uruchamianymi grami, podsumowaniem tygodnia, pobieraniem i propozycją gry. Menu jest zawsze pod ręką.", "C01413");
    assert_eq!(i18n::tr("Chips and genres"), "Etykiety i gatunki", "C01421");
    assert_eq!(i18n::tr("Facts as"), "Sposób wyświetlania informacji", "C01422");
    assert_eq!(i18n::tr("One line"), "Jeden wiersz", "C01429");
    assert_eq!(i18n::tr("Play, status, favourite, more"), "Graj, status, ulubione, więcej", "C01432");
    assert_eq!(i18n::tr("Developer, size, score and the store pages."), "Twórca gry, rozmiar, ocena i strony sklepów.", "C01446");
    assert_eq!(i18n::tr("Launch screen shade"), "Przyciemnienie ekranu startowego", "C01450");
    assert_eq!(i18n::tr("Logo on black"), "Logo na czarnym tle", "C01451");
    assert_eq!(i18n::tr("Automatic (the controller's)"), "Automatycznie (według kontrolera)", "C01489");
    assert_eq!(i18n::tr("Covers per shelf"), "Limit okładek na półkę", "C01517");
    assert_eq!(i18n::tr("Dashboard: a pick from the backlog"), "Panel główny: propozycja gry do zagrania", "C01522");
    assert_eq!(
        i18n::tr("LB and RB switch between the tabs. Each shows its games in a layout."),
        "LB i RB przełączają karty. Gry na każdej karcie pojawiają się w wybranym układzie.",
        "C01574"
    );
    assert_eq!(i18n::tr("Plan to play, up to 15 hours"), "Gry planowane lub jeszcze niegrane, do 15 godzin na główny wątek", "C01613");
    assert_eq!(
        i18n::tr("Right on the last one goes back to the first."),
        "Na ostatnim elemencie ruch w prawo przenosi zaznaczenie na pierwszy.",
        "C01622"
    );
    assert_eq!(i18n::tr("Six from the backlog, new every day"), "Codzienny wybór do sześciu gier do zagrania", "C01647");
    assert_eq!(i18n::tr("Start from"), "Motyw bazowy", "C01654");
    assert_eq!(i18n::tr("The shelves without the focus step back."), "Półki poza zaznaczeniem są przyciemniane.", "C01676");
    assert_eq!(
        i18n::tr("A light background makes the whole console light. A colour left empty keeps the built-in one, which always reads."),
        "Jasne tło rozjaśnia cały tryb konsoli. Gdy pole koloru jest puste, interfejs użyje domyślnego koloru, aby zachować czytelność.",
        "C01722"
    );
    assert_eq!(i18n::tr("Spotlight"), "Spotlight", "C01774");
    assert_eq!(
        i18n::tr("2:3, 3:4, 11:15 and 5:7 share one picture"),
        "Formaty 2:3, 3:4, 11:15 i 5:7 korzystają z tej samej grafiki",
        "C01801"
    );
    assert_eq!(i18n::tr("Developers"), "Twórcy gry", "C01877");
    assert_eq!(i18n::tr("From a screenshot…"), "Ze zrzutu ekranu…", "C01914");
    assert_eq!(
        i18n::tr("Games the sources are not sure about wait here."),
        "Tutaj trafiają gry, których źródła nie rozpoznały jednoznacznie.",
        "C01922"
    );
    assert_eq!(i18n::tr("Grid and Focus covers"), "Okładki w siatce i widoku szczegółowym", "C01924");
    assert_eq!(i18n::tr("Hash matches"), "Zgodny skrót pliku ROM", "C01925");
    assert_eq!(i18n::tr("It starts after the update running now"), "Rozpocznie się po zakończeniu bieżącej aktualizacji", "C01946");
    assert_eq!(i18n::tr("It starts after the update running now."), "Rozpocznie się po zakończeniu bieżącej aktualizacji.", "C01947");
    assert_eq!(i18n::tr("Keep running in tray"), "Pozostaw aplikację uruchomioną w zasobniku systemowym", "C01954");
    assert_eq!(i18n::tr("Not asked: the others found it"), "Pominięto to źródło: inne znalazły grę", "C02022");
    assert_eq!(i18n::tr("Not kept on this PC"), "Nieprzechowywane na tym komputerze", "C02026");
    assert_eq!(i18n::tr("Not linked"), "Niepowiązane", "C02027");
    assert_eq!(
        i18n::tr("Nothing to show. Logs appear here after a game is launched."),
        "Brak danych do wyświetlenia. Dzienniki pojawią się tutaj po uruchomieniu gry.",
        "C02031"
    );
    assert_eq!(
        i18n::tr(
            "Remove {title} from Collection? This does not uninstall the game. Playtime, status, and Collection images for it are deleted."
        ),
        "Usunąć {title} z kolekcji? Gra nie zostanie odinstalowana. Jej czas gry, status i obrazy w kolekcji zostaną usunięte.",
        "C02072"
    );
    assert_eq!(i18n::tr("Remove “{name}”? No game is on it."), "Usunąć „{name}”? Żadna gra nie ma tego statusu.", "C02077");
    assert_eq!(
        i18n::tr("Runs inside the game folder, like a terminal opened there. Example: ./start.sh --fullscreen"),
        "Polecenie uruchamia się w folderze gry, tak jak w otwartym w nim terminalu. Przykład: ./start.sh --fullscreen",
        "C02089"
    );
    assert_eq!(i18n::tr("Save state"), "Zapis stanu", "C02092");
    assert_eq!(i18n::tr("Screenshot failed"), "Nie udało się zrobić zrzutu ekranu", "C02100");
    assert_eq!(i18n::tr("Set in Covers"), "Ustawiono w sekcji „Okładki”", "C02116");
    assert_eq!(i18n::tr("Set in Images"), "Ustawiono w sekcji „Obrazy”", "C02117");
    assert_eq!(i18n::tr("The update keeps going when this is hidden"), "Aktualizacja trwa dalej po ukryciu tego okna", "C02177");
    assert_eq!(i18n::tr("Use for Background"), "Ustaw jako tło", "C02217");
    assert_eq!(i18n::tr("Use for Logo"), "Ustaw jako logo", "C02218");
    assert_eq!(i18n::tr("Use for Square"), "Ustaw jako kwadratową okładkę", "C02219");
    assert_eq!(i18n::tr("Use for Tall"), "Ustaw jako pionową okładkę", "C02220");
    assert_eq!(i18n::tr("Use for Wide"), "Ustaw jako szeroką okładkę", "C02221");
    assert_eq!(i18n::tr("Waiting for the update running now"), "Oczekiwanie na zakończenie bieżącej aktualizacji", "C02225");
    assert_eq!(i18n::tr("Your logo from Images is shown instead"), "Zamiast tego wyświetlane jest Twoje logo z sekcji „Obrazy”", "C02250");
    assert_eq!(
        i18n::tr("Your picture from Covers is shown instead"),
        "Zamiast tego wyświetlana jest Twoja grafika z sekcji „Okładki”",
        "C02251"
    );
    assert_eq!(i18n::tr("h"), "godz.", "C02271");
    assert_eq!(i18n::tr("kept, not shown now"), "zachowane, obecnie niewyświetlane", "C02273");
    assert_eq!(i18n::tr("used in Console mode"), "używane w trybie konsoli", "C02298");
    assert_eq!(i18n::tr("used on the desktop and in Console mode"), "używane na pulpicie i w trybie konsoli", "C02300");
    assert_eq!(i18n::tr("Open Downloads"), "Otwórz sekcję „Pobieranie”", "C02409");
    assert_eq!(
        i18n::tr("Put them all in the queue, one after the other."),
        "Dodaj wszystkie aktualizacje do kolejki, jedną po drugiej.",
        "C02415"
    );
    assert_eq!(i18n::tr("{h} h {m} min"), "{h} godz. {m} min", "C02439");
    assert_eq!(i18n::tr("EA changed how its service answers, so your EA library cannot be read for now; a Heronite update may be needed. Your installed EA games are not affected."), "EA zmieniła sposób, w jaki jej usługa odpowiada na zapytania. Na razie nie można odczytać Twojej biblioteki EA. Może być potrzebna aktualizacja Heronite. Nie wpływa to na już zainstalowane gry EA.", "C02456");
    assert_eq!(i18n::tr("Optional, apart from the EA app's own sign-in above. Connect your EA account to also see the games you own that are not installed; they install through the EA app."), "Połączenie konta EA jest opcjonalne i niezależne od logowania do aplikacji EA. Pozwala zobaczyć także posiadane gry, których jeszcze nie zainstalowano. Zainstalujesz je za pomocą aplikacji EA.", "C02460");
    assert_eq!(i18n::tr("Download one from the Wine Manager."), "Pobierz wersję Wine lub Protona w Menedżerze Wine.", "C02557");
    assert_eq!(i18n::tr("Emulators found on this PC. Tick the ones to add; each starts with the platforms of its catalog entry."), "Na tym komputerze znaleziono emulatory. Zaznacz te, które chcesz dodać. Każdy otrzyma początkowo platformy przypisane do jego wpisu w katalogu.", "C02571");
    assert_eq!(
        i18n::tr("Import emulator paths, ROM folders and glob patterns from Steam ROM Manager. Your Steam shortcuts are left untouched."),
        "Importuj ścieżki emulatorów, foldery ROM i wzorce glob ze Steam ROM Manager. Twoje skróty Steam pozostaną bez zmian.",
        "C02596"
    );
    assert_eq!(i18n::tr("Import from Steam ROM Manager"), "Importuj ze Steam ROM Manager", "C02597");
    assert_eq!(i18n::tr("Import from Steam ROM Manager…"), "Importuj ze Steam ROM Manager…", "C02598");
    assert_eq!(i18n::tr("Not installed yet?"), "Jeszcze nie zainstalowano?", "C02650");
    assert_eq!(i18n::tr("ROM extensions"), "Rozszerzenia plików ROM", "C02676");
    assert_eq!(i18n::tr("ROM extensions (comma-separated)"), "Rozszerzenia plików ROM (oddzielone przecinkami)", "C02677");
    assert_eq!(i18n::tr("RetroArch core (.so)"), "Rdzeń RetroArch (.so)", "C02691");
    assert_eq!(
        i18n::tr("Shows up under this name in your library and categories. Automatic console metadata may not match."),
        "Ta nazwa systemu będzie widoczna w bibliotece i kategoriach. Automatyczne dopasowanie metadanych konsoli może się nie udać.",
        "C02734"
    );
    assert_eq!(
        i18n::tr("The console or system games launch on. Used to group and filter your library."),
        "Platforma, na której działają gry. Służy do grupowania i filtrowania biblioteki.",
        "C02749"
    );
    assert_eq!(
        i18n::tr("This game has not been saved. Close and discard what you typed?"),
        "Nie zapisano wpisu tej gry. Zamknąć i odrzucić wpisane dane?",
        "C02755"
    );
    assert_eq!(
        i18n::tr("This title has more than one ROM. Pick which disc to launch."),
        "Ten tytuł zawiera więcej niż jeden plik ROM. Wybierz płytę do uruchomienia.",
        "C02756"
    );
    assert_eq!(
        i18n::tr("Write a custom user agent here to be used on this browser app/game"),
        "Wpisz własny User-Agent dla tej aplikacji lub gry przeglądarkowej",
        "C02777"
    );
    assert_eq!(i18n::tr("Looking in PATH and the usual folders…"), "Wyszukiwanie w PATH i typowych folderach…", "C02820");
    assert_eq!(i18n::tr("Looks in PATH and the usual folders"), "Wyszukuje w PATH i typowych folderach", "C02821");
    assert_eq!(
        i18n::tr("No emulators were found on PATH or in the usual folders. Add one manually."),
        "Nie znaleziono emulatorów w PATH ani w typowych folderach. Dodaj emulator ręcznie.",
        "C02822"
    );
    assert_eq!(i18n::tr("Clear completed downloads"), "Wyczyść listę zakończonych pobrań", "C02868");
    assert_eq!(i18n::tr("DOWNLOADS"), "POBIERANIE", "C02904");
    assert_eq!(
        i18n::tr("Epic games keep the name of their folder: pick a folder named {name}, or rename it back."),
        "Gry Epic wymagają zachowania nazwy folderu. Wskaż folder o nazwie {name} lub przywróć mu tę nazwę.",
        "C02927"
    );
    assert_eq!(i18n::tr("Install size"), "Rozmiar po instalacji", "C02968");
    assert_eq!(i18n::tr("Installed · {size} · A uninstalls"), "Zainstalowano · {size} · A: odinstaluj", "C02974");
    assert_eq!(i18n::tr("Press play to start the queue"), "Naciśnij przycisk z ikoną odtwarzania, aby uruchomić kolejkę", "C03057");
    assert_eq!(i18n::tr("The login window closed without a code."), "Okno logowania zostało zamknięte bez uzyskania kodu.", "C03136");
    assert_eq!(i18n::tr("Nothing new on your lists"), "Brak nowych pozycji na Twoich listach", "C03330");
    assert_eq!(
        i18n::tr("Sources made by the community are installed from Settings → Metadata on the desktop."),
        "Źródła tworzone przez społeczność możesz zainstalować w sekcji Ustawienia → Metadane w trybie komputerowym.",
        "C03343"
    );
    assert_eq!(i18n::tr("Enter secret…"), "Wpisz wartość poufną…", "C03497");
    assert_eq!(i18n::tr("Hide secret"), "Ukryj wartość poufną", "C03512");
    assert_eq!(i18n::tr("Reveal secret"), "Pokaż wartość poufną", "C03575");
    assert_eq!(i18n::tr("Sensitive"), "Dostęp o podwyższonym ryzyku", "C03583");
    assert_eq!(i18n::tr("Details rows"), "Wiersze sekcji „Szczegóły”", "C03630");
    assert_eq!(
        i18n::tr("Pick the rows Details shows. A row a game has no value for stays out anyway."),
        "Wybierz wiersze widoczne w sekcji „Szczegóły”. Wiersze bez danych dla danej gry zostaną pominięte.",
        "C03633"
    );
    assert_eq!(i18n::tr("Starts like Play, with this game's settings; counts as playtime and Stop closes it."), "Akcja uruchamia się z ustawieniami gry, tak jak po wybraniu „Graj”. Jej czas działania wlicza się do czasu gry. Przycisk „Zatrzymaj” kończy akcję.", "C03663");
    assert_eq!(i18n::tr("Set for the game's program in Windows while it runs, then put back. Games Steam or another launcher starts keep Windows' choice."), "Preferencja karty graficznej tego programu obowiązuje w systemie Windows podczas gry. Po jej zakończeniu wraca poprzednie ustawienie. W grach uruchamianych przez Steam lub inny launcher kartę wybiera Windows.", "C03745");
    assert_eq!(
        i18n::tr("Pick the game the times are of. Your pick is kept when the times are refreshed."),
        "Wybierz grę, której dotyczą dane o czasie ukończenia. Wybór zostanie zachowany przy odświeżaniu danych.",
        "C03787"
    );
    assert_eq!(
        i18n::tr("Cannot make {path} executable: it does not exist"),
        "Nie można nadać uprawnienia do wykonania: {path} nie istnieje",
        "C03816"
    );
    assert_eq!(
        i18n::tr("Store setups are not supported; install the game from its store instead"),
        "Ten sposób instalacji gier ze sklepu nie jest obsługiwany. Zainstaluj grę za pomocą właściwego sklepu",
        "C03892"
    );
    assert_eq!(i18n::tr("Installed favourites"), "Zainstalowane gry z ulubionych", "C03968");
    assert_eq!(i18n::tr("The developer set {anticheat} to refuse Linux, so the game cannot run here whatever the settings. AreWeAntiCheatYet lists it as denied."), "Twórca gry skonfigurował {anticheat} tak, aby blokować uruchamianie gry w Linuksie. Gra nie zadziała tutaj niezależnie od ustawień. W AreWeAntiCheatYet ma status blokady.", "C04062");
    assert_eq!(i18n::tr("This game uses {anticheat}, which works on Linux through Proton's anti-cheat runtime. The runtime is off for this game."), "Gra korzysta z {anticheat}. Ten system działa w Linuksie dzięki środowisku obsługi zabezpieczeń anti-cheat w Protonie. Środowisko jest wyłączone dla tej gry.", "C04084");
    assert_eq!(i18n::tr("Turn on the anti-cheat runtime and play"), "Włącz środowisko obsługi zabezpieczeń anti-cheat i zagraj", "C04090");
    assert_eq!(i18n::tr("Windows games expect these runtimes to be installed, and this game's prefix does not have them yet. Heronite installs them with winetricks, in this prefix only."), "Gry Windows wymagają tych składników uruchomieniowych, których jeszcze nie ma w prefiksie tej gry. Heronite zainstaluje je przez winetricks wyłącznie w tym prefiksie.", "C04099");
    assert_eq!(i18n::tr("Ludusavi removes the oldest backups past these numbers. Locked backups are never removed: lock one in the game's Saves tab. Differential backups only store what changed since the last full one."), "Po przekroczeniu tych limitów Ludusavi usuwa najstarsze kopie i pomija kopie zablokowane. Aby zabezpieczyć kopię przed usunięciem, wybierz „Zablokuj” na karcie „Zapisy” danej gry. Kopie różnicowe zawierają tylko zmiany od ostatniej pełnej kopii.", "C04164");
    assert_eq!(i18n::tr("Ludusavi's list of games and where they keep saves. It updates by itself once a day; update it now when a new game is not found."), "Lista Ludusavi z grami i lokalizacjami ich zapisów. Aktualizuje się automatycznie raz na dobę. Jeśli brakuje nowej gry, zaktualizuj listę teraz.", "C04166");
    assert_eq!(
        i18n::tr("No backup folder yet. Set one in Settings → Saves."),
        "Nie ustawiono jeszcze folderu kopii zapasowych. Wskaż go w sekcji Ustawienia → Zapisy.",
        "C04175"
    );
    assert_eq!(
        i18n::tr("Off for this game, whatever Settings → Saves says."),
        "Wyłączone dla tej gry niezależnie od opcji w sekcji Ustawienia → Zapisy.",
        "C04183"
    );
    assert_eq!(i18n::tr("Off, as in Settings → Saves."), "Wyłączone zgodnie z ustawieniem w sekcji Ustawienia → Zapisy.", "C04184");
    assert_eq!(
        i18n::tr("On for this game, whatever Settings → Saves says."),
        "Włączone dla tej gry niezależnie od opcji w sekcji Ustawienia → Zapisy.",
        "C04185"
    );
    assert_eq!(i18n::tr("On, as in Settings → Saves."), "Włączone zgodnie z ustawieniem w sekcji Ustawienia → Zapisy.", "C04186");
    assert_eq!(
        i18n::tr("Nexus Mods refused the API key. Paste it again in Settings → Mods."),
        "Nexus Mods odrzucił klucz API. Wklej go ponownie w sekcji Ustawienia → Mody.",
        "C04275"
    );
    assert_eq!(
        i18n::tr("Add your Nexus Mods API key in Settings → Mods to check the Nexus Mods updates"),
        "Dodaj klucz API Nexus Mods w sekcji Ustawienia → Mody, aby sprawdzać aktualizacje w Nexus Mods",
        "C04289"
    );
    assert_eq!(
        i18n::tr("Add your Nexus Mods API key in Settings → Mods to download from Nexus Mods"),
        "Dodaj klucz API Nexus Mods w sekcji Ustawienia → Mody, aby pobierać z Nexus Mods",
        "C04290"
    );
    assert_eq!(i18n::tr("The \"Mod manager download\" button of Nexus Mods and \"Install with mod manager\" of Thunderstore start the download in Heronite."), "W Nexus Mods kliknij „Mod manager download”, a w Thunderstore „Install with mod manager”, aby rozpocząć pobieranie w Heronite.", "C04340");
    assert_eq!(
        i18n::tr("The launch options of {game} use shell syntax, which Heronite does not change. {paste}"),
        "Opcje uruchamiania gry {game} używają składni powłoki. Heronite nie zmienia tych opcji. {paste}",
        "C04347"
    );
    assert_eq!(i18n::tr("Overridden by {n}"), "Pierwszeństwo mają inne mody ({n})", "C04460");
    assert_eq!(i18n::tr("Overrides {n}"), "Ma pierwszeństwo przed innymi modami ({n})", "C04461");
    assert_eq!(
        i18n::tr("Notes on the days you played, on screenshots, and where you left off."),
        "Notatki z dni gry i do zrzutów ekranu oraz zapiski o tym, gdzie kończysz rozgrywkę.",
        "C04577"
    );
    assert_eq!(i18n::tr("Moment at {time}"), "Chwila oznaczona o {time}", "C04675");
    assert_eq!(
        i18n::tr("While the overlay is open, or the Guide button is held, the game does not get the controller's buttons."),
        "Gdy nakładka jest otwarta lub przycisk Guide jest przytrzymany, naciśnięcia przycisków kontrolera nie są przekazywane do gry.",
        "C04739"
    );
    assert_eq!(
        i18n::tr("About {ram} of RAM and {vram} of video memory while a game runs"),
        "Około {ram} pamięci RAM i {vram} pamięci wideo podczas gry",
        "C04817"
    );
    assert_eq!(
        i18n::tr("Recording {monitor} ({codec} through {encoder})"),
        "Nagrywanie monitora {monitor} ({codec}, enkoder: {encoder})",
        "C04876"
    );
    assert_eq!(
        i18n::tr("The last {n} s of the game, marked as a moment."),
        "Ostatnie {n} s gry, zapisane i oznaczone jako chwila.",
        "C04906"
    );
    assert_eq!(
        i18n::tr("{w} × {h} at {fps} FPS, {mbps} Mbit/s {codec} through {encoder}"),
        "{w} × {h}, {fps} FPS, {mbps} Mbit/s, {codec}, enkoder: {encoder}",
        "C04940"
    );
    assert_eq!(
        i18n::tr("ReShade updated to {version}. Its settings and presets stay."),
        "Zaktualizowano ReShade do wersji {version}. Zachowano konfigurację i zapisane zestawy ustawień.",
        "C05011"
    );
    // C05180: upstream PR #642 replaced the controller/overlay key.
    assert_eq!(
        i18n::tr("Back + Start + X saves the replay and Back + Start + Y marks a moment: turn one of them off to use its button here."),
        "Back + Start + X saves the replay and Back + Start + Y marks a moment: turn one of them off to use its button here.",
        "C05180 retired"
    );
    assert_eq!(
        i18n::tr("{held} + X saves the replay and {held} + Y marks a moment: turn one of them off to use its button here."),
        "{held} + X zapisuje powtórkę, a {held} + Y oznacza chwilę: wyłącz jeden z tych skrótów, aby użyć tutaj jego przycisku.",
        "C05180 successor"
    );
    // C05182: upstream PR #642 replaced the controller/overlay key.
    assert_eq!(
        i18n::tr("Back + Start + Y marks a moment: turn it off to use Y here."),
        "Back + Start + Y marks a moment: turn it off to use Y here.",
        "C05182 retired"
    );
    assert_eq!(
        i18n::tr("{held} + Y marks a moment: turn it off to use Y here."),
        "{held} + Y oznacza chwilę: wyłącz ten skrót, aby użyć tutaj Y.",
        "C05182 successor"
    );
    // C05196: upstream PR #642 replaced the controller/overlay key.
    assert_eq!(
        i18n::tr("Game Bar may take the Guide button, so Back + Start stands in for it. The game also gets those buttons."),
        "Game Bar may take the Guide button, so Back + Start stands in for it. The game also gets those buttons.",
        "C05196 retired"
    );
    assert_eq!(i18n::tr("Game Bar and Steam may use Guide too: turn off \"Open Xbox Game Bar using this button on a controller\" in Windows Settings → Gaming, and \"Guide Button Focuses Steam\" in Steam."), "Game Bar i Steam również mogą używać przycisku Guide: wyłącz opcję „Open Xbox Game Bar using this button on a controller” w ustawieniach Windows → Granie oraz „Guide Button Focuses Steam” w Steam.", "C05196 successor");
    assert_eq!(
        i18n::tr("Guide + X saves the replay and Guide + Y marks a moment: turn one of them off to use its button here."),
        "Guide + X zapisuje powtórkę, a Guide + Y oznacza chwilę: wyłącz jeden z tych skrótów, aby użyć tutaj jego przycisku.",
        "C05197"
    );
    assert_eq!(
        i18n::tr("Guide + Y marks a moment: turn it off to use Y here."),
        "Guide + Y oznacza chwilę: wyłącz ten skrót, aby użyć tutaj Y.",
        "C05199"
    );
    assert_eq!(i18n::tr("Mark a moment in Notes"), "Oznacz chwilę w Notatkach", "C05214");
    assert_eq!(i18n::tr("At start and every 6 hours"), "Przy uruchomieniu i co 6 godz.", "C05316");
    assert_eq!(i18n::tr("Back up saves when a game closes"), "Twórz kopie zapasowe zapisów po zamknięciu gry", "C05321");
    assert_eq!(i18n::tr("Covers and backgrounds a source marks as suggestive or explicit. Off, they are never shown or downloaded and the next source gives the picture; pictures already saved stay."), "Dotyczy okładek i teł oznaczonych przez źródło jako zawierające treści o podtekście seksualnym lub jednoznacznie seksualne. Gdy opcja jest wyłączona, te obrazy nie są wyświetlane ani pobierane. Heronite korzysta wtedy z obrazu z kolejnego źródła. Wcześniej zapisane obrazy pozostają na dysku.", "C05414");
    assert_eq!(i18n::tr("Edge shading: {value}%"), "Cieniowanie krawędzi: {value}%", "C05452");
    assert_eq!(i18n::tr("Fading: {value}%"), "Rozjaśnianie: {value}%", "C05465");
    assert_eq!(i18n::tr("Grid while the window is narrower than the width below, Focus once it is wider. The Focus / Grid switch in the header still works until the window crosses it again."), "Poniżej podanej szerokości okna wyświetlana jest siatka, a powyżej niej widok szczegółowy. Przełącznik „Widok szczegółowy / Siatka” w nagłówku nadal pozwala ręcznie zmienić widok. Ten wybór obowiązuje do czasu ponownego przekroczenia progu.", "C05501");
    assert_eq!(
        i18n::tr("Logs of this app, the runners and your games."),
        "Dzienniki aplikacji, środowisk uruchomieniowych i gier.",
        "C05561"
    );
    assert_eq!(i18n::tr("Show sorting, install scope, favourites, grouping and presets in the Collection header when there is room. The arrow beside the View button also turns them on or off; every control stays in the View menu."), "Gdy w nagłówku kolekcji jest dość miejsca, pokaż opcje sortowania, filtrowania według stanu instalacji, ulubionych, grupowania i zestawów ustawień. Można je także wyświetlić lub ukryć strzałką obok przycisku „Widok”. Wszystkie te opcje pozostają dostępne w menu „Widok”.", "C05703");
    assert_eq!(
        i18n::tr("The Focus list and the grid's game panel grow when you drag their edge."),
        "Przeciągnij krawędź listy w widoku szczegółowym lub panelu gry w siatce, aby je poszerzyć.",
        "C05743"
    );
    assert_eq!(i18n::tr("Runs offline"), "Dostępne offline", "C06528");
    assert_eq!(
        i18n::tr("**{game}** makes you stop to capture {n} times an hour."),
        "**{game}**: średnio {n} zrzutów ekranu na godzinę gry.",
        "C06579"
    );
    assert_eq!(
        i18n::tr("**{pct}%** of your play time happens {range}, and {day} alone is **{time}**."),
        "**{pct}%** Twojego czasu gry przypada {range}. Czas gry w dniu tygodnia „{day}”: **{time}**.",
        "C06593"
    );
    assert_eq!(
        i18n::tr("**{pct}%** of your sessions end without a capture."),
        "W **{pct}%** Twoich sesji nie powstaje żaden zrzut ekranu.",
        "C06594"
    );
    assert_eq!(
        i18n::tr("All of it in **{month}**: {sessions} between **{from}** and **{to}**."),
        "Wszystkie sesje w jednym miesiącu (**{month}**): {sessions} między **{from}** a **{to}**.",
        "C06609"
    );
    assert_eq!(i18n::tr("Games played"), "Gry, w które grano", "C06672");
    assert_eq!(i18n::tr("Same as {name}"), "Prawie tyle samo co w okresie „{name}”", "C06787");
    assert_eq!(
        i18n::tr("See that empty stretch? That is your {days}-day break in {month}."),
        "Widzisz tę przerwę? To {days} dni bez gry. Miesiąc: {month}.",
        "C06793"
    );
    assert_eq!(
        i18n::tr("You play most **{day}**, usually in the **afternoon**."),
        "Najwięcej grasz **{day}**, zwykle **po południu**.",
        "C06881"
    );
    assert_eq!(
        i18n::tr("You play most **{day}**, usually in the **evening**."),
        "Najwięcej grasz **{day}**, zwykle **wieczorem**.",
        "C06882"
    );
    assert_eq!(i18n::tr("You play most **{day}**, usually in the **morning**."), "Najwięcej grasz **{day}**, zwykle **rano**.", "C06883");
    assert_eq!(i18n::tr("You play most **{day}**, usually in the **night**."), "Najwięcej grasz **{day}**, zwykle **w nocy**.", "C06884");
    assert_eq!(
        i18n::tr("You played **{pct}% less** than {name}: {time}"),
        "Grano **o {pct}% krócej** niż w okresie „{name}”: {time}",
        "C06886"
    );
    assert_eq!(
        i18n::tr("You played **{pct}% more** than {name}: {time}"),
        "Grano **o {pct}% dłużej** niż w okresie „{name}”: {time}",
        "C06887"
    );
    assert_eq!(i18n::tr("at your pace, around {month} {year}"), "W Twoim tempie: {month} {year} (szacunkowo)", "C06911");
    assert_eq!(i18n::tr("games played"), "gry, w które grano", "C06937");
    assert_eq!(i18n::tr("most on **{day}**: {n}"), "dzień z największą liczbą zrzutów: **{day}** ({n})", "C06949");
    assert_eq!(i18n::tr("{n} moment: 5 or more captures in a row"), "Serie co najmniej 5 zrzutów z rzędu: {n}", "C07051");
    assert_eq!(i18n::tr("{n} moments: 5 or more captures in a row"), "Serie co najmniej 5 zrzutów z rzędu: {n}", "C07052");
    assert_eq!(
        i18n::tr("{sessions} across **{months}**, from **{first}** to **{last}**."),
        "{sessions} w ciągu **{months}** (okres: **{first}**–**{last}**).",
        "C07080"
    );
    assert_eq!(i18n::tr("An update of Heronite is using {path}"), "Aktualizacja Heronite korzysta z tej ścieżki: {path}", "C07188");
    assert_eq!(i18n::tr("Google Drive signs in with rclone's Google app, shared by everyone using rclone, so uploads may have to wait. A Google app of your own has the limit to itself."), "Logowanie do Google Drive odbywa się przez aplikację Google używaną przez wszystkich użytkowników rclone, dlatego czasem trzeba zaczekać na wysłanie plików. Własna aplikacja Google ma odrębny limit.", "C07455");
    assert_eq!(i18n::tr("The sync folder is read-only. If it is on a Windows drive, turn off Fast Startup in Windows and shut Windows down fully."), "Folder synchronizacji jest tylko do odczytu. Jeśli znajduje się na dysku używanym przez Windows, wyłącz w ustawieniach Windows opcję „Włącz szybkie uruchamianie”, a następnie całkowicie zamknij system.", "C07520");
    assert_eq!(i18n::tr("Bring in the games that are not installed"), "Dodawaj też niezainstalowane gry", "C07582");
    assert_eq!(
        i18n::tr("Category, series, developer, publisher, genre, theme, feature, platform"),
        "Kategoria, seria, twórca gry, wydawca, gatunek, tematyka, funkcja, platforma",
        "C07585"
    );
    assert_eq!(i18n::tr("Show games that run offline only"), "Pokaż tylko gry dostępne offline", "C07702");
    assert_eq!(i18n::tr("Stop showing games that run offline only"), "Wyłącz filtr gier dostępnych offline", "C07722");
    assert_eq!(
        i18n::tr("The game to merge into is no longer in your Collection. Look again in Settings → Other launchers."),
        "Gry, do której miały zostać dołączone dane, nie ma już w kolekcji. Sprawdź ponownie w sekcji Ustawienia → Inne launchery.",
        "C07730"
    );
    assert_eq!(
        i18n::tr("Where your captures live, the in-game shortcut and the preview cache of the gallery."),
        "Miejsce przechowywania zrzutów ekranu, skrót działający w grze i pamięć podręczna podglądów galerii.",
        "C07757"
    );
    assert_eq!(i18n::tr("{n} h ago"), "{n} godz. temu", "C07790");
    assert_eq!(i18n::tr("Focus view"), "Widok szczegółowy", "C07834");
    assert_eq!(
        i18n::tr("This shortcut does not start a program. Choose the program it opens instead."),
        "Nie można uruchomić programu przez ten skrót. Wskaż bezpośrednio plik wykonywalny programu, który skrót ma otwierać.",
        "C07968"
    );
    assert_eq!(
        i18n::tr("No presets. Save one from the current filters."),
        "Brak zestawów ustawień. Zapisz bieżące filtry jako nowy zestaw.",
        "C00692"
    );
    assert_eq!(i18n::tr("Same developer"), "Ten sam twórca gry", "C00789");
    assert_eq!(i18n::tr("Start a search by typing"), "Wpisz tekst, aby wyszukać", "C00828");
    assert_eq!(i18n::tr("Unknown developer"), "Nieznany twórca gry", "C00883");
    assert_eq!(i18n::tr("Image search timed out"), "Przekroczono limit czasu wyszukiwania grafik", "C01937");
    assert_eq!(i18n::tr("Captures per session"), "Zrzuty ekranu na sesję", "C06638");
    assert_eq!(i18n::tr("Latest captures"), "Najnowsze zrzuty ekranu", "C06688");
    assert_eq!(
        i18n::tr("You play most at **{h}h** and capture most at **{c}h**."),
        "Najwięcej grasz o godz. **{h}**, a najwięcej zrzutów ekranu robisz o godz. **{c}**.",
        "C06885"
    );
    assert_eq!(i18n::tr("captures"), "zrzuty ekranu", "C06920");
    assert_eq!(i18n::tr("captures per hour played"), "zrzuty ekranu na godzinę gry", "C06921");
    assert_eq!(i18n::tr("Automatic never sends during a game. Installed games, Wine prefixes, game settings and store sign-ins always stay on each PC."), "Automatyczna synchronizacja nigdy nie wysyła danych podczas gry. Zainstalowane gry, prefiksy Wine, ustawienia gier i sesje logowania do sklepów zawsze pozostają na danym komputerze.", "C07417");
    assert_eq!(
        i18n::plural_key(&0_usize, "Added {n} game you hid in Steam, hidden here too", "Added {n} games you hid in Steam, hidden here too"),
        "Dodano {n} gier z Twojej listy ukrytych w Steam. Tutaj też pozostają ukryte"
    );
    assert_eq!(
        i18n::plural_key(&1_usize, "Added {n} game you hid in Steam, hidden here too", "Added {n} games you hid in Steam, hidden here too"),
        "Dodano {n} grę z Twojej listy ukrytych w Steam. Tutaj też pozostaje ukryta"
    );
    assert_eq!(
        i18n::plural_key(&2_usize, "Added {n} game you hid in Steam, hidden here too", "Added {n} games you hid in Steam, hidden here too"),
        "Dodano {n} gry z Twojej listy ukrytych w Steam. Tutaj też pozostają ukryte"
    );
    assert_eq!(
        i18n::plural_key(&5_usize, "Added {n} game you hid in Steam, hidden here too", "Added {n} games you hid in Steam, hidden here too"),
        "Dodano {n} gier z Twojej listy ukrytych w Steam. Tutaj też pozostają ukryte"
    );
    assert_eq!(
        i18n::plural_key(
            &12_usize,
            "Added {n} game you hid in Steam, hidden here too",
            "Added {n} games you hid in Steam, hidden here too"
        ),
        "Dodano {n} gier z Twojej listy ukrytych w Steam. Tutaj też pozostają ukryte"
    );
    assert_eq!(
        i18n::plural_key(
            &22_usize,
            "Added {n} game you hid in Steam, hidden here too",
            "Added {n} games you hid in Steam, hidden here too"
        ),
        "Dodano {n} gry z Twojej listy ukrytych w Steam. Tutaj też pozostają ukryte"
    );
    assert_eq!(
        i18n::plural_key(&1.5_f64, "Added {n} game you hid in Steam, hidden here too", "Added {n} games you hid in Steam, hidden here too"),
        "Dodano jako ukryte. Liczba gier z listy ukrytych w Steam: {n}"
    );
    assert_eq!(
        i18n::plural_key(
            &0_usize,
            "Another game uses the ReShade in this folder; removing it here keeps its files.",
            "{n} other games use the ReShade in this folder; removing it here keeps their files."
        ),
        "Z ReShade w tym folderze korzysta {n} innych gier; usunięcie go dla tej gry nie usunie wspólnych plików."
    );
    assert_eq!(
        i18n::plural_key(
            &1_usize,
            "Another game uses the ReShade in this folder; removing it here keeps its files.",
            "{n} other games use the ReShade in this folder; removing it here keeps their files."
        ),
        "Inna gra korzysta z ReShade w tym folderze; usunięcie go dla tej gry nie usunie wspólnych plików."
    );
    assert_eq!(
        i18n::plural_key(
            &2_usize,
            "Another game uses the ReShade in this folder; removing it here keeps its files.",
            "{n} other games use the ReShade in this folder; removing it here keeps their files."
        ),
        "Z ReShade w tym folderze korzystają {n} inne gry; usunięcie go dla tej gry nie usunie wspólnych plików."
    );
    assert_eq!(
        i18n::plural_key(
            &5_usize,
            "Another game uses the ReShade in this folder; removing it here keeps its files.",
            "{n} other games use the ReShade in this folder; removing it here keeps their files."
        ),
        "Z ReShade w tym folderze korzysta {n} innych gier; usunięcie go dla tej gry nie usunie wspólnych plików."
    );
    assert_eq!(
        i18n::plural_key(
            &12_usize,
            "Another game uses the ReShade in this folder; removing it here keeps its files.",
            "{n} other games use the ReShade in this folder; removing it here keeps their files."
        ),
        "Z ReShade w tym folderze korzysta {n} innych gier; usunięcie go dla tej gry nie usunie wspólnych plików."
    );
    assert_eq!(
        i18n::plural_key(
            &22_usize,
            "Another game uses the ReShade in this folder; removing it here keeps its files.",
            "{n} other games use the ReShade in this folder; removing it here keeps their files."
        ),
        "Z ReShade w tym folderze korzystają {n} inne gry; usunięcie go dla tej gry nie usunie wspólnych plików."
    );
    assert_eq!(
        i18n::plural_key(
            &1.5_f64,
            "Another game uses the ReShade in this folder; removing it here keeps its files.",
            "{n} other games use the ReShade in this folder; removing it here keeps their files."
        ),
        "Z ReShade w tym folderze korzysta {n} innej gry; usunięcie go dla tej gry nie usunie wspólnych plików."
    );
    assert_eq!(
        i18n::plural_key(&0_usize, "Loses files to {n} mod", "Loses files to {n} mods"),
        "Konflikty plików: pierwszeństwo ma {n} innych modów"
    );
    assert_eq!(
        i18n::plural_key(&1_usize, "Loses files to {n} mod", "Loses files to {n} mods"),
        "Konflikty plików: pierwszeństwo ma {n} inny mod"
    );
    assert_eq!(
        i18n::plural_key(&2_usize, "Loses files to {n} mod", "Loses files to {n} mods"),
        "Konflikty plików: pierwszeństwo mają {n} inne mody"
    );
    assert_eq!(
        i18n::plural_key(&5_usize, "Loses files to {n} mod", "Loses files to {n} mods"),
        "Konflikty plików: pierwszeństwo ma {n} innych modów"
    );
    assert_eq!(
        i18n::plural_key(&12_usize, "Loses files to {n} mod", "Loses files to {n} mods"),
        "Konflikty plików: pierwszeństwo ma {n} innych modów"
    );
    assert_eq!(
        i18n::plural_key(&22_usize, "Loses files to {n} mod", "Loses files to {n} mods"),
        "Konflikty plików: pierwszeństwo mają {n} inne mody"
    );
    assert_eq!(
        i18n::plural_key(&1.5_f64, "Loses files to {n} mod", "Loses files to {n} mods"),
        "Konflikty plików: pierwszeństwo innych modów (liczba: {n})"
    );
    assert_eq!(
        i18n::plural_key(&0_usize, "Put it in the queue.", "Put them all in the queue, one after the other."),
        "Dodaj je wszystkie do kolejki, jedną po drugiej."
    );
    assert_eq!(
        i18n::plural_key(&1_usize, "Put it in the queue.", "Put them all in the queue, one after the other."),
        "Dodaj ją do kolejki."
    );
    assert_eq!(
        i18n::plural_key(&2_usize, "Put it in the queue.", "Put them all in the queue, one after the other."),
        "Dodaj je wszystkie do kolejki, jedną po drugiej."
    );
    assert_eq!(
        i18n::plural_key(&5_usize, "Put it in the queue.", "Put them all in the queue, one after the other."),
        "Dodaj je wszystkie do kolejki, jedną po drugiej."
    );
    assert_eq!(
        i18n::plural_key(&12_usize, "Put it in the queue.", "Put them all in the queue, one after the other."),
        "Dodaj je wszystkie do kolejki, jedną po drugiej."
    );
    assert_eq!(
        i18n::plural_key(&22_usize, "Put it in the queue.", "Put them all in the queue, one after the other."),
        "Dodaj je wszystkie do kolejki, jedną po drugiej."
    );
    assert_eq!(
        i18n::plural_key(&1.5_f64, "Put it in the queue.", "Put them all in the queue, one after the other."),
        "Dodaj je wszystkie do kolejki, jedną po drugiej."
    );
    assert_eq!(
        i18n::plural_key(
            &0_usize,
            "Remove {n} game from Collection? This does not uninstall it. Playtime, status, and Collection images for it are deleted.",
            "Remove {n} games from Collection? This does not uninstall them. Playtime, status, and Collection images for them are deleted."
        ),
        "Usunąć {n} gier z kolekcji? Gry nie zostaną odinstalowane. Ich czas gry, statusy i obrazy w kolekcji zostaną usunięte."
    );
    assert_eq!(
        i18n::plural_key(
            &1_usize,
            "Remove {n} game from Collection? This does not uninstall it. Playtime, status, and Collection images for it are deleted.",
            "Remove {n} games from Collection? This does not uninstall them. Playtime, status, and Collection images for them are deleted."
        ),
        "Usunąć {n} grę z kolekcji? Gra nie zostanie odinstalowana. Jej czas gry, status i obrazy w kolekcji zostaną usunięte."
    );
    assert_eq!(
        i18n::plural_key(
            &2_usize,
            "Remove {n} game from Collection? This does not uninstall it. Playtime, status, and Collection images for it are deleted.",
            "Remove {n} games from Collection? This does not uninstall them. Playtime, status, and Collection images for them are deleted."
        ),
        "Usunąć {n} gry z kolekcji? Gry nie zostaną odinstalowane. Ich czas gry, statusy i obrazy w kolekcji zostaną usunięte."
    );
    assert_eq!(
        i18n::plural_key(
            &5_usize,
            "Remove {n} game from Collection? This does not uninstall it. Playtime, status, and Collection images for it are deleted.",
            "Remove {n} games from Collection? This does not uninstall them. Playtime, status, and Collection images for them are deleted."
        ),
        "Usunąć {n} gier z kolekcji? Gry nie zostaną odinstalowane. Ich czas gry, statusy i obrazy w kolekcji zostaną usunięte."
    );
    assert_eq!(
        i18n::plural_key(
            &12_usize,
            "Remove {n} game from Collection? This does not uninstall it. Playtime, status, and Collection images for it are deleted.",
            "Remove {n} games from Collection? This does not uninstall them. Playtime, status, and Collection images for them are deleted."
        ),
        "Usunąć {n} gier z kolekcji? Gry nie zostaną odinstalowane. Ich czas gry, statusy i obrazy w kolekcji zostaną usunięte."
    );
    assert_eq!(
        i18n::plural_key(
            &22_usize,
            "Remove {n} game from Collection? This does not uninstall it. Playtime, status, and Collection images for it are deleted.",
            "Remove {n} games from Collection? This does not uninstall them. Playtime, status, and Collection images for them are deleted."
        ),
        "Usunąć {n} gry z kolekcji? Gry nie zostaną odinstalowane. Ich czas gry, statusy i obrazy w kolekcji zostaną usunięte."
    );
    assert_eq!(i18n::plural_key(&1.5_f64, "Remove {n} game from Collection? This does not uninstall it. Playtime, status, and Collection images for it are deleted.", "Remove {n} games from Collection? This does not uninstall them. Playtime, status, and Collection images for them are deleted."), "Usunąć gry z kolekcji (liczba gier: {n})? Gry nie zostaną odinstalowane. Ich czas gry, statusy i obrazy w kolekcji zostaną usunięte.");
    assert_eq!(i18n::plural_key(&0_usize, "Update {n} game", "Update {n} games"), "Zaktualizuj metadane {n} gier");
    assert_eq!(i18n::plural_key(&1_usize, "Update {n} game", "Update {n} games"), "Zaktualizuj metadane {n} gry");
    assert_eq!(i18n::plural_key(&2_usize, "Update {n} game", "Update {n} games"), "Zaktualizuj metadane {n} gier");
    assert_eq!(i18n::plural_key(&5_usize, "Update {n} game", "Update {n} games"), "Zaktualizuj metadane {n} gier");
    assert_eq!(i18n::plural_key(&12_usize, "Update {n} game", "Update {n} games"), "Zaktualizuj metadane {n} gier");
    assert_eq!(i18n::plural_key(&22_usize, "Update {n} game", "Update {n} games"), "Zaktualizuj metadane {n} gier");
    assert_eq!(i18n::plural_key(&1.5_f64, "Update {n} game", "Update {n} games"), "Zaktualizuj metadane {n} gry");
    assert_eq!(i18n::plural_key(&0_usize, "Updated {n} game", "Updated {n} games"), "Zaktualizowano metadane {n} gier");
    assert_eq!(i18n::plural_key(&1_usize, "Updated {n} game", "Updated {n} games"), "Zaktualizowano metadane {n} gry");
    assert_eq!(i18n::plural_key(&2_usize, "Updated {n} game", "Updated {n} games"), "Zaktualizowano metadane {n} gier");
    assert_eq!(i18n::plural_key(&5_usize, "Updated {n} game", "Updated {n} games"), "Zaktualizowano metadane {n} gier");
    assert_eq!(i18n::plural_key(&12_usize, "Updated {n} game", "Updated {n} games"), "Zaktualizowano metadane {n} gier");
    assert_eq!(i18n::plural_key(&22_usize, "Updated {n} game", "Updated {n} games"), "Zaktualizowano metadane {n} gier");
    assert_eq!(i18n::plural_key(&1.5_f64, "Updated {n} game", "Updated {n} games"), "Zaktualizowano metadane {n} gry");
    assert_eq!(
        i18n::plural_key(&0_usize, "Updated {updated} of {n} game", "Updated {updated} of {n} games"),
        "Gry z zaktualizowanymi metadanymi: {updated} z {n}"
    );
    assert_eq!(
        i18n::plural_key(&1_usize, "Updated {updated} of {n} game", "Updated {updated} of {n} games"),
        "Gry z zaktualizowanymi metadanymi: {updated} z {n}"
    );
    assert_eq!(
        i18n::plural_key(&2_usize, "Updated {updated} of {n} game", "Updated {updated} of {n} games"),
        "Gry z zaktualizowanymi metadanymi: {updated} z {n}"
    );
    assert_eq!(
        i18n::plural_key(&5_usize, "Updated {updated} of {n} game", "Updated {updated} of {n} games"),
        "Gry z zaktualizowanymi metadanymi: {updated} z {n}"
    );
    assert_eq!(
        i18n::plural_key(&12_usize, "Updated {updated} of {n} game", "Updated {updated} of {n} games"),
        "Gry z zaktualizowanymi metadanymi: {updated} z {n}"
    );
    assert_eq!(
        i18n::plural_key(&22_usize, "Updated {updated} of {n} game", "Updated {updated} of {n} games"),
        "Gry z zaktualizowanymi metadanymi: {updated} z {n}"
    );
    assert_eq!(
        i18n::plural_key(&1.5_f64, "Updated {updated} of {n} game", "Updated {updated} of {n} games"),
        "Gry z zaktualizowanymi metadanymi: {updated} z {n}"
    );
    assert_eq!(i18n::plural_key(&0_usize, "Updating {n} game", "Updating {n} games"), "Aktualizowanie metadanych {n} gier");
    assert_eq!(i18n::plural_key(&1_usize, "Updating {n} game", "Updating {n} games"), "Aktualizowanie metadanych {n} gry");
    assert_eq!(i18n::plural_key(&2_usize, "Updating {n} game", "Updating {n} games"), "Aktualizowanie metadanych {n} gier");
    assert_eq!(i18n::plural_key(&5_usize, "Updating {n} game", "Updating {n} games"), "Aktualizowanie metadanych {n} gier");
    assert_eq!(i18n::plural_key(&12_usize, "Updating {n} game", "Updating {n} games"), "Aktualizowanie metadanych {n} gier");
    assert_eq!(i18n::plural_key(&22_usize, "Updating {n} game", "Updating {n} games"), "Aktualizowanie metadanych {n} gier");
    assert_eq!(i18n::plural_key(&1.5_f64, "Updating {n} game", "Updating {n} games"), "Aktualizowanie metadanych {n} gry");
    assert_eq!(
        i18n::plural_key(&0_usize, "Wins files from {n} mod", "Wins files from {n} mods"),
        "Konflikty plików: ten mod ma pierwszeństwo przed {n} innymi modami"
    );
    assert_eq!(
        i18n::plural_key(&1_usize, "Wins files from {n} mod", "Wins files from {n} mods"),
        "Konflikty plików: ten mod ma pierwszeństwo przed {n} innym modem"
    );
    assert_eq!(
        i18n::plural_key(&2_usize, "Wins files from {n} mod", "Wins files from {n} mods"),
        "Konflikty plików: ten mod ma pierwszeństwo przed {n} innymi modami"
    );
    assert_eq!(
        i18n::plural_key(&5_usize, "Wins files from {n} mod", "Wins files from {n} mods"),
        "Konflikty plików: ten mod ma pierwszeństwo przed {n} innymi modami"
    );
    assert_eq!(
        i18n::plural_key(&12_usize, "Wins files from {n} mod", "Wins files from {n} mods"),
        "Konflikty plików: ten mod ma pierwszeństwo przed {n} innymi modami"
    );
    assert_eq!(
        i18n::plural_key(&22_usize, "Wins files from {n} mod", "Wins files from {n} mods"),
        "Konflikty plików: ten mod ma pierwszeństwo przed {n} innymi modami"
    );
    assert_eq!(
        i18n::plural_key(&1.5_f64, "Wins files from {n} mod", "Wins files from {n} mods"),
        "Konflikty plików: ten mod ma pierwszeństwo (liczba innych modów: {n})"
    );
    assert_eq!(
        i18n::plural_key(&0_usize, "{name} added to {n} game", "{name} added to {n} games"),
        "Przypisano kategorię „{name}” do {n} gier"
    );
    assert_eq!(
        i18n::plural_key(&1_usize, "{name} added to {n} game", "{name} added to {n} games"),
        "Przypisano kategorię „{name}” do {n} gry"
    );
    assert_eq!(
        i18n::plural_key(&2_usize, "{name} added to {n} game", "{name} added to {n} games"),
        "Przypisano kategorię „{name}” do {n} gier"
    );
    assert_eq!(
        i18n::plural_key(&5_usize, "{name} added to {n} game", "{name} added to {n} games"),
        "Przypisano kategorię „{name}” do {n} gier"
    );
    assert_eq!(
        i18n::plural_key(&12_usize, "{name} added to {n} game", "{name} added to {n} games"),
        "Przypisano kategorię „{name}” do {n} gier"
    );
    assert_eq!(
        i18n::plural_key(&22_usize, "{name} added to {n} game", "{name} added to {n} games"),
        "Przypisano kategorię „{name}” do {n} gier"
    );
    assert_eq!(
        i18n::plural_key(&1.5_f64, "{name} added to {n} game", "{name} added to {n} games"),
        "Przypisano kategorię „{name}”. Liczba gier: {n}"
    );
    assert_eq!(
        i18n::plural_key(&0_usize, "{name} removed from {n} game", "{name} removed from {n} games"),
        "Odpięto kategorię „{name}” od {n} gier"
    );
    assert_eq!(
        i18n::plural_key(&1_usize, "{name} removed from {n} game", "{name} removed from {n} games"),
        "Odpięto kategorię „{name}” od {n} gry"
    );
    assert_eq!(
        i18n::plural_key(&2_usize, "{name} removed from {n} game", "{name} removed from {n} games"),
        "Odpięto kategorię „{name}” od {n} gier"
    );
    assert_eq!(
        i18n::plural_key(&5_usize, "{name} removed from {n} game", "{name} removed from {n} games"),
        "Odpięto kategorię „{name}” od {n} gier"
    );
    assert_eq!(
        i18n::plural_key(&12_usize, "{name} removed from {n} game", "{name} removed from {n} games"),
        "Odpięto kategorię „{name}” od {n} gier"
    );
    assert_eq!(
        i18n::plural_key(&22_usize, "{name} removed from {n} game", "{name} removed from {n} games"),
        "Odpięto kategorię „{name}” od {n} gier"
    );
    assert_eq!(
        i18n::plural_key(&1.5_f64, "{name} removed from {n} game", "{name} removed from {n} games"),
        "Odpięto kategorię „{name}”. Liczba gier: {n}"
    );
    assert_eq!(
        i18n::plural_key(&0_usize, "{n} moment: 5 or more captures in a row", "{n} moments: 5 or more captures in a row"),
        "{n} chwil: co najmniej 5 zrzutów z rzędu"
    );
    assert_eq!(
        i18n::plural_key(&1_usize, "{n} moment: 5 or more captures in a row", "{n} moments: 5 or more captures in a row"),
        "{n} chwila: co najmniej 5 zrzutów z rzędu"
    );
    assert_eq!(
        i18n::plural_key(&2_usize, "{n} moment: 5 or more captures in a row", "{n} moments: 5 or more captures in a row"),
        "{n} chwile: co najmniej 5 zrzutów z rzędu"
    );
    assert_eq!(
        i18n::plural_key(&5_usize, "{n} moment: 5 or more captures in a row", "{n} moments: 5 or more captures in a row"),
        "{n} chwil: co najmniej 5 zrzutów z rzędu"
    );
    assert_eq!(
        i18n::plural_key(&12_usize, "{n} moment: 5 or more captures in a row", "{n} moments: 5 or more captures in a row"),
        "{n} chwil: co najmniej 5 zrzutów z rzędu"
    );
    assert_eq!(
        i18n::plural_key(&22_usize, "{n} moment: 5 or more captures in a row", "{n} moments: 5 or more captures in a row"),
        "{n} chwile: co najmniej 5 zrzutów z rzędu"
    );
    assert_eq!(
        i18n::plural_key(&1.5_f64, "{n} moment: 5 or more captures in a row", "{n} moments: 5 or more captures in a row"),
        "{n} chwili: co najmniej 5 zrzutów z rzędu"
    );
    assert_eq!(i18n::plural_key(&0_usize, "{n} picture", "{n} pictures"), "{n} grafik");
    assert_eq!(i18n::plural_key(&1_usize, "{n} picture", "{n} pictures"), "{n} grafika");
    assert_eq!(i18n::plural_key(&2_usize, "{n} picture", "{n} pictures"), "{n} grafiki");
    assert_eq!(i18n::plural_key(&5_usize, "{n} picture", "{n} pictures"), "{n} grafik");
    assert_eq!(i18n::plural_key(&12_usize, "{n} picture", "{n} pictures"), "{n} grafik");
    assert_eq!(i18n::plural_key(&22_usize, "{n} picture", "{n} pictures"), "{n} grafiki");
    assert_eq!(i18n::plural_key(&1.5_f64, "{n} picture", "{n} pictures"), "{n} grafiki");
    let lipiec = i18n::date_month_name(7);
    assert_eq!(tr!("{weekday}, {month} {d}", weekday = i18n::weekday_name(0), month = lipiec, d = 6), "Poniedziałek, 6 lipca");
    assert_eq!(
        tr!("{weekday}, {month} {d}, {year}", weekday = i18n::weekday_name(5), month = lipiec, d = 5, year = 2025),
        "Sobota, 5 lipca 2025"
    );
    assert_eq!(tr!("Type"), "Wpisz");
    assert_eq!(i18n::tr_ctx("controller|View", "View"), "View");
    assert_eq!(i18n::tr_ctx("recording quality|Light", "Light"), "Niska");
    assert_eq!(i18n::tr_ctx("account plan|Free", "Free"), "Bezpłatny");
}
