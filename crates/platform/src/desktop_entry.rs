//! The `.desktop` files a Linux desktop fills its menu from: what each one
//! names and the command it runs (the freedesktop Desktop Entry
//! Specification). Flatpak and Snap export theirs too.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What a `.desktop` file says of a program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopEntry {
    pub path: PathBuf,
    /// In the user's language.
    pub name: String,
    pub comment: String,
    /// The `Exec` line, unescaped but not split ([`Self::argv`]).
    pub exec: String,
    /// A name of the icon theme, or a path.
    pub icon: String,
    pub working_dir: Option<String>,
    pub categories: Vec<String>,
    /// It runs in a terminal.
    pub terminal: bool,
    /// The menu leaves it out (`NoDisplay`, `Hidden`).
    pub hidden: bool,
}

impl DesktopEntry {
    /// Reads the text of the file `path`; `None` when it is not a program's
    /// entry. `langs`: the user's languages, best first (`pt_BR`, `pt`).
    pub fn parse(path: &Path, text: &str, langs: &[String]) -> Option<Self> {
        let mut entry = Self { path: path.to_path_buf(), ..Default::default() };
        let (mut kind, mut inside) = (String::new(), false);
        // How good the language of the name and comment found so far is (lower is better).
        let (mut name_rank, mut comment_rank) = (usize::MAX, usize::MAX);
        for line in text.lines().map(str::trim) {
            if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                inside = section == "Desktop Entry";
                continue;
            }
            let Some((key, value)) = line.split_once('=').filter(|_| inside && !line.starts_with('#')) else { continue };
            let (key, value) = (key.trim(), unescape(value.trim()));
            let (base, lang) = match key.split_once('[') {
                Some((base, lang)) => (base, Some(lang.trim_end_matches(']'))),
                None => (key, None),
            };
            // `en@shaw` is English in another script: not what `en` asks for.
            let rank = match lang {
                None => Some(langs.len()),
                Some(l) => langs.iter().position(|w| w == l.split('.').next().unwrap_or(l)),
            };
            match base {
                "Name" if rank.is_some_and(|r| r < name_rank) => {
                    name_rank = rank.unwrap_or(usize::MAX);
                    entry.name = value;
                }
                "Comment" if rank.is_some_and(|r| r < comment_rank) => {
                    comment_rank = rank.unwrap_or(usize::MAX);
                    entry.comment = value;
                }
                "Type" => kind = value,
                "Exec" => entry.exec = value,
                "Icon" if lang.is_none() => entry.icon = value,
                "Path" => entry.working_dir = Some(value).filter(|v| !v.is_empty()),
                "Categories" => entry.categories = value.split(';').map(str::trim).filter(|c| !c.is_empty()).map(str::to_owned).collect(),
                "Terminal" => entry.terminal = value == "true",
                "NoDisplay" | "Hidden" => entry.hidden |= value == "true",
                _ => {}
            }
        }
        (kind == "Application" && !entry.name.is_empty() && !entry.exec.is_empty()).then_some(entry)
    }

    /// The command of the `Exec` line with nothing to open: the program and
    /// its arguments. `None` when the line is not one.
    pub fn argv(&self) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for (word, quoted) in split_exec(&self.exec)? {
            // A field code never stands inside quotes.
            match word.as_str() {
                "%i" if !quoted => {
                    if !self.icon.is_empty() {
                        out.extend(["--icon".to_string(), self.icon.clone()]);
                    }
                }
                w if !quoted && w.len() == 2 && w.starts_with('%') && !matches!(w, "%%" | "%c" | "%k") => {}
                w => out.push(self.expand(w)),
            }
        }
        out.first().is_some_and(|p| !p.is_empty()).then_some(out)
    }

    fn expand(&self, word: &str) -> String {
        let mut out = String::with_capacity(word.len());
        let mut chars = word.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('%') => out.push('%'),
                Some('c') => out.push_str(&self.name),
                Some('k') => out.push_str(&self.path.to_string_lossy()),
                // The files and addresses to open: none.
                _ => {}
            }
        }
        out
    }
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            // Not an escape of a value: the `Exec` line's own (`\"`).
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

