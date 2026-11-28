//! A theme from a Git repository's address, the one its page shows
//! (GitHub, GitLab, Codeberg, Bitbucket, or a server like them):
//!
//! - [`RepoAddress::parse`] reads what the user pasted: the repository, and
//!   the branch and folder when the address points into it
//!   (`…/tree/main/themes/nord`, `…/-/tree/…`, `…/src/branch/…`);
//! - [`ThemeLists::fetch_repo`] downloads the zip the host makes of that
//!   branch (the default one when none is named; `https` only, public
//!   addresses only, [`MAX_REPO_ARCHIVE`] at most) and takes the theme out
//!   of it: the folder with the `theme.toml` (the one the address points
//!   to, the top of the repository, or the only one), and in it only the
//!   files a theme may have ([`package::cap`]). The rest of the repository
//!   (its README's pictures, its CI, other folders) is left out.
//!
//! What comes out is written to a folder of the cache and then read and
//! checked as any package is ([`package::read`]); the user confirms it
//! before anything is installed. Nothing is run, and no `git` is needed.
//!
//! Blocking (network, files): call it from a worker thread.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use heronite_data::paths::DataPaths;
use heronite_package::archive::{self, zip_parts};
use heronite_package::id::is_windows_reserved;

use crate::lists::{get_following, ListError, ThemeLists};
use crate::package::{self, MANIFEST, MAX_FILES, MAX_TOTAL};
use crate::ThemeError;

/// The largest repository zip downloaded.
pub const MAX_REPO_ARCHIVE: u64 = 32 * 1024 * 1024;
/// The most entries a repository zip may have.
const MAX_REPO_ENTRIES: usize = 20_000;
/// How deep in the repository a theme's folder is looked for.
const MAX_THEME_DEPTH: usize = 4;
/// The cache folder the theme taken out of a repository is written to.
const COPY_DIR: &str = "repository";
/// The most parts of a branch's name tried ([`RepoAddress::splits`]).
const MAX_REF_PARTS: usize = 4;

/// How a host lays out its pages and its zips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forge {
    /// `…/tree/<ref>/<folder>`, zip at `…/archive/<ref>.zip`.
    GitHub,
    /// `…/-/tree/<ref>/<folder>`, zip at `…/-/archive/<ref>/<name>-<ref>.zip`.
    GitLab,
    /// Gitea and Forgejo (Codeberg): `…/src/branch/<ref>/<folder>`, zip at
    /// `…/archive/<ref>.zip`.
    Gitea,
    /// `…/src/<ref>/<folder>`, zip at `…/get/<ref>.zip`.
    Bitbucket,
    /// A server whose kind its address does not tell: both zip addresses
    /// are tried.
    Unknown,
}

/// A repository's address, read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoAddress {
    pub forge: Forge,
    /// `github.com`.
    pub host: String,
    /// `owner/repo` (GitLab: `group/subgroup/repo`).
    pub repo: String,
    /// The branch, tag or commit the address names; `None`: the default branch.
    pub git_ref: Option<String>,
    /// The theme's folder in the repository, `/`-separated; `None`: found.
    pub folder: Option<String>,
    /// The page the address shows, `https`: kept as where the theme came from.
    pub page: String,
}

/// Why a theme could not be taken from a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoError {
    /// Not the address of a repository.
    NotAnAddress,
    /// No answer (offline, DNS, timeout).
    Unreachable(String),
    /// No public repository there (or it is private).
    NotFound,
    /// The host answered with this error.
    Status(u16),
    /// Its zip is over [`MAX_REPO_ARCHIVE`].
    TooLarge,
    /// What came is not a zip.
    NotAnArchive(String),
    /// No `theme.toml` (in the folder named, when one is).
    NoTheme(Option<String>),
    /// More than one theme: their folders. The address must point to one.
    SeveralThemes(Vec<String>),
    /// The theme's files cannot be taken (too large, a link…).
    Theme(ThemeError),
    /// The copy could not be written.
    Io(String),
}

