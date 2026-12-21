use super::*;
use crate::install::sources::{Asset, Scoop};
use crate::install::system::FlatpakFacts;

const APPIMAGE: Download = Download {
    repo: "PCSX2/pcsx2",
    channel: Channel::Latest,
    asset: Asset { suffix: ".AppImage", all: &["linux"], none: &[] },
    package: Package::File,
};

const SEVEN_ZIP: Download = Download {
    repo: "PCSX2/pcsx2",
    channel: Channel::Latest,
    asset: Asset { suffix: ".7z", all: &["windows", "x64"], none: &[] },
    package: Package::Archive { exe: "pcsx2-qt.exe" },
};

const ZIP: Download = Download {
    repo: "owner/emu",
    channel: Channel::Tag("continuous"),
    asset: Asset { suffix: ".zip", all: &["windows"], none: &[] },
    package: Package::Archive { exe: "emu.exe" },
};

/// An emulator every method has.
const EVERYWHERE: Sources = Sources {
    id: "pcsx2",
    flatpak: Some("net.pcsx2.PCSX2"),
    pacman: Some("pcsx2"),
    aur: Some("pcsx2-bin"),
    apt: Some("pcsx2"),
    dnf: Some("pcsx2"),
    zypper: Some("pcsx2"),
    winget: Some("PCSX2Team.PCSX2"),
    scoop: Some(Scoop { bucket: "games", app: "pcsx2" }),
    linux: Some(APPIMAGE),
    windows: Some(SEVEN_ZIP),
};

fn linux(family: Family) -> System {
    System {
        os: Os::Linux,
        runs_x86_64: true,
        family,
        pkexec: Some("/usr/bin/pkexec".into()),
        terminal: Some(vec!["kitty".into()]),
        fuse: true,
        ..Default::default()
    }
}

fn with_flathub(mut s: System, flathub: Option<Flathub>) -> System {
    s.flatpak = Some(FlatpakFacts { flathub });
    s
}

/// `label`, and `!` after an option that cannot run here.
fn plan(sources: &Sources, system: &System) -> Vec<String> {
    options_for(sources, system).iter().map(|o| if o.available { o.label.clone() } else { format!("{}!", o.label) }).collect()
}

fn find(sources: &Sources, system: &System, method: Method) -> InstallOption {
    options_for(sources, system).into_iter().find(|o| o.method == method).unwrap()
}

#[test]
fn arch_with_yay_and_no_flatpak() {
    let mut arch = linux(Family::Arch);
    arch.aur_helper = Some("yay".into());
    assert_eq!(plan(&EVERYWHERE, &arch), ["AppImage", "pacman", "AUR (yay)", "Flatpak!"]);
    let pacman = find(&EVERYWHERE, &arch, Method::Pacman);
    assert_eq!(pacman.command.as_deref(), Some("sudo pacman -S --needed pcsx2"));
    assert_eq!(
        pacman.action,
        Action::Admin(["/usr/bin/pkexec", "pacman", "-S", "--needed", "--noconfirm", "pcsx2"].map(String::from).to_vec())
    );
    assert!(pacman.needs_admin && !pacman.in_terminal);
    let aur = find(&EVERYWHERE, &arch, Method::Aur);
    assert_eq!(aur.command.as_deref(), Some("yay -S --needed pcsx2-bin"));
    assert!(aur.in_terminal && !aur.needs_admin);
    let flatpak = find(&EVERYWHERE, &arch, Method::Flatpak);
    assert!(flatpak.unavailable.is_some());
    let download = find(&EVERYWHERE, &arch, Method::Download);
    assert_eq!(download.command.as_deref(), Some("https://github.com/PCSX2/pcsx2/releases/latest"));
    assert_eq!(download.action, Action::Download(APPIMAGE));
}