/// The words of an `Exec` line, and whether any of each was in quotes.
fn split_exec(line: &str) -> Option<Vec<(String, bool)>> {
    let mut out = Vec::new();
    let mut word: Option<(String, bool)> = None;
    let mut chars = line.chars();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_with(Default::default).1 = true;
            }
            '\\' => word.get_or_insert_with(Default::default).0.push(chars.next()?),
            c if c.is_whitespace() && !quoted => out.extend(word.take()),
            c => word.get_or_insert_with(Default::default).0.push(c),
        }
    }
    out.extend(word);
    (!quoted).then_some(out)
}

/// The languages of the user as `.desktop` files name them, best first:
/// `pt_BR`, `pt`.
pub fn languages() -> Vec<String> {
    let name = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()));
    languages_of(&name.unwrap_or_default())
}

fn languages_of(locale: &str) -> Vec<String> {
    let full = locale.split(['.', '@']).next().unwrap_or_default().trim();
    if matches!(full, "" | "C" | "POSIX") {
        return Vec::new();
    }
    let mut out = vec![full.to_string()];
    if let Some((lang, _)) = full.split_once('_') {
        out.push(lang.to_string());
    }
    out
}

/// The `share` folders whose `applications` and `icons` the desktop reads,
/// the ones that win first. A missing one is the reader's to skip.
pub fn share_dirs() -> Vec<PathBuf> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let home = var("HOME").map(PathBuf::from);
    // An AppImage puts its own folder in front of the system's.
    let own = var("APPDIR").map(PathBuf::from);
    share_dirs_of(home.as_deref(), var("XDG_DATA_HOME").as_deref(), var("XDG_DATA_DIRS").as_deref(), var("USER").as_deref())
        .into_iter()
        .filter(|d| own.as_ref().is_none_or(|own| !d.starts_with(own)))
        .collect()
}

fn share_dirs_of(home: Option<&Path>, data_home: Option<&str>, data_dirs: Option<&str>, user: Option<&str>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    out.extend(data_home.map(PathBuf::from).or_else(|| home.map(|h| h.join(".local/share"))));
    out.extend(data_dirs.unwrap_or("/usr/local/share:/usr/share").split(':').filter(|d| d.starts_with('/')).map(PathBuf::from));
    // Not every session adds these to `XDG_DATA_DIRS`.
    out.extend(home.map(|h| h.join(".local/share/flatpak/exports/share")));
    out.extend(home.map(|h| h.join(".nix-profile/share")));
    out.extend(user.map(|u| PathBuf::from(format!("/etc/profiles/per-user/{u}/share"))));
    out.extend(
        ["/var/lib/flatpak/exports/share", "/var/lib/snapd/desktop", "/run/current-system/sw/share", "/usr/local/share", "/usr/share"]
            .map(PathBuf::from),
    );
    let mut seen = std::collections::HashSet::new();
    out.retain(|d| seen.insert(d.to_string_lossy().trim_end_matches('/').to_string()));
    out
}

/// The first of `files` the host has, and what it holds. Inside Heronite's
/// own Flatpak the host reads it: the sandbox has another `/usr`.
pub fn read_first(files: &[PathBuf]) -> Option<(PathBuf, Vec<u8>)> {
    if !crate::flatpak::active() {
        return files.iter().find_map(|f| std::fs::read(f).ok().map(|b| (f.clone(), b)));
    }
    const SCRIPT: &str = r#"for f; do if [ -r "$f" ] && [ -f "$f" ]; then printf '%s\n' "$f"; exec cat "$f"; fi; done; exit 1"#;
    let mut cmd = Command::new("sh");
    cmd.args(["-c", SCRIPT, "sh"]).args(files);
    let out = crate::flatpak::host(cmd).output().ok().filter(|o| o.status.success())?;
    let end = out.stdout.iter().position(|b| *b == b'\n')?;
    Some((PathBuf::from(String::from_utf8_lossy(&out.stdout[..end]).into_owned()), out.stdout[end + 1..].to_vec()))
}

/// Reads the entry `path` as the host has it now.
pub fn read(path: &Path) -> Option<DesktopEntry> {
    let (_, bytes) = read_first(&[path.to_path_buf()])?;
    DesktopEntry::parse(path, &String::from_utf8_lossy(&bytes), &languages())
}