impl std::fmt::Display for RepoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAnAddress => write!(f, "not a repository's address"),
            Self::Unreachable(m) => write!(f, "unreachable: {m}"),
            Self::NotFound => write!(f, "no public repository at this address"),
            Self::Status(s) => write!(f, "the server answered {s}"),
            Self::TooLarge => write!(f, "the repository's zip is larger than {MAX_REPO_ARCHIVE} bytes"),
            Self::NotAnArchive(m) => write!(f, "not a zip: {m}"),
            Self::NoTheme(Some(folder)) => write!(f, "no {MANIFEST} in {folder}/"),
            Self::NoTheme(None) => write!(f, "no {MANIFEST} in the repository"),
            Self::SeveralThemes(folders) => write!(f, "several themes: {}", folders.join(", ")),
            Self::Theme(e) => write!(f, "{e}"),
            Self::Io(m) => write!(f, "{m}"),
        }
    }
}

impl From<ThemeError> for RepoError {
    fn from(e: ThemeError) -> Self {
        Self::Theme(e)
    }
}

impl RepoAddress {
    /// Reads `input`: a repository's page (`https://github.com/owner/repo`,
    /// with or without `https://`, `.git` or a trailing `/`), a folder or a
    /// file in it on a branch (the file's folder is taken), or what `git`
    /// clones over SSH (`git@github.com:owner/repo.git`).
    pub fn parse(input: &str) -> Result<Self, RepoError> {
        let input = input.trim();
        if input.is_empty() || input.chars().any(char::is_whitespace) {
            return Err(RepoError::NotAnAddress);
        }
        // `git@host:owner/repo.git`
        let input = match input.strip_prefix("git@").and_then(|rest| rest.split_once(':')) {
            Some((host, path)) if !host.contains('/') => format!("https://{host}/{path}"),
            _ => input.to_owned(),
        };
        let input = if input.contains("://") { input } else { format!("https://{input}") };
        let url = url::Url::parse(&input).map_err(|_| RepoError::NotAnAddress)?;
        if !matches!(url.scheme(), "https" | "http") || !url.username().is_empty() || url.password().is_some() {
            return Err(RepoError::NotAnAddress);
        }
        let host = url.host_str().filter(|h| h.contains('.')).ok_or(RepoError::NotAnAddress)?.to_ascii_lowercase();
        let host = host.strip_prefix("www.").map(str::to_owned).unwrap_or(host);
        let host = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host,
        };
        let segs: Vec<&str> = url.path_segments().map(|s| s.filter(|p| !p.is_empty()).collect()).unwrap_or_default();
        let named = match host.as_str() {
            "github.com" => Some(Forge::GitHub),
            "gitlab.com" => Some(Forge::GitLab),
            "codeberg.org" => Some(Forge::Gitea),
            "bitbucket.org" => Some(Forge::Bitbucket),
            _ => None,
        };
        // Where the repository's own path ends, and what follows it.
        let (forge, repo_len, rest): (Forge, usize, &[&str]) = if let Some(dash) = segs.iter().position(|s| *s == "-") {
            (named.unwrap_or(Forge::GitLab), dash, &segs[(dash + 1).min(segs.len())..])
        } else {
            let forge = named.unwrap_or(match segs.get(2) {
                Some(&"src") => Forge::Gitea,
                Some(&"tree" | &"blob") => Forge::GitHub,
                _ => Forge::Unknown,
            });
            // GitLab's groups nest: without `/-/`, the whole path is the repository.
            let len = if forge == Forge::GitLab { segs.len() } else { segs.len().min(2) };
            (forge, len, &segs[len..])
        };
        if repo_len < 2 {
            return Err(RepoError::NotAnAddress);
        }
        let mut repo_parts: Vec<String> = segs[..repo_len].iter().map(|s| (*s).to_owned()).collect();
        if let Some(last) = repo_parts.last_mut() {
            if let Some(name) = last.strip_suffix(".git") {
                *last = name.to_owned();
            }
        }
        if repo_parts.iter().any(|p| p.is_empty() || p.starts_with('.')) {
            return Err(RepoError::NotAnAddress);
        }
        // `<kind>/<ref>/<folder or file>`, by forge; a file stands for its folder.
        let (git_ref, path, is_file): (Option<&str>, &[&str], bool) = match (forge, rest) {
            (Forge::GitHub | Forge::GitLab | Forge::Unknown, [kind @ ("tree" | "blob"), r, path @ ..]) => (Some(*r), path, *kind == "blob"),
            (Forge::Gitea | Forge::Unknown, ["src", "branch" | "tag" | "commit", r, path @ ..]) => (Some(*r), path, false),
            (Forge::Bitbucket, ["src", r, path @ ..]) => (Some(*r), path, false),
            (_, []) => (None, &[], false),
            _ => return Err(RepoError::NotAnAddress),
        };
        let mut folder: Vec<&str> = path.to_vec();
        if is_file || folder.last().is_some_and(|f| *f == MANIFEST) {
            folder.pop();
        }
        if folder.iter().any(|p| *p == ".." || *p == ".") {
            return Err(RepoError::NotAnAddress);
        }
        let repo = repo_parts.join("/");
        let folder = (!folder.is_empty()).then(|| folder.join("/"));
        let git_ref = git_ref.filter(|r| !r.is_empty()).map(str::to_owned);
        let mut page = format!("https://{host}/{repo}");
        if let Some(r) = &git_ref {
            let tail = folder.as_deref().map(|f| format!("/{f}")).unwrap_or_default();
            page.push_str(&match forge {
                Forge::GitLab => format!("/-/tree/{r}{tail}"),
                Forge::Gitea => format!("/src/branch/{r}{tail}"),
                Forge::Bitbucket => format!("/src/{r}{tail}"),
                Forge::GitHub | Forge::Unknown => format!("/tree/{r}{tail}"),
            });
        }
        Ok(Self { forge, host, repo, git_ref, folder, page })
    }

    /// `github.com/owner/repo`, and the theme's folder when the address names one.
    pub fn display(&self) -> String {
        match &self.folder {
            Some(f) => format!("{}/{} \u{b7} {f}", self.host, self.repo),
            None => format!("{}/{}", self.host, self.repo),
        }
    }

    /// The ways to read the branch and the folder of its address: a
    /// branch's name may hold `/` (`feat/nord`), which its page does not
    /// tell from the folder, so each split is tried in turn (the shortest
    /// branch first) until the host has that branch.
    pub fn splits(&self) -> Vec<Self> {
        let Some(r) = &self.git_ref else { return vec![self.clone()] };
        let mut tail: Vec<&str> = r.split('/').collect();
        tail.extend(self.folder.iter().flat_map(|f| f.split('/')));
        (1..=tail.len().min(MAX_REF_PARTS))
            .map(|k| Self { git_ref: Some(tail[..k].join("/")), folder: (k < tail.len()).then(|| tail[k..].join("/")), ..self.clone() })
            .collect()
    }

    /// The addresses of the zip of the branch, the likeliest first.
    pub fn archive_urls(&self) -> Vec<String> {
        let r = self.git_ref.as_deref().unwrap_or("HEAD");
        let base = format!("https://{}/{}", self.host, self.repo);
        let name = self.repo.rsplit('/').next().unwrap_or(&self.repo);
        let gitea = format!("{base}/archive/{r}.zip");
        let gitlab = format!("{base}/-/archive/{r}/{name}-{}.zip", r.replace('/', "-"));
        match self.forge {
            Forge::GitHub | Forge::Gitea => vec![gitea],
            Forge::GitLab => vec![gitlab],
            Forge::Bitbucket => vec![format!("{base}/get/{r}.zip")],
            Forge::Unknown => vec![gitea, gitlab],
        }
    }
}

