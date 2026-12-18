// Writes the Playnite 10 golden library of `crates/import/tests/playnite_migration.rs`
// with the REAL LiteDB 4.1.4 engine (the version Playnite 10 ships), mapped the way
// Playnite maps its collections (`GameDatabase.GetCollectionMapper` and each
// collection's `MapLiteDbEntities`). The models mirror `Playnite.SDK.Models` (same
// member names and types): LiteDB 4 writes every public readable property, so the
// get-only ones Playnite does not `Ignore()` (`CompletionStatus`, `Source`,
// `RecentActivity`, `RecentActivitySegment`, `InstallSizeGroup`) are written too,
// as Playnite writes them.
//
// Everything is deterministic: ids come from a seeded `Random`, every date is
// fixed, and it must run with `TZ=UTC` (see README.md). Usage:
//
//     dotnet Generator.dll <output dir>
//
// It writes the whole fixture (library, crash files, Game Activity files,
// settings and `expected.json`, what LiteDB itself reads back) and checks the
// crash files with LiteDB.
using LiteDB;
using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;

// ---------------------------------------------------------------- Playnite.SDK.Models

public enum GameActionType { File = 0, URL = 1, Emulator = 2, Script = 3 }
public enum TrackingMode { Default = 0, Process = 1, Directory = 2, OriginalProcess = 3, ProcessName = 4 }
public enum PastTimeSegment { Today, Yesterday, PastWeek, PastMonth, PastYear, MoreThenYear, Never }
public enum InstallSizeGroup { None, S0_0MB_100MB, S1_100MB_1GB, S2_1GB_5GB, S3_5GB_10GB, S4_10GB_20GB, S5_20GB_40GB, S6_40GB_100GB, S7_100GBPlus }

public struct ReleaseDate
{
    public int Year { get; set; }
    public int? Month { get; set; }
    public int? Day { get; set; }
    public ReleaseDate(int year, int? month = null, int? day = null) { Year = year; Month = month; Day = day; }
    // Playnite's `ReleaseDate.Serialize`: no zero padding.
    public string Serialize() => Day != null ? $"{Year}-{Month}-{Day}" : Month != null ? $"{Year}-{Month}" : Year.ToString();
    public static ReleaseDate Deserialize(string s)
    {
        var p = s.Split('-').Select(int.Parse).ToArray();
        return new ReleaseDate(p[0], p.Length > 1 ? p[1] : (int?)null, p.Length > 2 ? p[2] : (int?)null);
    }
}

public class DatabaseObject
{
    public Guid Id { get; set; }
    public string Name { get; set; }
}
public class Genre : DatabaseObject { }
public class Company : DatabaseObject { }
public class Tag : DatabaseObject { }
public class GameFeature : DatabaseObject { }
public class Category : DatabaseObject { }
public class Series : DatabaseObject { }
public class AgeRating : DatabaseObject { }
public class GameSource : DatabaseObject { }
public class CompletionStatus : DatabaseObject { }
public class Platform : DatabaseObject
{
    public string SpecificationId { get; set; }
    public string Icon { get; set; }
    public string Cover { get; set; }
    public string Background { get; set; }
}
public class Region : DatabaseObject { public string SpecificationId { get; set; } }

// Playnite.Database.CompletionStatusSettings
public class CompletionStatusSettings
{
    [BsonId(false)]
    public int Id { get; set; } = 0;
    public Guid DefaultStatus { get; set; }
    public Guid PlayedStatus { get; set; }
}

public abstract class EmulatorProfile
{
    public string Id { get; set; }
    public string Name { get; set; }
    public string PreScript { get; set; }
    public string PostScript { get; set; }
    public string ExitScript { get; set; }
}
public class BuiltInEmulatorProfile : EmulatorProfile
{
    public string BuiltInProfileName { get; set; }
    public bool OverrideDefaultArgs { get; set; }
    public string CustomArguments { get; set; }
}
public class CustomEmulatorProfile : EmulatorProfile
{
    public string StartupScript { get; set; }
    public List<Guid> Platforms { get; set; }
    public List<string> ImageExtensions { get; set; }
    public string Executable { get; set; }
    public string Arguments { get; set; }
    public string WorkingDirectory { get; set; }
    public TrackingMode TrackingMode { get; set; }
    public string TrackingPath { get; set; }
}
public class Emulator : DatabaseObject
{
    public string BuiltInConfigId { get; set; }
    public string InstallDir { get; set; }
    public ObservableCollection<BuiltInEmulatorProfile> BuiltinProfiles { get; set; }
    public ObservableCollection<CustomEmulatorProfile> CustomProfiles { get; set; }
}

public class GameAction
{
    public GameActionType Type { get; set; }
    public string Arguments { get; set; }
    public string AdditionalArguments { get; set; }
    public bool OverrideDefaultArgs { get; set; }
    public string Path { get; set; }
    public string WorkingDir { get; set; }
    public string Name { get; set; }
    public bool IsPlayAction { get; set; }
    public Guid EmulatorId { get; set; }
    public string EmulatorProfileId { get; set; }
    public TrackingMode TrackingMode { get; set; }
    public string TrackingPath { get; set; }
    public string Script { get; set; }
    public int InitialTrackingDelay { get; set; }
    public int TrackingFrequency { get; set; } = 2000;
}
public class GameRom { public string Name { get; set; } public string Path { get; set; } }
public class Link { public string Name { get; set; } public string Url { get; set; } public Link() { } public Link(string n, string u) { Name = n; Url = u; } }

public class Game : DatabaseObject
{
    // `DatabaseReference` of Playnite: what the get-only members below look up.
    public static Dictionary<Guid, CompletionStatus> StatusLookup = new Dictionary<Guid, CompletionStatus>();
    public static Dictionary<Guid, GameSource> SourceLookup = new Dictionary<Guid, GameSource>();

    public string BackgroundImage { get; set; }
    public string Description { get; set; }
    public string Notes { get; set; }
    public List<Guid> GenreIds { get; set; }
    public bool EnableSystemHdr { get; set; }
    public bool Hidden { get; set; }
    public bool Favorite { get; set; }
    public string Icon { get; set; }
    public string CoverImage { get; set; }
    public string InstallDirectory { get; set; }
    public DateTime? LastActivity { get; set; }
    public string SortingName { get; set; }
    public string GameId { get; set; }
    public Guid PluginId { get; set; }
    public bool IncludeLibraryPluginAction { get; set; } = true;
    public ObservableCollection<GameAction> GameActions { get; set; }
    public List<Guid> PlatformIds { get; set; }
    public List<Guid> PublisherIds { get; set; }
    public List<Guid> DeveloperIds { get; set; }
    public ReleaseDate? ReleaseDate { get; set; }
    public List<Guid> CategoryIds { get; set; }
    public List<Guid> TagIds { get; set; }
    public List<Guid> FeatureIds { get; set; }
    public ObservableCollection<Link> Links { get; set; }
    public ObservableCollection<GameRom> Roms { get; set; }
    public bool IsInstalling { get; set; }
    public bool IsUninstalling { get; set; }
    public bool IsLaunching { get; set; }
    public bool IsRunning { get; set; }
    public bool IsInstalled { get; set; }
    public bool OverrideInstallState { get; set; }
    public ulong Playtime { get; set; }
    public DateTime? Added { get; set; }
    public DateTime? Modified { get; set; }
    public ulong PlayCount { get; set; }
    public ulong? InstallSize { get; set; }
    public DateTime? LastSizeScanDate { get; set; }
    public List<Guid> SeriesIds { get; set; }
    public string Version { get; set; }
    public List<Guid> AgeRatingIds { get; set; }
    public List<Guid> RegionIds { get; set; }
    public Guid SourceId { get; set; }
    public Guid CompletionStatusId { get; set; }
    public int? UserScore { get; set; }
    public int? CriticScore { get; set; }
    public int? CommunityScore { get; set; }
    public string PreScript { get; set; }
    public string PostScript { get; set; }
    public string GameStartedScript { get; set; }
    public bool UseGlobalPostScript { get; set; } = true;
    public bool UseGlobalPreScript { get; set; } = true;
    public bool UseGlobalGameStartedScript { get; set; } = true;
    public string Manual { get; set; }
    // [DontSerialize] in Playnite, which LiteDB does not know: written unless ignored.
    public GameSource Source => SourceLookup.TryGetValue(SourceId, out var s) ? s : null;
    public CompletionStatus CompletionStatus => StatusLookup.TryGetValue(CompletionStatusId, out var s) ? s : null;
    public DateTime? RecentActivity => LastActivity ?? Added;
    public PastTimeSegment RecentActivitySegment => LastActivity == null ? PastTimeSegment.Never : PastTimeSegment.MoreThenYear;
    public InstallSizeGroup InstallSizeGroup => InstallSize == null ? InstallSizeGroup.None : InstallSize < 100_000_000 ? InstallSizeGroup.S0_0MB_100MB : InstallSize < 1_000_000_000 ? InstallSizeGroup.S1_100MB_1GB : InstallSize > 100_000_000_000 ? InstallSizeGroup.S7_100GBPlus : InstallSizeGroup.S6_40GB_100GB;
}