/// The program the desktop opens `scheme:` links with. Runs `xdg-mime`.
pub fn link_handler(scheme: &str) -> Option<DesktopEntry> {
    let mut cmd = Command::new("xdg-mime");
    cmd.args(["query", "default", &format!("x-scheme-handler/{scheme}")]);
    let out = crate::flatpak::host(cmd).output().ok()?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !id.ends_with(".desktop") || id.contains('/') {
        return None;
    }
    // The user's own entries are not where the variables of a sandbox say.
    let host = crate::flatpak::active().then(|| crate::flatpak::host_xdg("XDG_DATA_HOME", ".local/share")).flatten();
    let files: Vec<PathBuf> = host.into_iter().chain(share_dirs()).map(|d| d.join("applications").join(&id)).collect();
    let (path, bytes) = read_first(&files)?;
    DesktopEntry::parse(&path, &String::from_utf8_lossy(&bytes), &languages())
}

/// Every program's entry of this computer, hidden ones included. An entry
/// takes the place of the ones with its name in the folders after it.
pub fn installed() -> Vec<DesktopEntry> {
    let langs = languages();
    let dirs: Vec<PathBuf> = share_dirs().into_iter().map(|d| d.join("applications")).collect();
    let files = if crate::flatpak::active() { host_files(&dirs) } else { dirs.iter().flat_map(|d| local_files(d)).collect() };
    let mut seen = std::collections::HashSet::new();
    files
        .into_iter()
        .filter(|(id, _, _)| seen.insert(id.clone()))
        .filter_map(|(_, path, text)| DesktopEntry::parse(&path, &text, &langs))
        .collect()
}