/// A theme taken out of a repository: its files in `dir`, ready to be read
/// as a package.
#[derive(Clone, Debug)]
pub struct RepoTheme {
    pub address: RepoAddress,
    pub dir: PathBuf,
    /// The repository's files in the theme's folder that are not a theme's
    /// (left out).
    pub left_out: usize,
}

impl ThemeLists {
    /// Downloads the repository at `input` (see [`RepoAddress::parse`]) and
    /// writes the theme in it to the cache ([`repo_copy_dir`]), replacing
    /// what an earlier one wrote there.
    pub fn fetch_repo(&self, data: &DataPaths, input: &str) -> Result<RepoTheme, RepoError> {
        let mut address = RepoAddress::parse(input)?;
        let bytes = download(self, &mut address)?;
        let (files, left_out) = theme_files(&bytes, address.folder.as_deref())?;
        let dir = repo_copy_dir(data);
        write_folder(&dir, &files)?;
        Ok(RepoTheme { address, dir, left_out })
    }
}

/// Where [`ThemeLists::fetch_repo`] writes a repository's theme.
pub fn repo_copy_dir(data: &DataPaths) -> PathBuf {
    data.theme_lists_cache_dir().join(COPY_DIR)
}

/// Deletes what [`ThemeLists::fetch_repo`] wrote (once it is installed, or
/// not wanted).
pub fn clear_repo_copy(data: &DataPaths) {
    let dir = repo_copy_dir(data);
    if dir.exists() {
        if let Err(e) = std::fs::remove_dir_all(&dir) {
            log::warn!("removing {}: {e}", dir.display());
        }
    }
}

