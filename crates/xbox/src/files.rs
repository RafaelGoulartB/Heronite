use std::path::Path;

/// `MicrosoftGame.config`: a GDK game.
pub const GAME_CONFIG: &str = "MicrosoftGame.config";
/// `xboxservices.config`: a Store game that signs in to Xbox (older UWP games have no `MicrosoftGame.config`).
pub const XBOX_SERVICES: &str = "xboxservices.config";
pub const MANIFEST: &str = "AppxManifest.xml";

/// What `MicrosoftGame.config` names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameConfig {
    /// `ShellVisuals/@DefaultDisplayName`, when it is plain text.
    pub title: Option<String>,
    /// The `Id` of each `Executable` (an application of the package), PC ones first.
    pub apps: Vec<String>,
    /// `StoreId`: the game's product id in the Store (`9NKX70BBCDRN`).
    pub store_id: Option<String>,
    /// `TitleId`: the game's id on Xbox network, as [`title_id`] writes it.
    pub title_id: Option<String>,
}

/// What `AppxManifest.xml` names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    /// `Properties/DisplayName`, else the first shown application's `VisualElements/@DisplayName`, when it is plain text.
    pub title: Option<String>,
    /// The `Id` of each application shown in the Start menu, in order.
    pub apps: Vec<String>,
}

/// Plain text, not an `ms-resource:` reference that only Windows resolves.
fn plain(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty() && !s.to_ascii_lowercase().starts_with("ms-resource:")).then(|| s.to_string())
}

fn named<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
    node.descendants().filter(move |n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case(name))
}

fn attr<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes().find(|a| a.name().eq_ignore_ascii_case(name)).map(|a| a.value())
}

fn pc(node: roxmltree::Node<'_, '_>) -> bool {
    attr(node, "TargetDeviceFamily").is_none_or(|f| f.eq_ignore_ascii_case("PC"))
}

/// Xodus matches the package name literally. Resolve Windows casing where
/// files are present, keeping the manifest name for a virtual entry point.
#[cfg(target_os = "linux")]
pub(crate) fn pc_executable(root: &Path) -> Option<String> {
    let find = |dir: &Path, name: &str| {
        std::fs::read_dir(dir).ok()?.flatten().find(|e| e.file_name().eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
    };
    let config = find(root, GAME_CONFIG)?;
    let meta = config.metadata().ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return None;
    }
    let text = read(&config.path())?;
    let doc = roxmltree::Document::parse(&text).ok()?;
    let name = named(doc.root(), "Executable").filter(|&n| pc(n)).find_map(|n| attr(n, "Name").and_then(plain))?;
    if !name.to_ascii_lowercase().ends_with(".exe") || name.contains(':') {
        return None;
    }
    let mut dir = root.to_owned();
    let mut parts = name.split(['/', '\\']).peekable();
    while let Some(part) = parts.next() {
        if part == "." {
            continue;
        }
        if part.is_empty() || part == ".." {
            return None;
        }
        match find(&dir, part) {
            Some(entry) => {
                let kind = entry.file_type().ok()?;
                let expected = if parts.peek().is_some() { kind.is_dir() } else { kind.is_file() };
                if !expected {
                    return None;
                }
                dir = entry.path();
            }
            None if parts.peek().is_none() => dir.push(part),
            _ => return None,
        }
    }
    Some(dir.strip_prefix(root).ok()?.to_str()?.replace('/', "\\"))
}

/// Text of a file, without a byte order mark; `None` when it cannot be read.
fn read(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let text = match bytes.as_slice() {
        [0xFF, 0xFE, rest @ ..] => {
            String::from_utf16_lossy(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>())
        }
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(&bytes).into_owned(),
    };
    Some(text)
}

/// `MicrosoftGame.config` in `root`, when it is there and reads as XML.
pub fn game_config(root: &Path) -> Option<GameConfig> {
    parse_game_config(&read(&root.join(GAME_CONFIG))?)
}

