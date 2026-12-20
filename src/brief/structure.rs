//! One bounded, replaceable directory index per project. No source or task text.
use super::allowed;
use crate::storage;
use ignore::{WalkBuilder, gitignore::gitconfig_excludes_path};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime},
};

const LIMIT: usize = 16_000;
const MAX_INDEX: u64 = 4 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Structure {
    root: PathBuf,
    dirs: Vec<(PathBuf, SystemTime)>,
    paths: Vec<PathBuf>,
    fingerprint: u64,
}

fn modified(dir: &Path) -> Option<SystemTime> {
    let meta = dir.symlink_metadata().ok()?;
    meta.is_dir().then(|| meta.modified().ok())?
}

fn rule(path: &Path, hash: &mut DefaultHasher, before: SystemTime) -> Option<()> {
    path.hash(hash);
    match path.symlink_metadata() {
        Ok(m) if m.is_file() && m.len() <= 512 * 1024 && m.modified().ok()? < before => {
            fs::read(path).ok()?.hash(hash)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        _ => return None,
    }
    Some(())
}

impl Structure {
    // Directory timestamps cover entries, not in-place edits to ignore files.
    // Include inherited rules and Git's global and repository-local excludes.
    fn fingerprint(&self, before: SystemTime) -> Option<u64> {
        let mut hash = DefaultHasher::new();
        env!("CARGO_PKG_VERSION").hash(&mut hash);
        self.paths.hash(&mut hash);
        self.dirs.hash(&mut hash);
        for dir in self
            .root
            .ancestors()
            .skip(1)
            .map(Path::to_path_buf)
            .chain(self.dirs.iter().map(|(p, _)| self.root.join(p)))
        {
            for name in [".ignore", ".gitignore"] {
                rule(&dir.join(name), &mut hash, before)?;
            }
            let git = dir.join(".git");
            if git.try_exists().ok()? {
                // Linked worktrees can source excludes from another Git directory.
                if !git.symlink_metadata().ok()?.is_dir() {
                    return None;
                }
                rule(&git.join("info/exclude"), &mut hash, before)?;
            }
        }
        if let Some(global) = gitconfig_excludes_path() {
            rule(&global, &mut hash, before)?;
        }
        Some(hash.finish())
    }

    fn load(file: &Path, root: &Path) -> Option<Vec<PathBuf>> {
        let meta = file.symlink_metadata().ok()?;
        if !meta.is_file()
            || meta.len() > MAX_INDEX
            || meta.modified().ok()?.elapsed().ok()? > Duration::from_secs(86400)
        {
            return None;
        }
        let index: Self = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
        let local = |p: &Path| {
            p.components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        };
        if index.root != root
            || index.dirs.is_empty()
            || index.paths.len() + index.dirs.len() > LIMIT
            || index
                .dirs
                .iter()
                .any(|(d, t)| !local(d) || modified(d) != Some(*t))
            || index.paths.iter().any(|p| !local(p))
            || index.fingerprint(SystemTime::now())? != index.fingerprint
        {
            return None;
        }
        Some(index.paths)
    }

    fn save(&mut self, file: &Path, started: SystemTime) -> Option<()> {
        // Never publish an index built while an observed directory was changing.
        if self
            .dirs
            .iter()
            .any(|(p, t)| *t >= started || modified(p) != Some(*t))
        {
            return None;
        }
        self.fingerprint = self.fingerprint(started)?;
        let dir = file.parent()?;
        storage::create(dir).ok()?;
        if dir
            .canonicalize()
            .ok()?
            .starts_with(storage::project().ok()?)
        {
            return None;
        }
        let bytes = serde_json::to_vec(self).ok()?;
        if bytes.len() as u64 > MAX_INDEX {
            return None;
        }
        let mut tmp = tempfile::NamedTempFile::new_in(dir).ok()?;
        tmp.write_all(&bytes).ok()?;
        tmp.persist(file).ok()?;
        Some(())
    }
}

fn cache_file() -> Option<PathBuf> {
    let dir = storage::dir().ok()?;
    let existing = dir.ancestors().find(|d| d.exists())?.canonicalize().ok()?;
    if existing.starts_with(storage::project().ok()?) {
        return None;
    }
    Some(dir.join("structure.json"))
}

pub(super) fn sources(root: &Path, no_store: bool) -> Vec<PathBuf> {
    let file = if no_store { None } else { cache_file() };
    if let Some(cached) = file.as_ref().and_then(|p| Structure::load(p, root)) {
        return cached;
    }
    let started = SystemTime::now();
    let mut index = Structure {
        root: root.to_owned(),
        paths: vec![],
        dirs: vec![],
        fingerprint: 0,
    };
    let mut complete = file.is_some();
    let walker = WalkBuilder::new(".")
        .require_git(false)
        .follow_links(false)
        .filter_entry(|e| {
            e.depth() == 0
                || !matches!(
                    e.file_name().to_str(),
                    Some(
                        "target"
                            | "dist"
                            | "node_modules"
                            | "vendor"
                            | "__pycache__"
                            | "build"
                            | "coverage"
                    )
                )
        })
        .build();
    for (i, entry) in walker.enumerate() {
        if i == LIMIT {
            complete = false;
            break;
        }
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        complete &= entry.error().is_none();
        let Some(kind) = entry.file_type() else {
            complete = false;
            continue;
        };
        if kind.is_file() && allowed(entry.path()) {
            index.paths.push(entry.into_path());
        } else if complete && kind.is_dir() {
            if let Some(t) = modified(entry.path()) {
                index.dirs.push((entry.into_path(), t));
            } else {
                complete = false;
            }
        }
    }
    index.paths.sort();
    // Small trees and sparse directory hierarchies are cheaper to walk directly.
    if complete
        && index.paths.len() >= 128
        && index.paths.len() >= index.dirs.len() * 8
        && let Some(file) = file
    {
        index.save(&file, started);
    }
    index.paths
}