/// The repository's zip: each split of its address and each of its zip
/// addresses in turn, until one is a zip; `address` becomes the split that
/// was.
fn download(lists: &ThemeLists, address: &mut RepoAddress) -> Result<Vec<u8>, RepoError> {
    let mut last = RepoError::NotFound;
    for split in address.splits() {
        for url in split.archive_urls() {
            match get_following(&lists.http, &url, MAX_REPO_ARCHIVE + 1) {
                Ok(bytes) if bytes.starts_with(b"PK") => {
                    *address = split;
                    return Ok(bytes);
                }
                Ok(_) => last = RepoError::NotAnArchive(url),
                Err(ListError::Status(401 | 403 | 404)) => last = RepoError::NotFound,
                Err(ListError::Status(s)) => last = RepoError::Status(s),
                Err(ListError::TooLarge) => return Err(RepoError::TooLarge),
                Err(ListError::Unreachable(m)) => return Err(RepoError::Unreachable(m)),
                Err(ListError::NotHttps) => return Err(RepoError::NotAnAddress),
                Err(e) => last = RepoError::Unreachable(format!("{e:?}")),
            }
        }
    }
    Err(last)
}

/// The files of the theme in the repository's zip `bytes`: the folder
/// `folder` (else the top, else the only folder with a `theme.toml`), and
/// in it the files a theme may have, as `(path, bytes)`; and how many other
/// files it holds. Hidden files and folders are left out too.
pub fn theme_files(bytes: &[u8], folder: Option<&str>) -> Result<(Vec<(String, Vec<u8>)>, usize), RepoError> {
    if bytes.len() as u64 > MAX_REPO_ARCHIVE {
        return Err(RepoError::TooLarge);
    }
    let not_zip = |e: zip::result::ZipError| RepoError::NotAnArchive(e.to_string());
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(not_zip)?;
    if zip.len() > MAX_REPO_ENTRIES {
        return Err(RepoError::TooLarge);
    }
    // Every file by its parts; a path that leaves the zip is never taken.
    let mut entries: Vec<(Vec<String>, usize)> = Vec::new();
    for i in 0..zip.len() {
        let file = zip.by_index_raw(i).map_err(not_zip)?;
        let Ok(raw) = file.name() else { continue };
        let Ok(parts) = zip_parts(&raw) else { continue };
        if file.is_dir() || parts.is_empty() {
            continue;
        }
        entries.push((parts.into_iter().map(str::to_owned).collect(), i));
    }
    // The zips of the hosts hold the repository in one folder at the top.
    let top = match entries.first() {
        Some((first, _)) if first.len() >= 2 && entries.iter().all(|(p, _)| p.len() >= 2 && p[0] == first[0]) => 1,
        _ => 0,
    };
    let hidden = |parts: &[String]| parts.iter().any(|p| p.starts_with('.'));
    let manifests: Vec<Vec<String>> = entries
        .iter()
        .map(|(p, _)| p[top..].to_vec())
        .filter(|p| p.last().is_some_and(|n| n == MANIFEST) && p.len() <= MAX_THEME_DEPTH + 1 && !hidden(p))
        .map(|mut p| {
            p.pop();
            p
        })
        .collect();
    let root: Vec<String> = match folder {
        Some(f) => {
            let wanted: Vec<String> = f.split('/').filter(|p| !p.is_empty()).map(str::to_owned).collect();
            if !manifests.contains(&wanted) {
                return Err(RepoError::NoTheme(Some(f.to_owned())));
            }
            wanted
        }
        None if manifests.iter().any(Vec::is_empty) => Vec::new(),
        None => match manifests.as_slice() {
            [] => return Err(RepoError::NoTheme(None)),
            [one] => one.clone(),
            many => {
                let mut folders: Vec<String> = many.iter().map(|p| p.join("/")).collect();
                folders.sort();
                return Err(RepoError::SeveralThemes(folders));
            }
        },
    };
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let (mut total, mut left_out) = (0u64, 0usize);
    for (parts, i) in entries {
        let Some(rest) = parts[top..].strip_prefix(root.as_slice()) else { continue };
        if rest.is_empty() || hidden(rest) {
            continue;
        }
        let rel = rest.join("/");
        let Some(max) = package::cap(&rel) else {
            left_out += 1;
            continue;
        };
        if !seen.insert(rel.to_ascii_lowercase()) {
            return Err(ThemeError::UnsafePath(format!("{rel} (duplicate path)")).into());
        }
        if let Some(bad) = rest.iter().find(|p| is_windows_reserved(p)) {
            return Err(ThemeError::UnsafePath(format!("{rel} (\"{bad}\" is a name Windows cannot hold)")).into());
        }
        let file = zip.by_index(i).map_err(not_zip)?;
        if file.is_symlink() {
            return Err(ThemeError::UnexpectedFile(format!("{rel} (a link)")).into());
        }
        if file.encrypted() {
            return Err(ThemeError::UnexpectedFile(format!("{rel} (encrypted)")).into());
        }
        if files.len() >= MAX_FILES {
            return Err(ThemeError::UnexpectedFile(format!("more than {MAX_FILES} files")).into());
        }
        if file.size() > max {
            return Err(ThemeError::TooLarge(format!("{rel} is larger than {max} bytes")).into());
        }
        let bytes = archive::read_capped(file, max, &rel).map_err(ThemeError::from)?;
        total += bytes.len() as u64;
        if total > MAX_TOTAL {
            return Err(ThemeError::TooLarge(format!("the theme's files are more than {MAX_TOTAL} bytes")).into());
        }
        files.push((rel, bytes));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((files, left_out))
}

/// Writes `files` into `dir`, emptied first.
fn write_folder(dir: &Path, files: &[(String, Vec<u8>)]) -> Result<(), RepoError> {
    let io = |e: std::io::Error| RepoError::Io(format!("{}: {e}", dir.display()));
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(io)?;
    }
    std::fs::create_dir_all(dir).map_err(io)?;
    for (rel, bytes) in files {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        std::fs::write(&path, bytes).map_err(io)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::{theme_files, Forge, RepoAddress, RepoError};

    fn parse(s: &str) -> RepoAddress {
        RepoAddress::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    #[test]
    fn a_repository_page_is_read() {
        let a = parse("https://github.com/someone/nord-theme");
        assert_eq!((a.forge, a.host.as_str(), a.repo.as_str()), (Forge::GitHub, "github.com", "someone/nord-theme"));
        assert_eq!((a.git_ref.as_deref(), a.folder.as_deref()), (None, None));
        assert_eq!(a.archive_urls(), ["https://github.com/someone/nord-theme/archive/HEAD.zip"]);
        assert_eq!(a.page, "https://github.com/someone/nord-theme");
        // Without https://, with .git, www. or a trailing slash, over SSH.
        for s in
            ["github.com/someone/nord-theme", "https://www.github.com/someone/nord-theme.git/", "git@github.com:someone/nord-theme.git"]
        {
            assert_eq!(parse(s), a, "{s}");
        }
    }

    #[test]
    fn a_folder_on_a_branch_is_the_theme() {
        let a = parse("https://github.com/someone/themes/tree/dev/desktop/nord");
        assert_eq!((a.git_ref.as_deref(), a.folder.as_deref()), (Some("dev"), Some("desktop/nord")));
        assert_eq!(a.archive_urls(), ["https://github.com/someone/themes/archive/dev.zip"]);
        assert_eq!(a.display(), "github.com/someone/themes \u{b7} desktop/nord");
        // A file stands for its folder.
        assert_eq!(parse("https://github.com/someone/themes/blob/main/nord/theme.toml").folder.as_deref(), Some("nord"));

        let g = parse("https://gitlab.com/group/sub/themes/-/tree/main/nord");
        assert_eq!((g.forge, g.repo.as_str(), g.folder.as_deref()), (Forge::GitLab, "group/sub/themes", Some("nord")));
        assert_eq!(g.archive_urls(), ["https://gitlab.com/group/sub/themes/-/archive/main/themes-main.zip"]);
        assert_eq!(parse("gitlab.com/group/sub/themes").repo, "group/sub/themes", "groups nest");

        let c = parse("https://codeberg.org/someone/themes/src/branch/main/nord");
        assert_eq!((c.forge, c.folder.as_deref()), (Forge::Gitea, Some("nord")));
        assert_eq!(c.archive_urls(), ["https://codeberg.org/someone/themes/archive/main.zip"]);

        let b = parse("https://bitbucket.org/someone/themes/src/main/nord/");
        assert_eq!(b.archive_urls(), ["https://bitbucket.org/someone/themes/get/main.zip"]);
        assert_eq!(b.folder.as_deref(), Some("nord"));

        // A server of its own: both kinds of zip are tried.
        let u = parse("https://git.example.org/someone/nord");
        assert_eq!(u.forge, Forge::Unknown);
        assert_eq!(u.archive_urls().len(), 2);
        assert_eq!(parse("https://git.example.org/someone/nord/src/branch/main").forge, Forge::Gitea);
    }

    #[test]
    fn a_branch_with_a_slash_is_tried_split_by_split() {
        let a = parse("https://github.com/o/r/tree/feat/nord/themes/x");
        let splits: Vec<(String, Option<String>)> = a.splits().into_iter().map(|s| (s.git_ref.unwrap(), s.folder)).collect();
        assert_eq!(
            splits,
            [
                ("feat".into(), Some("nord/themes/x".into())),
                ("feat/nord".into(), Some("themes/x".into())),
                ("feat/nord/themes".into(), Some("x".into())),
                ("feat/nord/themes/x".into(), None),
            ]
        );
        assert_eq!(parse("https://github.com/o/r").splits().len(), 1, "the default branch");
        let g = parse("https://gitlab.com/o/r/-/tree/feat/nord");
        assert_eq!(g.splits()[1].archive_urls(), ["https://gitlab.com/o/r/-/archive/feat/nord/r-feat-nord.zip"]);
    }

    #[test]
    fn what_is_not_a_repository_is_refused() {
        for s in [
            "",
            "nord",
            "https://github.com/someone",
            "ftp://github.com/a/b",
            "https://user:pw@github.com/a/b",
            "https://github.com/a/b/issues/3",
            "a b",
        ] {
            assert_eq!(RepoAddress::parse(s), Err(RepoError::NotAnAddress), "{s}");
        }
    }

    fn zip_of(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in entries {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(text.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn only_the_themes_files_are_taken() {
        let zip = zip_of(&[
            ("nord-main/theme.toml", "id = 'nord'"),
            ("nord-main/layouts/card.xml", "<col/>"),
            ("nord-main/README.md", "# Nord"),
            ("nord-main/screenshots/one.png", "png"),
            ("nord-main/.github/workflows/ci.yml", "on: push"),
            ("nord-main/.gitignore", "target"),
        ]);
        let (files, left_out) = theme_files(&zip, None).unwrap();
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["README.md", "layouts/card.xml", "theme.toml"]);
        assert_eq!(left_out, 1, "the screenshot; hidden files are not counted");
    }

    #[test]
    fn the_theme_is_found_or_named() {
        let one = zip_of(&[("r-main/README.md", "x"), ("r-main/themes/nord/theme.toml", "t"), ("r-main/themes/nord/preview.webp", "w")]);
        let (files, _) = theme_files(&one, None).unwrap();
        assert_eq!(files.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["preview.webp", "theme.toml"]);

        let two = zip_of(&[("r-main/nord/theme.toml", "t"), ("r-main/frost/theme.toml", "t")]);
        assert_eq!(theme_files(&two, None).unwrap_err(), RepoError::SeveralThemes(vec!["frost".into(), "nord".into()]));
        assert_eq!(theme_files(&two, Some("frost")).unwrap().0.len(), 1);
        assert_eq!(theme_files(&two, Some("other")).unwrap_err(), RepoError::NoTheme(Some("other".into())));

        let none = zip_of(&[("r-main/README.md", "x")]);
        assert_eq!(theme_files(&none, None).unwrap_err(), RepoError::NoTheme(None));
        assert!(matches!(theme_files(b"not a zip", None), Err(RepoError::NotAnArchive(_))));
    }

    /// A repository's zip as GitHub makes it, holding a showcase theme among
    /// other files: what is taken reads as the theme's own folder does.
    #[test]
    fn a_theme_in_a_repository_reads_as_its_folder() {
        let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/showcase/classic-client"));
        let theme = crate::package::read(root).unwrap();
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        for (rel, bytes) in &theme.files {
            w.start_file(format!("Heronite-main/extensions/themes/classic-client/{rel}"), opts).unwrap();
            w.write_all(bytes).unwrap();
        }
        for (rel, text) in [("README.md", "# Heronite"), ("app/src/main.rs", "fn main() {}"), (".github/ci.yml", "on: push")] {
            w.start_file(format!("Heronite-main/{rel}"), opts).unwrap();
            w.write_all(text.as_bytes()).unwrap();
        }
        let zip = w.finish().unwrap().into_inner();
        let address = RepoAddress::parse("https://github.com/someone/Heronite/tree/main/extensions/themes/classic-client").unwrap();
        let (files, left_out) = theme_files(&zip, address.folder.as_deref()).unwrap();
        assert_eq!(left_out, 0);
        let dir = tempfile::tempdir().unwrap();
        super::write_folder(dir.path(), &files).unwrap();
        let read = crate::package::read(dir.path()).unwrap();
        assert_eq!((read.manifest.id.as_str(), &read.sha256), ("classic-client", &theme.sha256));
        // Without the folder, the only theme is found.
        assert_eq!(theme_files(&zip, None).unwrap().0, files);
    }

    #[test]
    fn a_file_too_large_refuses_the_theme() {
        let big = "x".repeat(70 * 1024);
        let zip = zip_of(&[("r/theme.toml", big.as_str()), ("r/README.md", "x")]);
        assert!(matches!(theme_files(&zip, None), Err(RepoError::Theme(crate::ThemeError::TooLarge(_)))));
    }
}