fn parse_game_config(text: &str) -> Option<GameConfig> {
    let doc = roxmltree::Document::parse(text).ok()?;
    let root = doc.root();
    let title = named(root, "ShellVisuals").find_map(|n| attr(n, "DefaultDisplayName").and_then(plain));
    let mut executables: Vec<(bool, String)> = named(root, "Executable")
        .filter_map(|n| {
            let id = attr(n, "Id").map(str::trim).filter(|s| !s.is_empty())?;
            Some((pc(n), id.to_string()))
        })
        .collect();
    // PC first, each group in the file's order.
    executables.sort_by_key(|(pc, _)| !pc);
    let mut apps: Vec<String> = Vec::new();
    for (_, id) in executables {
        if !apps.contains(&id) {
            apps.push(id);
        }
    }
    let store_id = named(root, "StoreId").find_map(|n| n.text()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let title_id = named(root, "TitleId").find_map(|n| n.text()).and_then(title_id);
    Some(GameConfig { title, apps, store_id, title_id })
}

/// A title id as the files write it (`79FC11E1`, `0x79fc11e1`): eight
/// hexadecimal digits at most, not zero.
pub fn title_id(text: &str) -> Option<String> {
    let text = text.trim();
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    let ok = (1..=8).contains(&hex.len()) && hex.chars().all(|c| c.is_ascii_hexdigit());
    let value = if ok { u32::from_str_radix(hex, 16).ok()? } else { return None };
    (value != 0).then(|| format!("{value:08X}"))
}

/// `TitleId` of `xboxservices.config` (JSON) in `root`.
pub fn services_title_id(root: &Path) -> Option<String> {
    parse_services_title_id(&read(&root.join(XBOX_SERVICES))?)
}

fn parse_services_title_id(text: &str) -> Option<String> {
    let doc: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    let obj = doc.as_object()?;
    obj.iter().find(|(k, _)| k.eq_ignore_ascii_case("TitleId")).and_then(|(_, v)| v.as_str()).and_then(title_id)
}

/// `AppxManifest.xml` in `root`, when it is there and reads as XML.
pub fn manifest(root: &Path) -> Option<Manifest> {
    parse_manifest(&read(&root.join(MANIFEST))?)
}

fn parse_manifest(text: &str) -> Option<Manifest> {
    let doc = roxmltree::Document::parse(text).ok()?;
    let root = doc.root();
    let property = named(root, "Properties").flat_map(|p| named(p, "DisplayName")).find_map(|n| n.text().and_then(plain));
    let mut apps = Vec::new();
    let mut shown_title = None;
    for app in named(root, "Application") {
        let Some(id) = attr(app, "Id").map(str::trim).filter(|s| !s.is_empty()) else { continue };
        let visuals = named(app, "VisualElements").next();
        // `AppListEntry="none"`: a helper the Start menu does not show.
        if visuals.and_then(|v| attr(v, "AppListEntry")).is_some_and(|e| e.eq_ignore_ascii_case("none")) {
            continue;
        }
        if shown_title.is_none() {
            shown_title = visuals.and_then(|v| attr(v, "DisplayName")).and_then(plain);
        }
        apps.push(id.to_string());
    }
    Some(Manifest { title: property.or(shown_title), apps })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Game configVersion="1">
  <Identity Name="Microsoft.624F8B84B80" Publisher="CN=A4954634-DF4B-47C7-AB70-D3215D246AF1" Version="3.0.0.0" />
  <ExecutableList>
    <Executable Name="Launcher.exe" TargetDeviceFamily="Scarlett" Id="Console" />
    <Executable Name="ForzaHorizon5.exe" TargetDeviceFamily="PC" Id="Game" />
    <Executable Name="Tool.exe" Id="Tool" />
  </ExecutableList>
  <ShellVisuals DefaultDisplayName="Forza Horizon 5" PublisherDisplayName="Xbox Game Studios" StoreLogo="StoreLogo.png" />
  <StoreId> 9NKX70BBCDRN </StoreId>
  <TitleId>2b6e6b0e</TitleId>
</Game>"#;

    #[test]
    fn a_game_config_names_its_title_store_id_and_pc_programs_first() {
        let c = parse_game_config(CONFIG).unwrap();
        assert_eq!(c.title.as_deref(), Some("Forza Horizon 5"));
        assert_eq!(c.apps, ["Game", "Tool", "Console"]);
        assert_eq!(c.store_id.as_deref(), Some("9NKX70BBCDRN"));
        assert_eq!(c.title_id.as_deref(), Some("2B6E6B0E"));
    }

    const MANIFEST_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10">
  <Identity Name="Microsoft.SunriseBaseGame" Publisher="CN=Microsoft Corporation" Version="1.0.0.0" />
  <Properties>
    <DisplayName>ms-resource:AppDisplayName</DisplayName>
  </Properties>
  <Applications>
    <Application Id="Helper" Executable="Helper.exe">
      <uap:VisualElements DisplayName="Helper" AppListEntry="none" />
    </Application>
    <Application Id="App" Executable="Sunrise.exe">
      <uap:VisualElements DisplayName="Sea of Thieves" Square150x150Logo="Logo.png" />
    </Application>
  </Applications>
</Package>"#;

    #[test]
    fn reads_the_files_in_either_encoding() {
        let dir = tempfile::tempdir().unwrap();
        let utf16: Vec<u8> =
            [0xFF, 0xFE].into_iter().chain(CONFIG.replace("utf-8", "utf-16").encode_utf16().flat_map(u16::to_le_bytes)).collect();
        std::fs::write(dir.path().join(GAME_CONFIG), utf16).unwrap();
        assert_eq!(game_config(dir.path()).unwrap().store_id.as_deref(), Some("9NKX70BBCDRN"));
        std::fs::write(dir.path().join(MANIFEST), [&[0xEF, 0xBB, 0xBF][..], MANIFEST_XML.as_bytes()].concat()).unwrap();
        assert_eq!(manifest(dir.path()).unwrap().apps, ["App"]);
        assert_eq!(manifest(&dir.path().join("missing")), None);
    }
}
