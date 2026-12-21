use std::path::{Path, PathBuf};

/// A mounted filesystem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub point: PathBuf,
    pub fs: String,
    /// `/dev/nvme0n1p2`, `/dev/mapper/root`... (Windows: `\\?\Volume{…}\`).
    pub source: String,
    /// The name it was given (Windows: `Windows`, `Games`); empty on Linux.
    pub label: String,
}

/// A disk (one device) and its space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    /// The shortest mount point of the device (`/` before `/home`).
    pub mount: PathBuf,
    pub fs: String,
    pub source: String,
    /// See [`Mount::label`].
    pub label: String,
    pub total: u64,
    /// Free for an ordinary user (`f_bavail`).
    pub free: u64,
}

impl Disk {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }

    /// What it is called: its mount point (`/`, `/mnt/games`); on Windows
    /// as File Explorer names a drive, by its label: `Games (D:)`. The
    /// system drive without one is `Windows (C:)`, another one just `E:`.
    pub fn name(&self) -> String {
        explorer_name(&self.mount, &self.label)
    }
}

/// [`Disk::name`] of the disk mounted at `point` with `label`.
fn explorer_name(point: &Path, label: &str) -> String {
    let point = point.display().to_string();
    if !cfg!(windows) {
        return point;
    }
    // `C:\` is `C:`; a mounted folder keeps its path.
    let point = if point.len() == 3 && point.ends_with(":\\") { point[..2].to_string() } else { point };
    let system = std::env::var("SystemDrive").is_ok_and(|s| s.eq_ignore_ascii_case(&point));
    match label {
        "" if system => format!("Windows ({point})"),
        "" => point,
        label => format!("{label} ({point})"),
    }
}

/// A drive a file picker browses from: a drive letter on Windows, the root
/// or a disk mounted for the user on Linux.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    pub root: PathBuf,
    /// As File Explorer names it on Windows (`Games (E:)`); on Linux the
    /// mount point's last part (`SDCARD`), "File system" for `/`.
    pub name: String,
    /// Where it is when the name does not say (Linux: `/run/media/deck/SDCARD`).
    pub detail: Option<String>,
    /// Total and free bytes; `None` when unknown. A network drive is not
    /// asked: a server that is away keeps the call waiting.
    pub space: Option<(u64, u64)>,
}

/// File systems on another computer (see [`Drive::space`]).
#[cfg_attr(windows, allow(dead_code))]
const NETWORK: [&str; 10] = ["nfs", "nfs4", "cifs", "smb3", "smbfs", "ncpfs", "afs", "ceph", "9p", "coda"];

