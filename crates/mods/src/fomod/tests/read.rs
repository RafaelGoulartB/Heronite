use super::*;

const MINIMAL: &str = r#"<config><moduleName>Mini</moduleName></config>"#;

fn load_bytes(bytes: &[u8]) -> Result<Installer, String> {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "fomod/ModuleConfig.xml", bytes);
    load(dir.path())
}

#[test]
fn finds_the_fomod_folder_at_the_root_or_in_wrappers() {
    let dir = archive(MINIMAL, &[]);
    assert_eq!(find(dir.path()), Some(dir.path().to_path_buf()));

    let one = TempDir::new().unwrap();
    write(one.path(), "Wrapper/fomod/ModuleConfig.xml", MINIMAL.as_bytes());
    assert_eq!(find(one.path()), Some(one.path().join("Wrapper")));

    let two = TempDir::new().unwrap();
    write(two.path(), "a/b/fomod/ModuleConfig.xml", MINIMAL.as_bytes());
    write(two.path(), "readme.txt", b"hi");
    assert_eq!(find(two.path()), Some(two.path().join("a/b")));

    let three = TempDir::new().unwrap();
    write(three.path(), "a/b/c/fomod/ModuleConfig.xml", MINIMAL.as_bytes());
    assert_eq!(find(three.path()), None);
}

#[test]
fn reads_utf8_with_bom_and_latin1() {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend("<config><moduleName>Ação</moduleName></config>".as_bytes());
    assert_eq!(load_bytes(&bytes).unwrap().info.name, "Ação");

    let mut latin = b"<?xml version=\"1.0\" encoding=\"iso-8859-1\"?><config><moduleName>Caf".to_vec();
    latin.push(0xE9);
    latin.extend(b" \x93quoted\x94</moduleName></config>");
    assert_eq!(load_bytes(&latin).unwrap().info.name, "Café \u{201C}quoted\u{201D}");
}

#[test]
fn info_xml_fills_the_details() {
    let dir = archive(
        r#"<config><moduleName>Module name</moduleName><moduleImage path="fomod\Cover.PNG"/></config>"#,
        &[
            ("fomod/cover.png", b"png"),
            (
                "fomod/info.xml",
                br#"<fomod><Name>Nice Mod</Name><AUTHOR> Someone </AUTHOR><Version MachineVersion="1.2">1.2.0</Version>
                    <Website>https://example.com/mod</Website><description>Does things.</description></fomod>"#,
            ),
        ],
    );
    let info = load(dir.path()).unwrap().info;
    assert_eq!(
        (info.name.as_str(), info.author.as_str(), info.version.as_str(), info.website.as_str(), info.description.as_str()),
        ("Nice Mod", "Someone", "1.2.0", "https://example.com/mod", "Does things.")
    );
    assert_eq!(info.image, Some(dir.path().join("fomod/cover.png")));
}

#[test]
fn a_script_installer_is_refused_with_a_reason() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "fomod/script.cs", b"class Script {}");
    assert_eq!(find(dir.path()), None);
    assert_eq!(find_scripted(dir.path()), Some(dir.path().to_path_buf()));
    let err = load(dir.path()).unwrap_err();
    assert!(err.contains("scripted installer") && err.contains("script.cs"), "{err}");

    let none = TempDir::new().unwrap();
    assert!(load(none.path()).is_err());
}

fn first_files(config: &str) -> Vec<FileItem> {
    load_xml(config).1.required
}

#[test]
fn destination_defaults() {
    let files = first_files(
        r#"<config><requiredInstallFiles>
            <file source="a.esp"/>
            <file source="meshes\b.nif" destination=""/>
            <file source="c.esp" destination="Data\sub\"/>
            <file source="d.esp" destination="Data\renamed.esp"/>
            <folder source="textures"/>
            <folder source="loose" destination=""/>
            <folder source="x/y" destination="z"/>
            </requiredInstallFiles></config>"#,
    );
    let got: Vec<(&str, &str, bool)> = files.iter().map(|f| (f.source.as_str(), f.destination.as_str(), f.is_folder)).collect();
    assert_eq!(
        got,
        vec![
            ("a.esp", "a.esp", false),
            ("meshes/b.nif", "b.nif", false),
            ("c.esp", "Data/sub/c.esp", false),
            ("d.esp", "Data/renamed.esp", false),
            ("textures", "textures", true),
            ("loose", "", true),
            ("x/y", "z", true),
        ]
    );
}

#[test]
fn file_flags_and_priority_are_read() {
    let files = first_files(
        r#"<config><requiredInstallFiles>
            <file source="a" priority="5" alwaysInstall="true"/>
            <file source="b" installIfUsable="True" priority="-2"/>
            <file source="c" priority="oops"/>
            </requiredInstallFiles></config>"#,
    );
    assert_eq!((files[0].priority, files[0].always_install, files[0].install_if_usable), (5, true, false));
    assert_eq!((files[1].priority, files[1].always_install, files[1].install_if_usable), (-2, false, true));
    assert_eq!(files[2].priority, 0);
}