/// The entries under `dir`: the id (the path in it, `/` as `-`), the file and its text.
fn local_files(dir: &Path) -> Vec<(String, PathBuf, String)> {
    fn visit(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, PathBuf, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                if depth < 4 {
                    visit(root, &path, depth + 1, out);
                }
            } else if path.extension().is_some_and(|e| e == "desktop") {
                let Ok(bytes) = std::fs::read(&path) else { continue };
                out.push((entry_id(root, &path), path, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
    }
    let mut out = Vec::new();
    visit(dir, dir, 0, &mut out);
    out
}

fn entry_id(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace(['/', '\\'], "-")
}

/// [`local_files`] of `dirs`, read by the host in one go.
fn host_files(dirs: &[PathBuf]) -> Vec<(String, PathBuf, String)> {
    const SCRIPT: &str = r#"for d; do [ -d "$d" ] && find -L "$d" -maxdepth 5 -type f -name '*.desktop' -exec sh -c 'for f; do printf "\036%s\037%s\n" "$0" "$f"; cat "$f"; done' "$d" {} +; done; exit 0"#;
    let mut cmd = Command::new("sh");
    cmd.args(["-c", SCRIPT, "sh"]).args(dirs);
    match crate::flatpak::host(cmd).output() {
        Ok(out) => split_host_files(&String::from_utf8_lossy(&out.stdout)),
        Err(e) => {
            log::warn!("reading the host's programs: {e}");
            Vec::new()
        }
    }
}

fn split_host_files(text: &str) -> Vec<(String, PathBuf, String)> {
    text.split('\u{1e}')
        .filter_map(|part| {
            let (head, body) = part.split_once('\n')?;
            let (root, path) = head.split_once('\u{1f}')?;
            let path = PathBuf::from(path);
            Some((entry_id(Path::new(root), &path), path, body.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OBS: &str = "[Desktop Entry]\nVersion=1.0\nName=OBS Studio\nName[pt_BR]=Estúdio OBS\nName[de]=OBS auf Deutsch\nComment=Free\nExec=/usr/bin/flatpak run --branch=stable --command=obs --file-forwarding com.obsproject.Studio @@u %U @@\nIcon=com.obsproject.Studio\nTerminal=false\nType=Application\nCategories=AudioVideo;Recorder;\n\n[Desktop Action new]\nName=New window\nExec=other\n";

    fn parse(text: &str) -> Option<DesktopEntry> {
        DesktopEntry::parse(Path::new("/usr/share/applications/x.desktop"), text, &languages_of("pt_BR.UTF-8"))
    }

    #[test]
    fn reads_the_entry_in_the_users_language_and_leaves_its_actions_alone() {
        let e = parse(OBS).unwrap();
        assert_eq!(e.name, "Estúdio OBS");
        assert_eq!(e.icon, "com.obsproject.Studio");
        assert_eq!(e.categories, ["AudioVideo", "Recorder"]);
        assert!(!e.terminal && !e.hidden);
        let english = DesktopEntry::parse(Path::new("/x.desktop"), OBS, &[]).unwrap();
        assert_eq!(english.name, "OBS Studio");
        let shavian = "[Desktop Entry]\nType=Application\nName=Disks\nName[en@shaw]=\u{10465}\nExec=disks\n";
        let disks = DesktopEntry::parse(Path::new("/x.desktop"), shavian, &languages_of("en_US.UTF-8")).unwrap();
        assert_eq!(disks.name, "Disks", "another script of the language");
    }

    #[test]
    fn links_and_entries_that_run_nothing_are_not_programs() {
        assert!(parse("[Desktop Entry]\nType=Link\nName=Site\nURL=https://example.com\n").is_none());
        assert!(parse("[Desktop Entry]\nType=Application\nName=Nothing\n").is_none());
        assert!(parse("[Desktop Entry]\nType=Application\nName=A\nExec=a\nNoDisplay=true\n").unwrap().hidden);
    }

    #[test]
    fn the_command_has_no_field_codes() {
        let argv = |exec: &str| parse(&format!("[Desktop Entry]\nType=Application\nName=My App\nIcon=ic\nExec={exec}\n")).unwrap().argv();
        assert_eq!(
            parse(OBS).unwrap().argv().unwrap(),
            ["/usr/bin/flatpak", "run", "--branch=stable", "--command=obs", "--file-forwarding", "com.obsproject.Studio", "@@u", "@@"]
        );
        assert_eq!(argv("app %F --x=%f 100%%").unwrap(), ["app", "--x=", "100%"]);
        assert_eq!(argv("app %i --title %c").unwrap(), ["app", "--icon", "ic", "--title", "My App"]);
        assert_eq!(argv(r#""/opt/My App/run" --name "a \\"b\\" \\$c""#).unwrap(), ["/opt/My App/run", "--name", r#"a "b" $c"#]);
        assert_eq!(argv(r#"env A=1 app "" "#).unwrap(), ["env", "A=1", "app", ""]);
        assert_eq!(argv(r#""never closed"#), None);
    }

    #[test]
    fn the_folders_of_flatpak_snap_and_the_system_come_after_the_users() {
        let dirs = share_dirs_of(Some(Path::new("/home/u")), None, Some("/usr/share/:/opt/share"), Some("u"));
        let text: Vec<String> = dirs.iter().map(|d| d.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(&text[..3], ["/home/u/.local/share", "/usr/share/", "/opt/share"]);
        assert!(text.contains(&"/var/lib/flatpak/exports/share".to_string()) && text.contains(&"/var/lib/snapd/desktop".to_string()));
        assert_eq!(text.iter().filter(|d| d.trim_end_matches('/') == "/usr/share").count(), 1);
    }

    #[test]
    fn an_entry_in_a_folder_is_named_with_dashes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("kde")).unwrap();
        std::fs::write(dir.path().join("kde/app.desktop"), OBS).unwrap();
        std::fs::write(dir.path().join("readme.txt"), "no").unwrap();
        let files = local_files(dir.path());
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "kde-app.desktop");
    }

    #[test]
    fn what_the_host_printed_is_split_back_into_files() {
        let text = "\u{1e}/usr/share/applications\u{1f}/usr/share/applications/kde/a.desktop\n[Desktop Entry]\nName=A\n\u{1e}/x\u{1f}/x/b.desktop\nB";
        let files = split_host_files(text);
        assert_eq!(files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["kde-a.desktop", "b.desktop"]);
        assert_eq!(files[0].2, "[Desktop Entry]\nName=A\n");
    }
}