/// The drives a file picker offers, in order: Windows' drive letters; on
/// Linux `/`, then the disks mounted under `/mnt`, `/media`, `/run/media`
/// or inside the home folder (a Steam Deck's SD card, a second SSD). Asks
/// each disk its space: call it off the UI thread.
pub fn drives() -> Vec<Drive> {
    #[cfg(windows)]
    {
        heronite_platform::disks::letter_drives()
            .into_iter()
            .map(|d| Drive {
                name: explorer_name(&d.root, &d.label),
                detail: None,
                space: if d.network { None } else { space(&d.root) },
                root: d.root,
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        let home = dirs::home_dir();
        user_mounts(&mounts(), home.as_deref())
            .into_iter()
            .map(|(root, network)| {
                let name = match root.file_name() {
                    Some(n) => n.to_string_lossy().into_owned(),
                    None => heronite_i18n::tr!("File system").to_string(),
                };
                Drive { name, detail: Some(root.display().to_string()), space: if network { None } else { space(&root) }, root }
            })
            .collect()
    }
}

/// `/` and the points of `mounts` a user's disks are at, with whether each is
/// on the network: under `/mnt`, `/media` or `/run/media`, or inside `home`
/// (not in a hidden folder: Flatpak mounts its app data there). Each point
/// once, `/` first, the rest by path.
#[cfg_attr(windows, allow(dead_code))]
fn user_mounts(mounts: &[Mount], home: Option<&Path>) -> Vec<(PathBuf, bool)> {
    let network = |m: &Mount| NETWORK.contains(&m.fs.as_str());
    let hidden_below = |p: &Path, base: &Path| {
        p.strip_prefix(base).is_ok_and(|rest| rest.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')))
    };
    let root = Path::new("/");
    let home = home.filter(|h| *h != root);
    let shown = |p: &Path| {
        let under = |base: &Path| p.starts_with(base) && !hidden_below(p, base);
        ["/mnt", "/media", "/run/media"].iter().any(|b| under(Path::new(b))) || home.is_some_and(|h| p != h && under(h))
    };
    let mut found: Vec<(PathBuf, bool)> = Vec::new();
    for m in mounts.iter().filter(|m| shown(&m.point)) {
        if !found.iter().any(|(p, _)| *p == m.point) {
            found.push((m.point.clone(), network(m)));
        }
    }
    found.sort();
    let root_network = mounts.iter().rev().find(|m| m.point == root).is_some_and(network);
    std::iter::once((root.to_path_buf(), root_network)).chain(found).collect()
}

#[cfg_attr(windows, allow(dead_code))]
const PSEUDO: [&str; 22] = [
    "proc",
    "sysfs",
    "tmpfs",
    "devtmpfs",
    "devpts",
    "cgroup",
    "cgroup2",
    "mqueue",
    "debugfs",
    "tracefs",
    "securityfs",
    "pstore",
    "efivarfs",
    "bpf",
    "configfs",
    "fusectl",
    "hugetlbfs",
    "autofs",
    "binfmt_misc",
    "ramfs",
    "nsfs",
    "overlay",
];

/// The real filesystems mounted now.
pub fn mounts() -> Vec<Mount> {
    #[cfg(windows)]
    {
        heronite_platform::disks::volumes()
            .into_iter()
            .flat_map(|v| {
                let mounts = v.mount_points.iter();
                mounts
                    .map(|point| Mount { point: point.clone(), fs: v.fs.clone(), source: v.id.clone(), label: v.label.clone() })
                    .collect::<Vec<_>>()
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string("/proc/self/mountinfo").map(|t| parse_mountinfo(&t)).unwrap_or_default()
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn parse_mountinfo(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let (left, right) = line.split_once(" - ")?;
            let point = left.split(' ').nth(4)?;
            let mut right = right.split(' ');
            let fs = right.next()?;
            let source = right.next()?;
            let pseudo = PSEUDO.contains(&fs) || fs.starts_with("fuse.") || fs == "squashfs";
            (!pseudo).then(|| Mount {
                point: PathBuf::from(unescape(point)),
                fs: fs.to_string(),
                source: unescape(source),
                label: String::new(),
            })
        })
        .collect()
}

#[cfg_attr(windows, allow(dead_code))]
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && b.get(i + 1..i + 4).is_some_and(|d| d.iter().all(|c| (b'0'..=b'7').contains(c))) {
            let v = (b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0');
            out.push(v);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn mount_of<'a>(mounts: &'a [Mount], path: &Path) -> Option<&'a Mount> {
    let real = path.ancestors().find_map(|p| heronite_platform::disks::canonical(p).ok())?;
    mounts.iter().filter(|m| real.starts_with(&m.point)).max_by_key(|m| m.point.as_os_str().len())
}

/// Index of `path`'s disk in `disks`, adding the disk the first time.
pub fn locate(mounts: &[Mount], path: &Path, disks: &mut Vec<Disk>) -> Option<usize> {
    let mount = mount_of(mounts, path)?;
    if let Some(i) = disks.iter().position(|d| d.source == mount.source && d.fs == mount.fs) {
        return Some(i);
    }
    // The device's shortest mount names it (a drive letter before a folder).
    let point = mounts
        .iter()
        .filter(|m| m.source == mount.source && m.fs == mount.fs)
        .map(|m| m.point.clone())
        .min_by_key(|p| p.as_os_str().len())
        .unwrap_or_else(|| mount.point.clone());
    let (total, free) = space(&mount.point)?;
    disks.push(Disk { mount: point, fs: mount.fs.clone(), source: mount.source.clone(), label: mount.label.clone(), total, free });
    Some(disks.len() - 1)
}

fn space(path: &Path) -> Option<(u64, u64)> {
    heronite_platform::fs::disk_space(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mount(point: PathBuf, source: &str) -> Mount {
        Mount { point, fs: "btrfs".into(), source: source.into(), label: String::new() }
    }

    #[test]
    fn a_device_mounted_twice_is_one_disk() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let root = heronite_platform::disks::canonical(dir.path()).unwrap();
        let top = root.ancestors().last().unwrap().to_path_buf();
        let mounts = vec![mount(top.clone(), "x"), mount(root.join("a"), "y"), mount(root.join("b"), "y")];
        let mut disks = Vec::new();
        let ia = locate(&mounts, &a.join("not/made/yet"), &mut disks).unwrap();
        let ib = locate(&mounts, &b, &mut disks).unwrap();
        assert_eq!(ia, ib);
        assert_eq!(disks.len(), 1);
        assert_eq!(disks[0].mount, root.join("a"));
        let other = locate(&mounts, &top, &mut disks).unwrap();
        assert_ne!(other, ia);
    }

    #[test]
    fn a_picker_offers_the_root_and_the_users_disks() {
        let m = |point: &str, fs: &str| Mount { point: PathBuf::from(point), fs: fs.into(), source: String::new(), label: String::new() };
        let mounts = [
            m("/", "btrfs"),
            m("/home", "btrfs"),
            m("/boot/efi", "vfat"),
            m("/var/log", "btrfs"),
            m("/run/media/deck/SDCARD", "ext4"),
            m("/mnt/nas", "nfs4"),
            m("/media/user/Windows", "fuseblk"),
            m("/home/deck/Games", "ext4"),
            m("/home/deck/.var/app/app.heronite.Heronite", "btrfs"),
            m("/mnt/.snapshots", "btrfs"),
            m("/mnt/nas", "nfs4"),
            m("/home/deck", "btrfs"),
        ];
        let found = user_mounts(&mounts, Some(Path::new("/home/deck")));
        let want: Vec<(PathBuf, bool)> = [
            ("/", false),
            ("/home/deck/Games", false),
            ("/media/user/Windows", false),
            ("/mnt/nas", true),
            ("/run/media/deck/SDCARD", false),
        ]
        .iter()
        .map(|(p, n)| (PathBuf::from(p), *n))
        .collect();
        assert_eq!(found, want);
        // The root comes first even unlisted (a container), and a home at `/` does not take every mount.
        assert_eq!(user_mounts(&[m("/srv", "ext4")], Some(Path::new("/"))), vec![(PathBuf::from("/"), false)]);
    }

    #[cfg(windows)]
    #[test]
    fn every_letter_drive_is_offered_under_its_explorer_name() {
        let system = std::env::var("SystemDrive").unwrap();
        let drives = drives();
        let c = drives.iter().find(|d| d.root == Path::new(&format!("{system}\\"))).unwrap_or_else(|| panic!("{drives:?}"));
        assert!(c.name.contains(&system), "{c:?}");
        let (total, free) = c.space.unwrap();
        assert!(total > 0 && free <= total, "{c:?}");
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_on_the_disk_it_points_to() {
        let dir = tempfile::tempdir().unwrap();
        let (games, other) = (dir.path().join("games"), dir.path().join("other"));
        std::fs::create_dir_all(&games).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let link = dir.path().join("link");
        let out = std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(&link).arg(&other).output().unwrap();
        assert!(out.status.success());
        let root = heronite_platform::disks::canonical(dir.path()).unwrap();
        let mounts = vec![mount(root.ancestors().last().unwrap().to_path_buf(), "c"), mount(root.join("other"), "d")];
        let mut disks = Vec::new();
        let i = locate(&mounts, &link.join("Game"), &mut disks).unwrap();
        assert_eq!(disks[i].source, "d");
        let j = locate(&mounts, &games, &mut disks).unwrap();
        assert_eq!(disks[j].source, "c");
    }
}
