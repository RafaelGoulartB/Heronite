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
        let point = self.mount.display().to_string();
        if !cfg!(windows) {
            return point;
        }
        // `C:\` is `C:`; a mounted folder keeps its path.
        let point = if point.len() == 3 && point.ends_with(":\\") { point[..2].to_string() } else { point };
        let system = std::env::var("SystemDrive").is_ok_and(|s| s.eq_ignore_ascii_case(&point));
        match self.label.as_str() {
            "" if system => format!("Windows ({point})"),
            "" => point,
            label => format!("{label} ({point})"),
        }
    }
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