// ---------------------------------------------------------------- the generator

static class Gen
{
    static readonly Random Rng = new Random(20261214);
    static readonly DateTime Epoch = new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Utc);
    static readonly DateTime Modified = Utc(2026, 12, 1, 12, 0, 0);

    static readonly Guid NoPlugin = Guid.Empty;
    static readonly Guid Steam = Guid.Parse("cb91dfc9-b977-43bf-8e70-55f46e410fab");
    static readonly Guid Epic = Guid.Parse("00000002-dbd1-46c6-b5d0-b1ba559d10e4");
    static readonly Guid Gog = Guid.Parse("aebe8b7c-6dc3-4a66-af31-e7375c6b5e9e");
    static readonly Guid Amazon = Guid.Parse("402674cd-4af6-4886-b6ec-0e695bfa0688");
    static readonly Guid Xbox = Guid.Parse("7e4fbb5e-2ae3-48d4-8ba0-6b30e7a4e287");
    static readonly Guid BattleNet = Guid.Parse("e3c26a3d-d695-4cb7-a769-5ff7612c7edd");
    static readonly Guid Ea = Guid.Parse("85dd7072-2f20-4e76-a007-41035e390724");
    static readonly Guid Ubisoft = Guid.Parse("c2f038e5-8b92-4877-91f1-da9094155fc5");
    static readonly Guid Itch = Guid.Parse("00000001-ebb2-4eec-abcb-7c89937a42bb");
    static readonly Guid Humble = Guid.Parse("96e8c4bc-ec5c-4c8b-87e7-18ee5a690626");
    static readonly Guid Psn = Guid.Parse("e4ac81cb-1b1a-4ec9-8639-9a9633989a71");

    static DateTime Utc(int y, int mo, int d, int h = 0, int mi = 0, int s = 0) => new DateTime(y, mo, d, h, mi, s, DateTimeKind.Utc);

    static Guid NewId()
    {
        var b = new byte[16];
        Rng.NextBytes(b);
        b[7] = (byte)((b[7] & 0x0F) | 0x40);
        b[8] = (byte)((b[8] & 0x3F) | 0x80);
        return new Guid(b);
    }

    static BsonMapper Mapper()
    {
        // GameDatabase.GetCollectionMapper
        var m = new BsonMapper { SerializeNullValues = false, TrimWhitespace = false, EmptyStringToNull = true, IncludeFields = false, IncludeNonPublic = false };
        // GamesCollection.MapLiteDbEntities
        m.RegisterType<ReleaseDate>(d => d.Serialize(), b => ReleaseDate.Deserialize(b.AsString));
        m.Entity<Game>().Id(a => a.Id, false);
        // EmulatorsCollection.MapLiteDbEntities (its Ignore()s are of members not modelled here)
        m.Entity<Emulator>().Id(a => a.Id, false);
        m.Entity<Genre>().Id(a => a.Id, false);
        m.Entity<Company>().Id(a => a.Id, false);
        m.Entity<Tag>().Id(a => a.Id, false);
        m.Entity<GameFeature>().Id(a => a.Id, false);
        m.Entity<Category>().Id(a => a.Id, false);
        m.Entity<Platform>().Id(a => a.Id, false);
        m.Entity<Series>().Id(a => a.Id, false);
        m.Entity<AgeRating>().Id(a => a.Id, false);
        m.Entity<Region>().Id(a => a.Id, false);
        m.Entity<GameSource>().Id(a => a.Id, false);
        m.Entity<CompletionStatus>().Id(a => a.Id, false);
        return m;
    }

    // ItemCollection: `Filename={dbPath};Mode=Exclusive;Cache Size=0`.
    static LiteDatabase Open(string path, BsonMapper m)
    {
        var db = new LiteDatabase($"Filename={path};Mode=Exclusive;Cache Size=0", m);
        // LiteDB draws each index node's skip-list levels from an unseeded
        // `Random` (IndexService._rand): seeded here, so the files come out the
        // same at every run. Nothing else changes.
        var indexer = typeof(LiteEngine).GetField("_indexer", BindingFlags.NonPublic | BindingFlags.Instance).GetValue(db.Engine);
        indexer.GetType().GetField("_rand", BindingFlags.NonPublic | BindingFlags.Instance).SetValue(indexer, new Random(1000 + opened++));
        return db;
    }

    static int opened;

    static Dictionary<string, Guid> Items<T>(string file, BsonMapper m, IEnumerable<string> names, Action<T> extra = null) where T : DatabaseObject, new()
    {
        var map = new Dictionary<string, Guid>();
        using (var db = Open(file, m))
        {
            var col = db.GetCollection<T>();
            foreach (var name in names)
            {
                var item = new T { Id = NewId(), Name = name };
                extra?.Invoke(item);
                col.Insert(item);
                map[name] = item.Id;
            }
        }
        return map;
    }

    static List<Guid> Ids(Dictionary<string, Guid> map, params string[] names) => names.Select(n => map[n]).ToList();

    // ------------------------------------------------------------ descriptions

    static string LongDescription()
    {
        var sb = new StringBuilder();
        sb.Append("<h2>Elden Saga: Chronicles of the Ashen Crown</h2>\n");
        sb.Append("<p>Rise, Tarnished &amp; wanderer of the <b>Lands Between</b>! The &quot;Ashen Crown&quot; awaits &#8212; don&#39;t let the realm&#8217;s last ember fade.</p>\n");
        sb.Append("<p>Uma aventura épica em português: explore o reino, ação e coração.<br>Segunda linha após quebra.</p>\n");
        sb.Append("<p>日本語の説明：灰の王冠を求める旅。</p>\n");
        sb.Append("<ul><li>Vast open world</li><li>Deep &amp; rewarding combat</li><li>Online co-op</li></ul>\n");
        var i = 0;
        while (sb.Length < 12_500)
        {
            i++;
            sb.Append($"<p>Chapter {i}: the knights of the {i}th gate keep their oath &amp; their silence. Lore entry {i} tells of ash, embers and the crown&#8217;s fall, of rivers that ran upward and of a moon that wept silver.</p>\n");
        }
        sb.Append("<p>The end &mdash; or a new beginning.</p>");
        return sb.ToString();
    }

    static string Html(string name, int paragraphs)
    {
        var sb = new StringBuilder();
        for (var i = 1; i <= paragraphs; i++)
        {
            sb.Append($"<p>{name}, part {i}: a story of wind &amp; rain, told in many words so the paragraph is long enough to matter for the page layout of the library file.</p>");
        }
        return sb.ToString();
    }

    // ------------------------------------------------------------ main

    static void Main(string[] args)
    {
        if (TimeZoneInfo.Local.BaseUtcOffset != TimeSpan.Zero) throw new Exception("run with TZ=UTC");
        var root = Path.GetFullPath(args[0]);
        // Only what it writes is replaced (the generator lives beside it).
        foreach (var d in new[] { "library", "crash", "ExtensionsData" })
            if (Directory.Exists(Path.Combine(root, d))) Directory.Delete(Path.Combine(root, d), true);
        foreach (var f in new[] { "config.json", "expected.json" }) File.Delete(Path.Combine(root, f));
        var library = Path.Combine(root, "library");
        Directory.CreateDirectory(library);
        var m = Mapper();

        // ---- named items, one file each (the GameDatabase's collections)
        var genres = Items<Genre>(Path.Combine(library, "genres.db"), m, new[] {
            "Action", "Adventure", "Role-playing (RPG)", "Strategy", "Puzzle", "Platform", "Shooter", "Simulator",
            "Racing", "Sport", "Fighting", "Horror", "Stealth", "Open World", "Survival", "Visual Novel" });
        var companies = Items<Company>(Path.Combine(library, "companies.db"), m, new[] {
            "Ashen Forge Studio", "Moonlit Works", "Northwind Publishing", "Pixelwave Games", "Retro Revival Ltd.",
            "Ünïcødé Spiele GmbH", "株式会社サクラゲームズ", "Skyforge Interactive", "Clockwork Collective", "Harbor Light Co." });
        var tags = Items<Tag>(Path.Combine(library, "tags.db"), m, new[] {
            "Atmospheric", "Story Rich", "Great Soundtrack", "Dark Fantasy", "Souls-like", "Difficult", "Exploration",
            "Character Customization", "Multiple Endings", "Lore-Rich", "Magic", "Medieval", "Third Person",
            "Co-op Campaign", "Masterpiece", "Never Tagged" });
        var features = Items<GameFeature>(Path.Combine(library, "features.db"), m, new[] {
            "Single Player", "Multiplayer", "Co-op", "Online Co-Op", "Controller Support", "Full Controller Support",
            "Achievements", "Cloud Saves", "HDR Available", "Steam Trading Cards", "Steam Workshop", "Split Screen",
            "PvP", "Leaderboards", "Family Sharing" });
        var categories = Items<Category>(Path.Combine(library, "categories.db"), m, new[] {
            "RPGs", "All-Time Favorites", "Backlog", "Retro", "Co-op Night", "Hidden Gems", "Unused Category" });
        var platformSpecs = new Dictionary<string, string> {
            ["PC (Windows)"] = "pc_windows", ["Sony PlayStation 2"] = "sony_playstation2", ["Nintendo SNES"] = "nintendo_super_nes",
            ["Sony PlayStation 5"] = "sony_playstation5", ["Nintendo Switch"] = "nintendo_switch" };
        var platforms = Items<Platform>(Path.Combine(library, "platforms.db"), m, platformSpecs.Keys, p => p.SpecificationId = platformSpecs[p.Name]);
        var series = Items<Series>(Path.Combine(library, "series.db"), m, new[] { "Elden Saga", "Gran Saga", "Starfall" });
        var ages = Items<AgeRating>(Path.Combine(library, "ageratings.db"), m, new[] {
            "PEGI 18", "ESRB Mature 17+", "USK 18", "ClassInd 18", "PEGI 12", "ESRB T", "PEGI 5", "PEGI 7",
            "ESRB E10+", "ESRB M", "CERO D", "ACB MA15+", "PEGI 16", "Not A Rating" });
        var regions = Items<Region>(Path.Combine(library, "regions.db"), m, new[] { "World", "Europe", "USA", "Japan" },
            r => r.SpecificationId = r.Name.ToLowerInvariant());
        var sourceNames = new[] { "Steam", "Epic", "GOG", "Amazon", "Ubisoft Connect", "EA app", "Xbox", "Battle.net", "itch.io", "Humble", "PlayStation", "Emulator", "Physical" };
        var sources = new Dictionary<string, Guid>();
        using (var db = Open(Path.Combine(library, "sources.db"), m))
        {
            var col = db.GetCollection<GameSource>();
            foreach (var n in sourceNames)
            {
                var s = new GameSource { Id = NewId(), Name = n };
                col.Insert(s);
                sources[n] = s.Id;
                Game.SourceLookup[s.Id] = s;
            }
        }

        // ---- completion statuses and their settings (one file, two collections)
        var statusNames = new[] {
            "Not Played", "Played", "Beaten", "Completed", "Playing", "Abandoned", "On Hold", "Plan to Play",
            "3. Zerei", "Abgeschlossen", "100% Platinum", "Co-op Backlog", "Never Used Custom" };
        var statuses = new Dictionary<string, Guid>();
        using (var db = Open(Path.Combine(library, "completionstatuses.db"), m))
        {
            var col = db.GetCollection<CompletionStatus>();
            foreach (var n in statusNames)
            {
                var s = new CompletionStatus { Id = NewId(), Name = n };
                col.Insert(s);
                statuses[n] = s.Id;
                Game.StatusLookup[s.Id] = s;
            }
            // CompletionStatusesCollection.GetSettings / SetSettings
            db.GetCollection<CompletionStatusSettings>().Upsert(new CompletionStatusSettings { Id = 0, DefaultStatus = statuses["Not Played"], PlayedStatus = statuses["Played"] });
        }
        // A status deleted after a game was given it (Playnite clears it then; an add-on may not).
        var deletedStatus = NewId();

        // ---- emulators
        var pcsx2 = new Emulator
        {
            Id = NewId(), Name = "PCSX2 (portable)", InstallDir = @"{PlayniteDir}\Emulators\PCSX2",
            CustomProfiles = new ObservableCollection<CustomEmulatorProfile> { new CustomEmulatorProfile {
                Id = "#custom_" + NewId(), Name = "PS2 (Qt, fullscreen)", Executable = @"{EmulatorDir}\pcsx2-qt.exe",
                Arguments = "-batch -fullscreen \"{ImagePath}\"", Platforms = Ids(platforms, "Sony PlayStation 2"),
                ImageExtensions = new List<string> { "iso", "chd", "cso" }, WorkingDirectory = "{EmulatorDir}" } },
        };
        var retroarch = new Emulator
        {
            Id = NewId(), Name = "RetroArch", BuiltInConfigId = "retroarch", InstallDir = @"C:\Emulators\RetroArch",
            BuiltinProfiles = new ObservableCollection<BuiltInEmulatorProfile> {
                new BuiltInEmulatorProfile { Id = "#builtin_" + NewId(), Name = "Nintendo SNES", BuiltInProfileName = "Nintendo SNES" },
                new BuiltInEmulatorProfile { Id = "#builtin_" + NewId(), Name = "Sony PlayStation", BuiltInProfileName = "Sony PlayStation", OverrideDefaultArgs = true, CustomArguments = "-L \"{EmulatorDir}\\cores\\swanstation_libretro.dll\" \"{ImagePath}\"" } },
            CustomProfiles = new ObservableCollection<CustomEmulatorProfile> { new CustomEmulatorProfile {
                Id = "#custom_" + NewId(), Name = "SNES (bsnes core)", Executable = @"{EmulatorDir}\retroarch.exe",
                Arguments = "-L \"{EmulatorDir}\\cores\\bsnes_libretro.dll\" \"{ImagePath}\"", ImageExtensions = new List<string> { "sfc", "smc" } } },
        };
        var scripted = new Emulator
        {
            Id = NewId(), Name = "Scripted Emu", InstallDir = "",
            CustomProfiles = new ObservableCollection<CustomEmulatorProfile> { new CustomEmulatorProfile {
                Id = "#custom_" + NewId(), Name = "By script", StartupScript = "Start-Process emu.exe" } },
        };
        using (var db = Open(Path.Combine(library, "emulators.db"), m))
        {
            var col = db.GetCollection<Emulator>();
            col.Insert(pcsx2);
            col.Insert(retroarch);
            col.Insert(scripted);
        }

        // ---- the games
        GameAction Play(string path, string args = null, string workingDir = null, string name = null) =>
            new GameAction { Type = GameActionType.File, IsPlayAction = true, Path = path, Arguments = args ?? "", WorkingDir = workingDir ?? "", Name = name ?? "" };
        GameAction Url(string name, string url, bool play = false) => new GameAction { Type = GameActionType.URL, Name = name, Path = url, IsPlayAction = play };
        GameAction Tool(string name, string path) => new GameAction { Type = GameActionType.File, Name = name, Path = path, Arguments = "" };
        string Cover(Guid id, string file) => $@"{id}\{file}";

        var games = new List<Game>();
        Game Add(Game g) { games.Add(g); return g; }

        // S1: a rich standalone installed PC game.
        var s1 = NewId();
        var eldenSaga = Add(new Game
        {
            Id = s1, Name = "Elden Saga: Chronicles of the Ashen Crown", SortingName = "Elden Saga 1",
            PluginId = NoPlugin, SourceId = sources["Physical"], IsInstalled = true, InstallDirectory = @"C:\Games\Elden Saga\",
            Description = "<p>Short placeholder, grown later.</p>", Notes = "Platinum run done.\r\nNG+3 next — ✓ 日本語",
            ReleaseDate = new ReleaseDate(2020, 1, 5), CriticScore = 92, UserScore = 95, CommunityScore = 88,
            GenreIds = genres.Keys.Take(15).Select(n => genres[n]).ToList(),
            TagIds = tags.Keys.Take(15).Select(n => tags[n]).ToList(),
            FeatureIds = features.Values.ToList(),
            DeveloperIds = Ids(companies, "Ashen Forge Studio", "Moonlit Works"), PublisherIds = Ids(companies, "Northwind Publishing"),
            PlatformIds = Ids(platforms, "PC (Windows)"), SeriesIds = Ids(series, "Elden Saga"),
            AgeRatingIds = Ids(ages, "PEGI 18", "ESRB Mature 17+", "USK 18", "ClassInd 18"), RegionIds = Ids(regions, "World"),
            CategoryIds = Ids(categories, "RPGs", "All-Time Favorites"), Favorite = true,
            Links = new ObservableCollection<Link> { new Link("Official Website", "https://eldensaga.example.com"), new Link("Wikipedia", "https://en.wikipedia.org/wiki/Elden_Saga"), new Link("Store", "https://store.example.com/app/999999"), new Link("Empty", "") },
            InstallSize = 53_687_091_200, LastSizeScanDate = Utc(2024, 11, 1),
            Playtime = 123_456, PlayCount = 42, Added = Utc(2019, 3, 10, 12, 0, 0), LastActivity = Utc(2024, 11, 30, 9, 30, 0), Modified = Modified,
            CoverImage = Cover(s1, "cover.png"), BackgroundImage = Cover(s1, "bg_4k.png"), Icon = Cover(s1, "icon.png"),
            CompletionStatusId = statuses["100% Platinum"], Version = "1.12.3",
            GameActions = new ObservableCollection<GameAction> {
                Play(@"{InstallDir}\EldenSaga.exe", "-dx12 -skipintro", "{InstallDir}", "Play DX12"),
                Url("Official Wiki", "https://wiki.example.com/elden-saga"),
                Tool("Mod Manager", @"{InstallDir}\tools\ModManager.exe") },
        });

        // Deleted later: their pages are freed, then reused (S8).
        Game Doomed(string name) => Add(new Game
        {
            Id = NewId(), Name = name, PluginId = NoPlugin, IsInstalled = true, InstallDirectory = $@"C:\Games\{name}",
            Description = Html(name, 40), Added = Utc(2020, 1, 1), Modified = Modified, Playtime = 600,
            GameActions = new ObservableCollection<GameAction> { Play(@"{InstallDir}\gone.exe") },
        });
        var deleted = new List<Game> { Doomed("Deleted Alpha") };

        // S2: not installed, in the backlog (issue #579).
        var s2 = NewId();
        Add(new Game
        {
            Id = s2, Name = "Starfall Odyssey", PluginId = NoPlugin, SourceId = sources["Physical"], IsInstalled = false,
            Description = "<p>A space opera across a hundred worlds.</p><p>Second paragraph: crew, ships &amp; secrets.</p>",
            ReleaseDate = new ReleaseDate(2024, 9), CriticScore = 81, UserScore = 80,
            GenreIds = Ids(genres, "Role-playing (RPG)", "Adventure"), TagIds = Ids(tags, "Story Rich", "Exploration"),
            FeatureIds = Ids(features, "Single Player"), DeveloperIds = Ids(companies, "Skyforge Interactive"),
            PublisherIds = Ids(companies, "Northwind Publishing"), PlatformIds = Ids(platforms, "PC (Windows)"),
            SeriesIds = Ids(series, "Starfall"), AgeRatingIds = Ids(ages, "PEGI 12", "ESRB T"),
            CategoryIds = Ids(categories, "Backlog"), Favorite = true, Notes = "Buy the deluxe edition?",
            Links = new ObservableCollection<Link> { new Link("Official Website", "https://starfall.example.com") },
            Added = Utc(2024, 9, 20, 18, 0, 0), Modified = Modified, CompletionStatusId = statuses["Plan to Play"],
            CoverImage = Cover(s2, "cover.jpg"), BackgroundImage = Cover(s2, "background.jpg"),
        });

        // S3a: installed, no folder, a link starts it.
        var s3a = NewId();
        var neonDrift = Add(new Game
        {
            Id = s3a, Name = "Neon Drift Underground", PluginId = NoPlugin, IsInstalled = true, InstallDirectory = null,
            Description = "<p>Street racing at night.</p>", ReleaseDate = new ReleaseDate(2022, 6, 14), CriticScore = 77, UserScore = 70,
            GenreIds = Ids(genres, "Racing"), TagIds = Ids(tags, "Great Soundtrack"), FeatureIds = Ids(features, "Multiplayer", "Controller Support"),
            DeveloperIds = Ids(companies, "Pixelwave Games"), PublisherIds = Ids(companies, "Pixelwave Games"), PlatformIds = Ids(platforms, "PC (Windows)"),
            AgeRatingIds = Ids(ages, "PEGI 7", "ESRB E10+"), CategoryIds = Ids(categories, "Co-op Night"), Notes = "Cloud only.",
            Added = Utc(2023, 1, 2, 3, 4, 5), LastActivity = Utc(2024, 5, 6, 7, 8, 9), Playtime = 7_260, Modified = Modified,
            CompletionStatusId = statuses["Playing"], CoverImage = Cover(s3a, "cover.png"), BackgroundImage = Cover(s3a, "bg.png"),
            GameActions = new ObservableCollection<GameAction> { Url("Play in browser", "https://neondrift.example.com/play?mode=cloud", true) },
        });

        // S3b: installed, its folder empty (BSON Null), a program in a folder it lacks.
        var s3b = NewId();
        Add(new Game
        {
            Id = s3b, Name = "Pixel Garden", PluginId = NoPlugin, IsInstalled = true, InstallDirectory = "",
            Description = "<p>Grow a garden, one pixel at a time.</p>", ReleaseDate = new ReleaseDate(2021, 3),
            GenreIds = Ids(genres, "Simulator", "Puzzle"), DeveloperIds = Ids(companies, "Pixelwave Games"), PlatformIds = Ids(platforms, "PC (Windows)"),
            AgeRatingIds = Ids(ages, "PEGI 5"), CategoryIds = Ids(categories, "Hidden Gems"), Notes = "Relaxing.", UserScore = 0, CriticScore = 68,
            Added = Utc(2021, 4, 1, 10, 0, 0), Modified = Modified, CompletionStatusId = Guid.Empty,
            CoverImage = Cover(s3b, "cover.png"), BackgroundImage = Cover(s3b, "bg.png"),
            GameActions = new ObservableCollection<GameAction> { Play(@"{InstallDir}\missing.exe"), Tool("Config", @"{InstallDir}\tools\config.exe") },
        });
        deleted.Add(Doomed("Deleted Beta"));

        // S4a: a PS2 game, three discs, a portable emulator's custom profile.
        var s4a = NewId();
        Add(new Game
        {
            Id = s4a, Name = "Gran Saga Trilogy", PluginId = NoPlugin, SourceId = sources["Emulator"], IsInstalled = true,
            InstallDirectory = @"{PlayniteDir}\ROMs\PS2\Gran Saga",
            Description = "<p>Three discs of classic RPG.</p><p>Remastered soundtrack.</p>", ReleaseDate = new ReleaseDate(2004, 11, 2),
            CriticScore = 89, UserScore = 90, GenreIds = Ids(genres, "Role-playing (RPG)"), DeveloperIds = Ids(companies, "株式会社サクラゲームズ"),
            PublisherIds = Ids(companies, "Retro Revival Ltd."), PlatformIds = Ids(platforms, "Sony PlayStation 2"), SeriesIds = Ids(series, "Gran Saga"),
            AgeRatingIds = Ids(ages, "PEGI 12"), RegionIds = Ids(regions, "Japan"), CategoryIds = Ids(categories, "Retro", "RPGs"), Notes = "Disc 2 boss is hard.",
            Added = Utc(2022, 2, 2, 2, 2, 2), LastActivity = Utc(2023, 8, 9, 21, 0, 0), Playtime = 180_000, Modified = Modified,
            CompletionStatusId = statuses["Beaten"], CoverImage = Cover(s4a, "cover.png"), BackgroundImage = Cover(s4a, "bg.png"),
            Roms = new ObservableCollection<GameRom>(Enumerable.Range(1, 3).Select(n => new GameRom { Name = $"Disc {n}", Path = $@"{{InstallDir}}\Gran Saga (Disc {n}).chd" })),
            GameActions = new ObservableCollection<GameAction> { new GameAction { Type = GameActionType.Emulator, IsPlayAction = true, Name = "Play", EmulatorId = pcsx2.Id, EmulatorProfileId = pcsx2.CustomProfiles[0].Id } },
        });

        // S4b: 120 ROMs (an extend chain), a built-in profile whose emulator is not on this PC.
        var s4b = NewId();
        Add(new Game
        {
            Id = s4b, Name = "Ultimate SNES Collection", PluginId = NoPlugin, SourceId = sources["Emulator"], IsInstalled = true, InstallDirectory = @"D:\ROMs\SNES",
            Description = "<p>Every cartridge on the shelf.</p>", ReleaseDate = new ReleaseDate(1994), GenreIds = Ids(genres, "Platform", "Action"),
            DeveloperIds = Ids(companies, "Retro Revival Ltd."), PlatformIds = Ids(platforms, "Nintendo SNES"), AgeRatingIds = Ids(ages, "PEGI 7"),
            CategoryIds = Ids(categories, "Retro"), Notes = "Save states in the cloud.", Added = Utc(2020, 12, 24, 20, 0, 0), Playtime = 36_000, Modified = Modified,
            LastActivity = Utc(2022, 1, 1, 1, 1, 1), CompletionStatusId = statuses["3. Zerei"], CoverImage = Cover(s4b, "cover.png"), BackgroundImage = Cover(s4b, "bg.png"),
            Roms = new ObservableCollection<GameRom>(Enumerable.Range(1, 120).Select(n => new GameRom { Name = $"Cartridge {n:D3}", Path = $@"{{InstallDir}}\Game {n:D3} (USA).sfc" })),
            GameActions = new ObservableCollection<GameAction> { new GameAction { Type = GameActionType.Emulator, IsPlayAction = true, Name = "Play", EmulatorId = retroarch.Id, EmulatorProfileId = retroarch.BuiltinProfiles[0].Id } },
        });

        // S5: store games.
        var s5steam = NewId();
        var ashenRing = Add(new Game
        {
            Id = s5steam, Name = "Ashen Ring", PluginId = Steam, GameId = "1245620", SourceId = sources["Steam"], IsInstalled = true,
            InstallDirectory = @"C:\Program Files (x86)\Steam\steamapps\common\ASHEN RING",
            Description = "<p>Steam's description.</p><p>With two paragraphs.</p>", ReleaseDate = new ReleaseDate(2022, 2, 25), CriticScore = 96, UserScore = 100,
            GenreIds = Ids(genres, "Action", "Role-playing (RPG)"), TagIds = Ids(tags, "Souls-like", "Difficult", "Exploration"),
            FeatureIds = Ids(features, "Single Player", "Online Co-Op", "Steam Trading Cards"), DeveloperIds = Ids(companies, "Ashen Forge Studio"),
            PublisherIds = Ids(companies, "Northwind Publishing"), PlatformIds = Ids(platforms, "PC (Windows)"), AgeRatingIds = Ids(ages, "ESRB M", "CERO D", "ACB MA15+"),
            CategoryIds = Ids(categories, "All-Time Favorites"), Links = new ObservableCollection<Link> { new Link("Steam", "https://store.steampowered.com/app/1245620") },
            InstallSize = 60_129_542_144, Added = Utc(2022, 2, 25, 15, 0, 0), LastActivity = Utc(2024, 2, 1, 22, 0, 0), Playtime = 360_000, Modified = Modified,
            CompletionStatusId = statuses["Completed"], CoverImage = Cover(s5steam, "cover.jpg"), BackgroundImage = Cover(s5steam, "bg.jpg"),
        });
        var s5gog = NewId();
        Add(new Game
        {
            Id = s5gog, Name = "Witchwood Tales", PluginId = Gog, GameId = "1207664643", SourceId = sources["GOG"], IsInstalled = false,
            Description = "<p>A fairy-tale RPG.</p>", ReleaseDate = new ReleaseDate(2015, 5, 19), CriticScore = 93,
            GenreIds = Ids(genres, "Role-playing (RPG)", "Open World"), DeveloperIds = Ids(companies, "Moonlit Works"), PublisherIds = Ids(companies, "Moonlit Works"),
            PlatformIds = Ids(platforms, "PC (Windows)"), AgeRatingIds = Ids(ages, "PEGI 16"), Added = Utc(2016, 1, 1, 9, 0, 0), Playtime = 90_000,
            LastActivity = Utc(2018, 3, 3, 3, 3, 3), Modified = Modified, CompletionStatusId = statuses["On Hold"],
            CoverImage = Cover(s5gog, "cover.jpg"), BackgroundImage = Cover(s5gog, "bg.jpg"),
        });
        var s5epic = NewId();
        Add(new Game
        {
            Id = s5epic, Name = "Skyforge Arena", PluginId = Epic, GameId = "a1b2c3d4e5f6", SourceId = sources["Epic"], IsInstalled = false,
            Description = "<p>Arena brawler in the clouds.</p>", ReleaseDate = new ReleaseDate(2023, 7, 7), GenreIds = Ids(genres, "Fighting"),
            DeveloperIds = Ids(companies, "Skyforge Interactive"), PlatformIds = Ids(platforms, "PC (Windows)"), AgeRatingIds = Ids(ages, "PEGI 12"),
            Added = Utc(2023, 7, 8), Playtime = 3_600, LastActivity = Utc(2023, 7, 9, 19, 0, 0), Modified = Modified, CompletionStatusId = statuses["Abandoned"],
            CoverImage = Cover(s5epic, "cover.jpg"),
        });
        var s5amazon = NewId();
        Add(new Game
        {
            Id = s5amazon, Name = "Glacier Run", PluginId = Amazon, GameId = "amzn1.adg.product.1234", SourceId = sources["Amazon"], IsInstalled = true,
            InstallDirectory = @"C:\Amazon Games\Library\Glacier Run", Description = "<p>Endless runner on ice.</p>", Added = Utc(2021, 7, 1),
            Playtime = 1_200, Modified = Modified, CompletionStatusId = deletedStatus, CoverImage = Cover(s5amazon, "cover.jpg"),
        });
        var s5ubi = NewId();
        Add(new Game
        {
            Id = s5ubi, Name = "Rogue Signal", PluginId = Ubisoft, GameId = "5595", SourceId = sources["Ubisoft Connect"], IsInstalled = true,
            InstallDirectory = @"C:\Program Files (x86)\Ubisoft\Games\Rogue Signal", Description = "<p>Tactical shooter.</p>", Added = Utc(2020, 6, 6),
            Playtime = 0, Modified = Modified, CompletionStatusId = Guid.Empty, CoverImage = Cover(s5ubi, "missing_cover.png"),
        });
        deleted.Add(Doomed("Deleted Gamma"));
        var s5ea = NewId();
        Add(new Game
        {
            Id = s5ea, Name = "Velocity League", PluginId = Ea, GameId = "Origin.OFR.50.0004321", SourceId = sources["EA app"], IsInstalled = true,
            InstallDirectory = @"C:\Program Files\EA Games\Velocity League", Description = "<p>Car football.</p>", Added = Utc(2022, 9, 9),
            Playtime = 5_400, LastActivity = Utc(2022, 9, 10, 20, 0, 0), Modified = Modified, CompletionStatusId = statuses["Playing"], CoverImage = Cover(s5ea, "cover.jpg"),
        });
        var s5xbox = NewId();
        Add(new Game
        {
            Id = s5xbox, Name = "Aurora Fields", PluginId = Xbox, GameId = "9NBLGGH4R315", SourceId = sources["Xbox"], IsInstalled = false,
            Description = "<p>Farming under the northern lights.</p>", Added = Utc(2023, 3, 3), Modified = Modified,
            CompletionStatusId = statuses["Plan to Play"], CoverImage = Cover(s5xbox, "cover.png"),
        });
        var s5bnet = NewId();
        Add(new Game
        {
            Id = s5bnet, Name = "Frost Legion", PluginId = BattleNet, GameId = "frost", SourceId = sources["Battle.net"], IsInstalled = false, Hidden = true,
            Description = "<p>Hidden RTS.</p>", Added = Utc(2019, 1, 1), Modified = Modified, CoverImage = Cover(s5bnet, "cover.png"),
        });
        var s5itch = NewId();
        Add(new Game
        {
            Id = s5itch, Name = "Tiny Lighthouse", PluginId = Itch, GameId = "itch-777", SourceId = sources["itch.io"], IsInstalled = true,
            InstallDirectory = @"C:\Users\me\AppData\Roaming\itch\apps\tiny-lighthouse", Description = "<p>A cozy puzzle about light.</p>",
            ReleaseDate = new ReleaseDate(2019, 10, 31), GenreIds = Ids(genres, "Puzzle"), DeveloperIds = Ids(companies, "Harbor Light Co."),
            PlatformIds = Ids(platforms, "PC (Windows)"), AgeRatingIds = Ids(ages, "PEGI 7"), CategoryIds = Ids(categories, "Hidden Gems"), UserScore = 60,
            Added = Utc(2019, 11, 1), LastActivity = Utc(2020, 1, 15, 12, 0, 0), Playtime = 2_700, Modified = Modified,
            CompletionStatusId = statuses["Played"], CoverImage = Cover(s5itch, "cover.png"), BackgroundImage = Cover(s5itch, "bg.png"),
        });
        var s5humble = NewId();
        Add(new Game
        {
            Id = s5humble, Name = "Clockwork Garden", PluginId = Humble, GameId = "clockworkgarden_windows", SourceId = sources["Humble"], IsInstalled = true,
            InstallDirectory = @"D:\Humble\Clockwork Garden", Description = "<p>Steampunk botany.</p><p>Gears &amp; petals.</p>",
            ReleaseDate = new ReleaseDate(2018, 4, 1), GenreIds = Ids(genres, "Strategy"), DeveloperIds = Ids(companies, "Clockwork Collective"),
            PlatformIds = Ids(platforms, "PC (Windows)"), AgeRatingIds = Ids(ages, "USK 18"), CriticScore = 74, Added = Utc(2018, 5, 1),
            Playtime = 14_400, LastActivity = Utc(2019, 2, 2, 2, 2, 2), Modified = Modified, CompletionStatusId = statuses["Abgeschlossen"],
            CoverImage = Cover(s5humble, "cover.png"), BackgroundImage = Cover(s5humble, "bg.png"),
            GameActions = new ObservableCollection<GameAction> { Play(@"{InstallDir}\Clockwork.exe", "--no-launcher") },
        });
        var s5psn = NewId();
        Add(new Game
        {
            Id = s5psn, Name = "Harbor Lights", PluginId = Psn, GameId = "CUSA12345_00", SourceId = sources["PlayStation"], IsInstalled = true,
            Description = "<p>Co-op fishing adventure.</p>", ReleaseDate = new ReleaseDate(2021, 11, 11), GenreIds = Ids(genres, "Adventure"),
            DeveloperIds = Ids(companies, "Harbor Light Co."), PlatformIds = Ids(platforms, "Sony PlayStation 5"), AgeRatingIds = Ids(ages, "PEGI 7"),
            CategoryIds = Ids(categories, "Co-op Night"), Added = Utc(2021, 12, 1), Playtime = 0, Modified = Modified,
            CompletionStatusId = statuses["Co-op Backlog"], CoverImage = Cover(s5psn, "cover.png"),
        });

        // S7: hidden, standalone and installed.
        var s7 = NewId();
        Add(new Game
        {
            Id = s7, Name = "Secret Garden", PluginId = NoPlugin, IsInstalled = true, InstallDirectory = @"C:\Games\Secret Garden", Hidden = true,
            Description = "<p>Shh.</p>", Added = Utc(2017, 7, 7), Playtime = 600, LastActivity = Utc(2017, 7, 8), Modified = Modified,
            CompletionStatusId = statuses["Played"], CoverImage = Cover(s7, "cover.png"),
            GameActions = new ObservableCollection<GameAction> { Play(@"{InstallDir}\garden.exe") },
        });
        deleted.Add(Doomed("Deleted Delta"));

        // S8: sentinels and odd values.
        var s8year = NewId();
        Add(new Game
        {
            Id = s8year, Name = "Retro Year Only", PluginId = NoPlugin, IsInstalled = false, ReleaseDate = new ReleaseDate(1998), UserScore = 5,
            Added = DateTime.MinValue, LastActivity = DateTime.MinValue, Modified = Modified, Notes = "", SortingName = "Retro Year Only",
            Description = "", CoverImage = "", CompletionStatusId = Guid.Empty, Playtime = 300,
        });
        var s8unnamed = NewId();
        Add(new Game { Id = s8unnamed, Name = "", PluginId = NoPlugin, IsInstalled = true, Modified = Modified, Playtime = 99 });

        using (var db = Open(Path.Combine(library, "games.db"), m))
        {
            var col = db.GetCollection<Game>();
            // GamesCollection.Add: one by one.
            foreach (var g in games) col.Insert(g);
            // Removed in Playnite: their pages go free.
            foreach (var g in deleted) col.Delete(g.Id);
            // Its description edited: an extend chain over the freed (scattered) pages.
            eldenSaga.Description = LongDescription();
            col.Update(eldenSaga);
            // New games reuse the freed pages; two of them as an older Playnite wrote
            // `ReleaseDate` (a BSON DateTime, ReleaseDate was a DateTime once).
            var raw = db.GetCollection("Game");
            var s8legacy = NewId();
            var legacy = m.ToDocument(new Game
            {
                Id = s8legacy, Name = "Legacy Date Release", PluginId = NoPlugin, IsInstalled = true, InstallDirectory = @"C:\Games\Legacy",
                Description = Html("Legacy", 12), UserScore = 50, Added = Utc(2010, 10, 10, 10, 10, 10), Modified = Modified,
                GenreIds = Ids(genres, "Stealth"), CompletionStatusId = statuses["Beaten"], Playtime = 6_000,
            });
            legacy["ReleaseDate"] = new BsonValue(Utc(2003, 10, 15));
            raw.Insert(legacy);
            var s8sentinel = NewId();
            var sentinel = m.ToDocument(new Game
            {
                Id = s8sentinel, Name = "Ancient Sentinel", PluginId = NoPlugin, IsInstalled = false, UserScore = 100,
                Description = Html("Sentinel", 10), CoverImage = @"{PlayniteDir}\ExtraMetadata\covers\sentinel.png",
                BackgroundImage = "https://cdn.example.com/sentinel/bg.jpg", Added = Utc(2015, 5, 5), Modified = Modified,
                CompletionStatusId = statuses["Not Played"],
            });
            sentinel["ReleaseDate"] = new BsonValue(DateTime.MinValue);
            raw.Insert(sentinel);
            var s8portable = NewId();
            col.Insert(new Game
            {
                Id = s8portable, Name = "Portable Indie", PluginId = NoPlugin, IsInstalled = true, InstallDirectory = @"{PlayniteDir}\Games\Portable Indie",
                Description = Html("Portable", 6), ReleaseDate = new ReleaseDate(2023, 12, 31), UserScore = 85, GenreIds = Ids(genres, "Platform"),
                DeveloperIds = Ids(companies, "Ünïcødé Spiele GmbH"), Added = Utc(2024, 1, 1, 0, 30, 0), Playtime = 4_200, LastActivity = Utc(2024, 2, 2, 20, 20, 20),
                Modified = Modified, CompletionStatusId = statuses["Playing"], CoverImage = Cover(s8portable, "cover.png"), Favorite = true,
                GameActions = new ObservableCollection<GameAction> { Play(@"{InstallDir}\PortableIndie.exe", "--windowed", @"{InstallDir}\bin"), Url("Manual", "https://portable.example.com/manual.pdf") },
            });
        }

        // ---- the last write, one transaction (Upsert of a list): v1 -> v2
        var gamesDb = Path.Combine(library, "games.db");
        var v1 = File.ReadAllBytes(gamesDb);
        var lateArrival = new Game
        {
            Id = NewId(), Name = "Late Arrival", PluginId = NoPlugin, IsInstalled = true, InstallDirectory = @"C:\Games\Late Arrival",
            Description = Html("Late", 8), Added = Utc(2026, 11, 30), Modified = Modified, CompletionStatusId = statuses["Not Played"],
            GameActions = new ObservableCollection<GameAction> { Play(@"{InstallDir}\late.exe") },
        };
        using (var db = Open(gamesDb, m))
        {
            ashenRing.Playtime += 7_200;
            ashenRing.LastActivity = Utc(2026, 11, 29, 21, 0, 0);
            neonDrift.Description = Html("Neon Drift Underground", 60);
            db.GetCollection<Game>().Upsert(new[] { ashenRing, neonDrift, lateArrival });
        }
        var v2 = File.ReadAllBytes(gamesDb);
        File.WriteAllText(Path.Combine(library, "database.json"), "{\"Version\":4}");

        // ---- the crash files
        var crash = Path.Combine(root, "crash");
        Directory.CreateDirectory(crash);
        WriteCrashFiles(v1, v2, crash);

        // ---- settings, Game Activity, expected.json
        File.WriteAllText(Path.Combine(root, "config.json"), "{\n  \"DatabasePath\": \"{PlayniteDir}\\\\library\",\n  \"Language\": \"en_US\",\n  \"Theme\": \"Default\"\n}", new UTF8Encoding(true));
        WriteGameActivity(root, s1, s4a, s5steam, s5itch, s5ea, deleted[0].Id);

        var expected = new Dictionary<string, Dictionary<string, List<BsonDocument>>>();
        foreach (var file in Directory.GetFiles(library, "*.db").OrderBy(f => f, StringComparer.Ordinal))
        {
            expected[Path.GetRelativePath(root, file).Replace('\\', '/')] = ReadWithLiteDb(file);
        }
        var final = expected["library/games.db"]["Game"];
        // A crash file's games as LiteDB reads them: their ids, and the ones that
        // differ from library/games.db's in full.
        var crashes = new Dictionary<string, List<BsonDocument>>();
        foreach (var file in Directory.GetFiles(crash, "*.db").OrderBy(f => f, StringComparer.Ordinal))
        {
            crashes[Path.GetRelativePath(root, file).Replace('\\', '/')] = ReadWithLiteDb(file)["Game"];
        }
        WriteExpected(Path.Combine(root, "expected.json"), expected, crashes, final, new Dictionary<string, object>
        {
            ["games.db v1 pages"] = v1.Length / 4096,
            ["games.db v2 pages"] = v2.Length / 4096,
        });

        // ---- checks: what LiteDB reads of the crash files
        var names = final.Select(Summary).ToList();
        var v1Docs = ReadWithLiteDb(v1).Select(Summary).ToList();
        Check(crashes["crash/games_crash_uncommitted.db"].Select(Summary).SequenceEqual(v1Docs), "uncommitted = v1");
        Check(crashes["crash/games_crash_midwrite.db"].Select(Summary).SequenceEqual(v1Docs), "mid-write = v1");
        Check(crashes["crash/games_crash_untruncated.db"].Select(Summary).SequenceEqual(names), "untruncated = v2");
        Check(!v1Docs.SequenceEqual(names), "v1 != v2");
        Console.WriteLine($"games: {names.Count} (v1 {v1Docs.Count}); pages v1 {v1.Length / 4096}, v2 {v2.Length / 4096}");
    }

    static void Check(bool ok, string what)
    {
        if (!ok) throw new Exception("check failed: " + what);
    }

    static string Summary(BsonDocument d) => $"{d["_id"]}|{d["Name"]}|{d["Playtime"]}|{(d["Description"].IsString ? d["Description"].AsString.Length : -1)}";

    // ------------------------------------------------------------ crash states

    const int PageSize = 4096;

    static byte[] Page(byte[] file, int id) => id * PageSize < file.Length ? file.Skip(id * PageSize).Take(PageSize).ToArray() : new byte[PageSize];

    // One LiteDB 4 write (TransactionService.PersistDirtyPages) cut short three ways:
    // the journal (the old bytes of every changed page that existed, in descending
    // page order so the header, page 0, comes last) is appended after the NEW last
    // page; then the header is written with Recovery = 1 (its last byte), the
    // pages in ascending order, the header again with Recovery = 0, and the file is
    // cut back to its last page.
    static void WriteCrashFiles(byte[] v1, byte[] v2, string dir)
    {
        var oldPages = v1.Length / PageSize;
        var newPages = v2.Length / PageSize;
        Check(v1.Length % PageSize == 0 && v2.Length % PageSize == 0 && newPages >= oldPages, "page sizes");
        var dirty = Enumerable.Range(0, newPages).Where(p => p >= oldPages || !Page(v1, p).SequenceEqual(Page(v2, p))).ToList();
        Check(dirty.Contains(0), "the header changes");
        var journal = dirty.Where(p => p < oldPages).OrderByDescending(p => p).SelectMany(p => Page(v1, p)).ToArray();
        Console.WriteLine($"v1 -> v2: dirty pages {string.Join(",", dirty)}; journal {journal.Length / PageSize} pages");

        // 1. Cut after the journal, before the header: v1 as it was (Recovery = 0),
        // the file grown to the new last page, the journal after it.
        var uncommitted = new byte[(newPages + journal.Length / PageSize) * PageSize];
        Array.Copy(v1, uncommitted, v1.Length);
        Array.Copy(journal, 0, uncommitted, newPages * PageSize, journal.Length);
        File.WriteAllBytes(Path.Combine(dir, "games_crash_uncommitted.db"), uncommitted);

        // 2. Cut while the pages are written: the header (Recovery = 1, byte 4095)
        // and the first half of the other changed pages are v2, the rest v1 (or
        // never written, zeros); the journal follows.
        var mid = (byte[])uncommitted.Clone();
        var header = Page(v2, 0);
        Check(header[PageSize - 1] == 0, "v2's header is not in recovery");
        header[PageSize - 1] = 1;
        Array.Copy(header, 0, mid, 0, PageSize);
        var rest = dirty.Where(p => p != 0).OrderBy(p => p).ToList();
        foreach (var p in rest.Take(rest.Count / 2)) Array.Copy(Page(v2, p), 0, mid, p * PageSize, PageSize);
        File.WriteAllBytes(Path.Combine(dir, "games_crash_midwrite.db"), mid);

        // 3. Cut before the journal is cut off: all of v2 (Recovery = 0), the journal after it.
        var untruncated = new byte[v2.Length + journal.Length];
        Array.Copy(v2, untruncated, v2.Length);
        Array.Copy(journal, 0, untruncated, v2.Length, journal.Length);
        File.WriteAllBytes(Path.Combine(dir, "games_crash_untruncated.db"), untruncated);
    }

    // ------------------------------------------------------------ Game Activity

    static void WriteGameActivity(string root, Guid s1, Guid s4a, Guid steam, Guid itch, Guid ea, Guid deleted)
    {
        var dir = Path.Combine(root, "ExtensionsData", "afbb1a0d-04a1-4d0c-9afa-c6e42ca855b4", "GameActivity");
        Directory.CreateDirectory(dir);
        var bom = new UTF8Encoding(true);
        string Details(string at) => $"[{{\"Datelog\": \"{at}\", \"FPS\": 60, \"FPS1PercentLow\": 48, \"FPS0Point1PercentLow\": 30, \"CPU\": 35, \"GPU\": 92, \"RAM\": 61, \"CPUT\": 70, \"GPUT\": 74, \"CPUP\": 45, \"GPUP\": 210}}]";
        string Item(string date, string seconds, string action, string details = null) =>
            "    {\n" +
            "      \"SourceID\": \"00000000-0000-0000-0000-000000000000\",\n" +
            "      \"PlatformIDs\": [],\n" +
            $"      \"GameActionName\": {(action == null ? "null" : System.Text.Json.JsonSerializer.Serialize(action, new JsonSerializerOptions { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping }))},\n" +
            "      \"IdConfiguration\": 0,\n" +
            $"      \"DateSession\": \"{date}\",\n" +
            $"      \"ElapsedSeconds\": {seconds}" + (details == null ? "\n" : $",\n      \"Details\": {details}\n") +
            "    }";
        string FileOf(Guid id, string name, IEnumerable<string> items, string tail = "") =>
            "{\n  \"Items\": [\n" + string.Join(",\n", items) + "\n  ]," + tail +
            $"\n  \"DateLastRefresh\": \"2026-12-01T12:00:00.0000000Z\",\n  \"Id\": \"{id}\",\n  \"Name\": \"{name}\",\n  \"IsSaved\": true\n}}";

        // S1: modern `Details[]`, sessions over the years, the default action's names,
        // a crashed (0 s) session and an underflowed one.
        File.WriteAllText(Path.Combine(dir, $"{s1}.json"), FileOf(s1, "Elden Saga: Chronicles of the Ashen Crown", new[] {
            Item("2021-07-04T21:30:00.5000000Z", "5400", "Play DX12", Details("2021-07-04T21:31:00.0000000Z")),
            Item("2019-03-15T19:00:00.1234567Z", "7200", "Default action", Details("2019-03-15T19:01:00.0000000Z")),
            Item("2021-07-05T10:00:00.0000000Z", "0", "Play DX12"),
            Item("2024-11-29T20:00:00.9999999Z", "3600", "Ação padrão", Details("2024-11-29T20:05:00.0000000Z")),
            Item("2024-11-30T08:00:00.0000000Z", "18446744073709551615", "Play DX12"),
            Item("2024-11-30T09:00:00.0000000Z", "1800", null),
        }), bom);
        // S4a: the legacy layout (`ItemsDetails`, no BOM).
        File.WriteAllText(Path.Combine(dir, $"{s4a}.json"), FileOf(s4a, "Gran Saga Trilogy", new[] {
            Item("2022-03-01T18:00:00.0000000Z", "10800", "Play"),
            Item("2023-08-09T19:00:00.0000000Z", "7200", "Play"),
        }, "\n  \"ItemsDetails\": {\n    \"Items\": {\n      \"2022-03-01T18:00:00Z\": [{\"Datelog\": \"2022-03-01T18:01:00Z\", \"FPS\": 59, \"CPU\": 20, \"GPU\": 40, \"RAM\": 33}]\n    }\n  },"), new UTF8Encoding(false));
        // The Steam game: sessions before and after the v1 -> v2 write.
        File.WriteAllText(Path.Combine(dir, $"{steam}.json"), FileOf(steam, "Ashen Ring", new[] {
            Item("2022-02-25T15:30:00.0000000Z", "14400", "Acción predeterminada"),
            Item("2024-02-01T20:00:00.0000000Z", "7200", "Default action"),
        }), bom);
        File.WriteAllText(Path.Combine(dir, $"{itch}.json"), FileOf(itch, "Tiny Lighthouse", new[] {
            Item("2020-01-15T11:15:00.0000000Z", "2700", "Launch via itch"),
        }), bom);
        // Broken: no sessions, and no harm.
        File.WriteAllText(Path.Combine(dir, $"{ea}.json"), "{\"Items\": [ {\"DateSession\": ", bom);
        // A deleted game's file: nothing reads it.
        File.WriteAllText(Path.Combine(dir, $"{deleted}.json"), FileOf(deleted, "Deleted Alpha", new[] { Item("2020-01-01T00:00:00.0000000Z", "600", "Play") }), bom);
    }

    // ------------------------------------------------------------ expected.json

    static Dictionary<string, List<BsonDocument>> ReadWithLiteDb(string file)
    {
        // A copy: opening a file whose header is in recovery writes to it.
        var copy = Path.Combine(Path.GetTempPath(), "pn-gen-" + Path.GetFileName(file));
        File.Copy(file, copy, true);
        try
        {
            using (var db = new LiteDatabase($"Filename={copy};Mode=Exclusive"))
            {
                return db.GetCollectionNames().OrderBy(n => n, StringComparer.Ordinal)
                    .ToDictionary(n => n, n => db.GetCollection(n).FindAll().ToList());
            }
        }
        finally { File.Delete(copy); }
    }

    static List<BsonDocument> ReadWithLiteDb(byte[] bytes)
    {
        var tmp = Path.Combine(Path.GetTempPath(), "pn-gen-v1.db");
        File.WriteAllBytes(tmp, bytes);
        try { return ReadWithLiteDb(tmp)["Game"]; } finally { File.Delete(tmp); }
    }

    static void WriteExpected(string path, Dictionary<string, Dictionary<string, List<BsonDocument>>> files, Dictionary<string, List<BsonDocument>> crashes, List<BsonDocument> final, Dictionary<string, object> notes)
    {
        using (var stream = File.Create(path))
        using (var w = new Utf8JsonWriter(stream, new JsonWriterOptions { Indented = false, Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping }))
        {
            w.WriteStartObject();
            w.WriteString("writer", "LiteDB 4.1.4 FindAll of every collection (see generator/README.md); crash: the ids LiteDB reads of each crash file, and its documents that differ from library/games.db");
            w.WriteStartObject("notes");
            foreach (var n in notes) w.WriteNumber(n.Key, Convert.ToInt64(n.Value));
            w.WriteEndObject();
            w.WriteStartObject("files");
            foreach (var f in files)
            {
                w.WriteStartObject(f.Key);
                foreach (var c in f.Value)
                {
                    w.WriteStartArray(c.Key);
                    foreach (var d in c.Value) Value(w, d);
                    w.WriteEndArray();
                }
                w.WriteEndObject();
            }
            w.WriteEndObject();
            w.WriteStartObject("crash");
            foreach (var c in crashes)
            {
                w.WriteStartObject(c.Key);
                w.WriteStartArray("ids");
                foreach (var d in c.Value) w.WriteStringValue(d["_id"].AsGuid.ToString());
                w.WriteEndArray();
                w.WriteStartArray("changed");
                foreach (var d in c.Value.Where(d => !final.Any(f => f["_id"] == d["_id"] && f.CompareTo(d) == 0))) Value(w, d);
                w.WriteEndArray();
                w.WriteEndObject();
            }
            w.WriteEndObject();
            w.WriteEndObject();
        }
        // One document per line, for readable diffs.
        var text = File.ReadAllText(path).Replace("},{\"_id\"", "},\n{\"_id\"");
        File.WriteAllText(path, text + "\n", new UTF8Encoding(false));
    }

    // Each BSON type spelled out, so the Rust test compares types too.
    static void Value(Utf8JsonWriter w, BsonValue v)
    {
        switch (v.Type)
        {
            case BsonType.Null: w.WriteNullValue(); break;
            case BsonType.Int32: w.WriteNumberValue(v.AsInt32); break;
            case BsonType.Int64: w.WriteStartObject(); w.WriteString("$int64", v.AsInt64.ToString()); w.WriteEndObject(); break;
            case BsonType.Double: w.WriteStartObject(); w.WriteNumber("$double", v.AsDouble); w.WriteEndObject(); break;
            case BsonType.Decimal: w.WriteStartObject(); w.WriteString("$decimal", v.AsDecimal.ToString(System.Globalization.CultureInfo.InvariantCulture)); w.WriteEndObject(); break;
            case BsonType.String: w.WriteStringValue(v.AsString); break;
            case BsonType.Boolean: w.WriteBooleanValue(v.AsBoolean); break;
            case BsonType.Guid: w.WriteStartObject(); w.WriteString("$guid", v.AsGuid.ToString()); w.WriteEndObject(); break;
            case BsonType.ObjectId: w.WriteStartObject(); w.WriteString("$oid", v.AsObjectId.ToString()); w.WriteEndObject(); break;
            case BsonType.Binary: w.WriteStartObject(); w.WriteString("$binary", Convert.ToBase64String(v.AsBinary)); w.WriteEndObject(); break;
            case BsonType.DateTime:
                var dt = v.AsDateTime;
                var ms = dt == DateTime.MinValue || dt == DateTime.MaxValue ? (long)(dt - Epoch).TotalMilliseconds : (long)(dt.ToUniversalTime() - Epoch).TotalMilliseconds;
                w.WriteStartObject(); w.WriteNumber("$date", ms); w.WriteEndObject(); break;
            case BsonType.MinValue: w.WriteStartObject(); w.WriteNumber("$minKey", 1); w.WriteEndObject(); break;
            case BsonType.MaxValue: w.WriteStartObject(); w.WriteNumber("$maxKey", 1); w.WriteEndObject(); break;
            case BsonType.Array:
                w.WriteStartArray();
                foreach (var x in v.AsArray) Value(w, x);
                w.WriteEndArray();
                break;
            case BsonType.Document:
                w.WriteStartObject();
                foreach (var k in v.AsDocument.Keys)
                {
                    w.WritePropertyName(k);
                    Value(w, v.AsDocument[k]);
                }
                w.WriteEndObject();
                break;
            default: throw new Exception("BSON type " + v.Type);
        }
    }
}
