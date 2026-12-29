//! Resolve the final namespace before creating any links. This keeps a losing
//! file out of the tree entirely, even when a provider moves it across folders.
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Component, Path, PathBuf};

use crate::deployment::Renames;

#[derive(Default)]
pub(super) struct Tree(HashMap<OsString, Entry>);

struct Entry {
    layer: usize,
    node: Node,
}

enum Node {
    Directory(Tree),
    File(PathBuf),
    Link(PathBuf),
}

impl Tree {
    /// Visit in load order. Directories merge, while a file masks the whole
    /// earlier subtree. Conflicting output names within one layer are an error.
    pub(super) fn add_layer(&mut self, index: usize, root: &Path, names: Option<&Renames>) -> io::Result<()> {
        self.scan(index, root, Path::new(""), names)
    }

    fn scan(&mut self, index: usize, root: &Path, rel: &Path, names: Option<&Renames>) -> io::Result<()> {
        for item in fs::read_dir(root.join(rel))? {
            let item = item?;
            let kind = item.file_type()?;
            let path = rel.join(item.file_name());
            if kind.is_dir() {
                self.insert(index, &path, Node::Directory(Tree::default()))?;
                self.scan(index, root, &path, names)?;
            } else if kind.is_file() {
                let dest = names.and_then(|n| n.get(path.to_str()?)).map_or(path.as_path(), Path::new);
                self.insert(index, dest, Node::File(item.path()))?;
            } else if kind.is_symlink() && names.is_none() {
                // Preserve links from an unprojected layer, never traverse them.
                self.insert(index, &path, Node::Link(fs::read_link(item.path())?))?;
            }
        }
        Ok(())
    }

    fn insert(&mut self, layer: usize, path: &Path, node: Node) -> io::Result<()> {
        let mut parts = path.components();
        let Some(Component::Normal(name)) = parts.next() else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("Invalid deployment path: {}", path.display())));
        };
        let rest = parts.as_path();
        let leaf = rest.as_os_str().is_empty();
        if let Some(existing) = self.0.get_mut(name) {
            if let Node::Directory(child) = &mut existing.node {
                if !leaf || matches!(node, Node::Directory(_)) {
                    existing.layer = layer;
                    return if leaf { Ok(()) } else { child.insert(layer, rest, node) };
                }
            }
            if existing.layer == layer {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, path.display().to_string()));
            }
        }
        let node = if leaf {
            node
        } else {
            let mut child = Tree::default();
            child.insert(layer, rest, node)?;
            Node::Directory(child)
        };
        self.0.insert(name.to_owned(), Entry { layer, node });
        Ok(())
    }

    pub(super) fn write(self, into: &Path) -> io::Result<()> {
        fs::create_dir(into)?;
        for (name, entry) in self.0 {
            let dest = into.join(name);
            match entry.node {
                Node::Directory(tree) => tree.write(&dest)?,
                Node::Link(target) => symlink(target, dest)?,
                Node::File(source) => link_or_copy(&source, &dest)?,
            }
        }
        Ok(())
    }
}

fn link_or_copy(source: &Path, dest: &Path) -> io::Result<()> {
    if let Err(e) = fs::hard_link(source, dest) {
        if e.kind() == io::ErrorKind::AlreadyExists {
            return Err(e);
        }
        // A different filesystem or a drive without hard links. Never truncate
        // an existing link, which would also change the installed mod.
        let mut input = fs::File::open(source)?;
        let mut output = fs::File::create_new(dest)?;
        io::copy(&mut input, &mut output)?;
        output.set_permissions(input.metadata()?.permissions())?;
    }
    Ok(())
}
