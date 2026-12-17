//! Reading a factory tree from disk, bounded, without following links.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::diagnostic::{DiagnosticCode, Diagnostics};
use crate::limits::{FILE_BYTES_MAX, TREE_DEPTH_MAX, TREE_FILES_MAX};
use crate::LOCAL_DIRECTORIES;

/// The files of a tree, keyed by their path relative to the root, with `/`
/// separators. Only UTF-8 files are kept; the rest are reported.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    pub files: BTreeMap<String, String>,
}

impl Tree {
    pub fn get(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(String::as_str)
    }
}

/// Why a read stopped before the whole tree was seen.
#[derive(Debug)]
pub(crate) struct Refused;

/// Reads every file under `root`. Returns `Err` when a limit is passed: a
/// partial tree is never loaded.
pub(crate) fn read_tree(root: &Path, diagnostics: &mut Diagnostics) -> Result<Tree, Refused> {
    let mut tree = Tree::default();
    let mut count: u32 = 0;
    // Depth-first with an explicit stack: the depth bound also bounds the stack.
    let mut stack: Vec<(PathBuf, u32)> = vec![(root.to_path_buf(), 0)];
    while let Some((directory, depth)) = stack.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) => {
                let relative = relative(root, &directory);
                diagnostics.push(DiagnosticCode::Unreadable, Path::new(&relative), "", &format!("{relative}: {error}"));
                return Err(Refused);
            }
        };
        let mut names: Vec<_> = entries.filter_map(Result::ok).collect();
        names.sort_by_key(|entry| entry.file_name());
        for entry in names {
            let path = entry.path();
            let relative = relative(root, &path);
            // `file_type` does not follow links, which is the point.
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() {
                diagnostics.push(DiagnosticCode::Symlink, Path::new(&relative), "", &relative);
                continue;
            }
            if kind.is_dir() {
                if depth == 0 && LOCAL_DIRECTORIES.contains(&relative.as_str()) {
                    continue;
                }
                if relative.starts_with('.') || relative.contains("/.") {
                    continue;
                }
                if depth + 1 > TREE_DEPTH_MAX {
                    let subject = format!("TREE_DEPTH_MAX = {TREE_DEPTH_MAX} ({relative})");
                    diagnostics.push(DiagnosticCode::LimitExceeded, Path::new(&relative), "", &subject);
                    return Err(Refused);
                }
                stack.push((path, depth + 1));
                continue;
            }
            if !kind.is_file() || relative.rsplit('/').next().is_some_and(|name| name.starts_with('.')) {
                continue;
            }
            count += 1;
            if count > TREE_FILES_MAX {
                let subject = format!("TREE_FILES_MAX = {TREE_FILES_MAX}");
                diagnostics.push(DiagnosticCode::LimitExceeded, Path::new(""), "", &subject);
                return Err(Refused);
            }
            read_file(&path, &relative, &mut tree, diagnostics)?;
        }
    }
    assert!(tree.files.len() as u32 <= TREE_FILES_MAX, "the tree stays within its file bound");
    Ok(tree)
}

fn read_file(path: &Path, relative: &str, tree: &mut Tree, diagnostics: &mut Diagnostics) -> Result<(), Refused> {
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size > FILE_BYTES_MAX {
        let subject = format!("FILE_BYTES_MAX = {FILE_BYTES_MAX} ({relative}: {size} bytes)");
        diagnostics.push(DiagnosticCode::LimitExceeded, Path::new(relative), "", &subject);
        return Err(Refused);
    }
    match fs::read(path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => {
                tree.files.insert(relative.to_string(), text.replace("\r\n", "\n").replace('\r', "\n"));
            }
            Err(_) => diagnostics.push(DiagnosticCode::NotUtf8, Path::new(relative), "", relative),
        },
        Err(error) => diagnostics.push(DiagnosticCode::Unreadable, Path::new(relative), "", &format!("{relative}: {error}")),
    }
    Ok(())
}

fn relative(root: &Path, path: &Path) -> String {
    let rest = path.strip_prefix(root).unwrap_or(path);
    rest.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// Joins a prompt path from the tree onto the root-relative namespace, or
/// `None` when it would leave the root (an absolute path or a `..` that climbs
/// out). Pure: nothing on disk is consulted, so a link cannot be used to escape.
pub(crate) fn resolve_inside(path: &str) -> Option<String> {
    if path.starts_with('/') || path.contains('\\') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    if parts.is_empty() { None } else { Some(parts.join("/")) }
}