#[test]
fn arch_without_an_aur_helper_or_terminal() {
    let arch = linux(Family::Arch);
    assert_eq!(plan(&EVERYWHERE, &arch), ["AppImage", "pacman", "Flatpak!", "AUR!"]);
    let mut no_terminal = linux(Family::Arch);
    no_terminal.aur_helper = Some("paru".into());
    no_terminal.terminal = None;
    let aur = find(&EVERYWHERE, &no_terminal, Method::Aur);
    assert_eq!((aur.label.as_str(), aur.available), ("AUR (paru)", false));
    assert_eq!(aur.command.as_deref(), Some("paru -S --needed pcsx2-bin"));
}

#[test]
fn ubuntu_with_flatpak_and_flathub() {
    let ubuntu = with_flathub(linux(Family::Debian), Some(Flathub::System));
    assert_eq!(plan(&EVERYWHERE, &ubuntu), ["AppImage", "Flatpak", "apt"]);
    let flatpak = find(&EVERYWHERE, &ubuntu, Method::Flatpak);
    assert_eq!(flatpak.command.as_deref(), Some("flatpak install flathub net.pcsx2.PCSX2"));
    assert_eq!(flatpak.action, Action::Flatpak { app: "net.pcsx2.PCSX2".into(), remote: Remote::System });
    let apt = find(&EVERYWHERE, &ubuntu, Method::Apt);
    assert_eq!(apt.command.as_deref(), Some("sudo apt install pcsx2"));
}

#[test]
fn ubuntu_with_flatpak_but_no_flathub_adds_it_for_the_user() {
    let ubuntu = with_flathub(linux(Family::Debian), None);
    let flatpak = find(&EVERYWHERE, &ubuntu, Method::Flatpak);
    assert!(flatpak.available);
    assert_eq!(flatpak.action, Action::Flatpak { app: "net.pcsx2.PCSX2".into(), remote: Remote::AddForUser });
    assert!(flatpak.command.unwrap().starts_with("flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/"));
    let user = with_flathub(linux(Family::Debian), Some(Flathub::User));
    assert_eq!(find(&EVERYWHERE, &user, Method::Flatpak).command.as_deref(), Some("flatpak install --user flathub net.pcsx2.PCSX2"));
}

#[test]
fn fedora_and_opensuse_use_their_own_package_managers() {
    let fedora = with_flathub(linux(Family::Fedora), Some(Flathub::System));
    assert_eq!(plan(&EVERYWHERE, &fedora), ["AppImage", "Flatpak", "dnf"]);
    assert_eq!(find(&EVERYWHERE, &fedora, Method::Dnf).command.as_deref(), Some("sudo dnf install pcsx2"));
    let suse = linux(Family::Suse);
    assert_eq!(plan(&EVERYWHERE, &suse), ["AppImage", "zypper", "Flatpak!"]);
    let mut no_pkexec = linux(Family::Suse);
    no_pkexec.pkexec = None;
    assert_eq!(plan(&EVERYWHERE, &no_pkexec), ["AppImage", "Flatpak!", "zypper!"]);
}

#[test]
fn image_based_systems_steamos_nixos_and_unknown_ones_get_no_system_package() {
    for family in [Family::Atomic, Family::SteamOs, Family::Unknown, Family::Gentoo] {
        let s = with_flathub(linux(family), Some(Flathub::System));
        assert_eq!(plan(&EVERYWHERE, &s), ["AppImage", "Flatpak"], "{family:?}");
    }
    assert_eq!(plan(&EVERYWHERE, &with_flathub(linux(Family::Nix), Some(Flathub::System))), ["Flatpak"]);
    assert_eq!(plan(&EVERYWHERE, &linux(Family::Unknown)), ["AppImage", "Flatpak!"]);
}

#[test]
fn inside_heronites_flatpak() {
    let mut s = with_flathub(linux(Family::Flatpak), Some(Flathub::System));
    s.in_flatpak = true;
    s.pkexec = None;
    s.terminal = None;
    assert_eq!(plan(&EVERYWHERE, &s), ["AppImage", "Flatpak"]);
}

#[test]
fn linux_on_arm_downloads_nothing() {
    let mut s = with_flathub(linux(Family::Debian), Some(Flathub::System));
    s.runs_x86_64 = false;
    assert_eq!(plan(&EVERYWHERE, &s), ["Flatpak", "apt"]);
}

#[test]
fn without_fuse_the_appimage_comes_after_the_others_with_a_note() {
    let mut s = with_flathub(linux(Family::Debian), Some(Flathub::System));
    s.fuse = false;
    assert_eq!(plan(&EVERYWHERE, &s), ["Flatpak", "apt", "AppImage"]);
    let appimage = find(&EVERYWHERE, &s, Method::Download);
    assert!(appimage.available && appimage.detail.contains("FUSE"), "{}", appimage.detail);
    // Still before what cannot run at all.
    let mut no_flatpak = linux(Family::Arch);
    no_flatpak.fuse = false;
    assert_eq!(plan(&EVERYWHERE, &no_flatpak), ["pacman", "AppImage", "Flatpak!", "AUR!"]);
}

#[test]
fn a_linux_archive_is_an_official_build() {
    let tarball = Sources {
        linux: Some(Download {
            repo: "owner/emu",
            channel: Channel::Newest,
            asset: Asset { suffix: ".tar.xz", all: &[], none: &[] },
            package: Package::Archive { exe: "emu" },
        }),
        ..EVERYWHERE
    };
    let o = find(&tarball, &linux(Family::Arch), Method::Download);
    assert_eq!(o.label, "Official build");
    assert_eq!(o.command.as_deref(), Some("https://github.com/owner/emu/releases"));
}

#[test]
fn windows_with_winget_and_scoop() {
    let s = System {
        os: Os::Windows,
        runs_x86_64: true,
        winget: Some("winget".into()),
        scoop: Some(r"C:\Users\u\scoop\shims\scoop.cmd".into()),
        seven_zip: true,
        // Linux facts are ignored on Windows.
        family: Family::Arch,
        flatpak: Some(FlatpakFacts { flathub: Some(Flathub::System) }),
        ..Default::default()
    };
    assert_eq!(plan(&EVERYWHERE, &s), ["Portable", "winget", "Scoop"]);
    let winget = find(&EVERYWHERE, &s, Method::Winget);
    assert_eq!(winget.command.as_deref(), Some("winget install --id PCSX2Team.PCSX2 -e"));
    let scoop = find(&EVERYWHERE, &s, Method::Scoop);
    assert_eq!(scoop.command.as_deref(), Some("scoop bucket add games; scoop install games/pcsx2"));
    assert_eq!(
        scoop.action,
        Action::Scoop { program: r"C:\Users\u\scoop\shims\scoop.cmd".into(), bucket: "games".into(), app: "pcsx2".into() }
    );
}

#[test]
fn windows_with_nothing_but_a_zip_download() {
    let s = System { os: Os::Windows, runs_x86_64: true, ..Default::default() };
    let zip_only = Sources { windows: Some(ZIP), ..EVERYWHERE };
    assert_eq!(plan(&zip_only, &s), ["Portable", "winget!", "Scoop!"]);
    assert_eq!(find(&zip_only, &s, Method::Download).command.as_deref(), Some("https://github.com/owner/emu/releases/tag/continuous"));
}

#[test]
fn windows_with_a_7z_download_and_nothing_to_unpack_it() {
    let s = System { os: Os::Windows, runs_x86_64: true, winget: Some("winget".into()), ..Default::default() };
    assert_eq!(plan(&EVERYWHERE, &s), ["winget", "Portable!", "Scoop!"]);
    let portable = find(&EVERYWHERE, &s, Method::Download);
    assert!(portable.unavailable.unwrap().contains("7-Zip"));
}

#[test]
fn an_emulator_without_sources_offers_nothing() {
    assert!(options("custom", &linux(Family::Arch)).is_empty());
    let none = Sources {
        id: "x",
        flatpak: None,
        pacman: None,
        aur: None,
        apt: None,
        dnf: None,
        zypper: None,
        winget: None,
        scoop: None,
        linux: None,
        windows: None,
    };
    assert!(options_for(&none, &linux(Family::Arch)).is_empty());
    assert!(options_for(&none, &System { os: Os::Windows, ..Default::default() }).is_empty());
}
