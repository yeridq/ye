use crate::{
    cli::Cli,
    query::{enough, name},
};
use anyhow::{Context, Result};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::{
    collections::HashMap,
    fmt::Write,
    path::{Path, PathBuf},
};

#[derive(Default, clap::Args, PartialEq)]
pub struct Filters {
    #[arg(
        short = 'g',
        long,
        help = "Include matching names or root-relative paths (repeatable)"
    )]
    pub(crate) glob: Vec<String>,
    #[arg(
        short = 'E',
        long,
        help = "Exclude matching names or paths, pruning directories"
    )]
    exclude: Vec<String>,
    #[arg(short = 'e', long, help = "Include file extension (repeatable)")]
    extension: Vec<String>,
    #[arg(long, help = "Include hidden entries, still respecting ignore rules")]
    hidden: bool,
    #[arg(
        long,
        help = "Search ignored paths, including build and dependency folders"
    )]
    no_ignore: bool,
    #[arg(long,alias="depth",value_parser=clap::value_parser!(u32).range(1..))]
    max_depth: Option<u32>,
    #[arg(long, help = "Minimum file size in bytes")]
    min_size: Option<u64>,
    #[arg(long, help = "Maximum file size in bytes")]
    max_size: Option<u64>,
    #[arg(long,value_parser=age,help="Modified within 30s, 5m, 2h or 7d")]
    modified_within: Option<std::time::Duration>,
}

fn age(s: &str) -> Result<std::time::Duration, String> {
    let factor = match s.as_bytes().last() {
        Some(b's') => 1,
        Some(b'm') => 60,
        Some(b'h') => 3600,
        Some(b'd') => 86400,
        _ => return Err("expected s, m, h or d".into()),
    };
    s[..s.len() - 1]
        .parse::<u64>()
        .ok()
        .and_then(|v| v.checked_mul(factor))
        .map(std::time::Duration::from_secs)
        .ok_or("invalid age".into())
}

fn compile(patterns: &[String]) -> Result<GlobSet> {
    let mut set = GlobSetBuilder::new();
    for pattern in patterns {
        set.add(GlobBuilder::new(pattern).literal_separator(true).build()?);
    }
    Ok(set.build()?)
}

#[cfg(windows)]
fn has_local_rules(dir: &Path) -> bool {
    [".gitignore", ".ignore", ".git"]
        .iter()
        .any(|name| dir.join(name).try_exists().unwrap_or(true))
}

impl Filters {
    pub fn active(&self) -> bool {
        *self != Self::default()
    }

    pub fn walk(&self, path: &Path, tree: bool) -> Result<Vec<PathBuf>> {
        let local_rules = !self.no_ignore;
        #[cfg(windows)]
        let local_rules = local_rules
            && !path.is_file()
            && path
                .canonicalize()
                .map_or(true, |root| root.ancestors().any(has_local_rules));
        self.walk_with_rules(path, tree, local_rules)
    }

    fn walk_with_rules(&self, path: &Path, tree: bool, local_rules: bool) -> Result<Vec<PathBuf>> {
        let now = std::time::SystemTime::now();
        anyhow::ensure!(
            !matches!((self.min_size,self.max_size),(Some(a),Some(b)) if a>b),
            "minimum exceeds maximum size"
        );
        let mut positive = vec![];
        let mut negative = self.exclude.clone();
        for glob in &self.glob {
            if let Some(s) = glob.strip_prefix('!') {
                anyhow::ensure!(!s.is_empty(), "empty exclusion");
                negative.push(s.to_owned());
            } else {
                positive.push(glob.clone());
            }
        }
        let include = compile(&positive)?;
        let exclude = compile(&negative)?;
        if !exclude.is_empty()
            && path.file_name().is_some_and(|n| exclude.is_match(n))
            && path.is_file()
        {
            return Ok(Vec::new());
        }
        let base = path.to_owned();
        let respect = !self.no_ignore;
        #[cfg(windows)]
        let global = respect
            && (local_rules
                || ignore::gitignore::gitconfig_excludes_path()
                    .is_some_and(|file| file.try_exists().unwrap_or(true)));
        #[cfg(not(windows))]
        let global = respect;
        let mut files = vec![];
        let walker = ignore::WalkBuilder::new(path)
            .require_git(false)
            .ignore(local_rules)
            .git_ignore(local_rules)
            .git_global(global)
            .git_exclude(local_rules)
            .parents(local_rules)
            .follow_links(false)
            .hidden(!self.hidden)
            .max_depth(self.max_depth.map(|n| n as usize))
            .filter_entry(move |e| {
                let dir = e.file_type().is_some_and(|t| t.is_dir());
                if e.depth() == 0 {
                    return true;
                }
                if dir
                    && (respect || e.file_name() == ".git")
                    && matches!(
                        e.file_name().to_str(),
                        Some(".git" | "node_modules" | "target" | "__pycache__" | ".venv")
                    )
                {
                    return false;
                }
                exclude.is_empty()
                    || !exclude.is_match(e.file_name())
                        && !exclude.is_match(e.path().strip_prefix(&base).unwrap_or(e.path()))
            })
            .build();
        for entry in walker {
            let item = entry?;
            let p = item.path();
            if item.file_type().is_some_and(|t| t.is_dir()) {
                #[cfg(windows)]
                if respect && !local_rules && item.depth() > 0 && has_local_rules(p) {
                    return self.walk_with_rules(path, tree, true);
                }
                if tree && item.depth() > 0 && include.is_empty() && self.extension.is_empty() {
                    files.push(item.into_path());
                }
                continue;
            }
            if !item.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            if !include.is_empty()
                && !include.is_match(item.file_name())
                && !include.is_match(p.strip_prefix(path).unwrap_or(p))
            {
                continue;
            }
            if !self.extension.is_empty()
                && !self.extension.iter().any(|ext| {
                    p.extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case(ext.trim_start_matches('.')))
                })
            {
                continue;
            }
            if self.min_size.is_some() || self.max_size.is_some() || self.modified_within.is_some()
            {
                let m = item.metadata()?;
                if self.min_size.is_some_and(|n| m.len() < n)
                    || self.max_size.is_some_and(|n| m.len() > n)
                {
                    continue;
                }
                if let Some(age) = self.modified_within
                    && now.duration_since(m.modified()?).unwrap_or_default() > age
                {
                    continue;
                }
            }
            files.push(item.into_path());
        }
        files.sort_unstable();
        Ok(files)
    }
}

fn marks(path: &Path) -> Result<HashMap<PathBuf, &'static str>> {
    use git2::{Repository, Status, StatusOptions};
    let repo = match Repository::discover(path) {
        Ok(repo) => repo,
        Err(e) if e.code() == git2::ErrorCode::NotFound => return Ok(HashMap::new()),
        Err(e) => return Err(e.into()),
    };
    let Some(root) = repo.workdir() else {
        return Ok(HashMap::new());
    };
    let root = root.canonicalize()?;
    let mut options = StatusOptions::new();
    if let Ok(relative) = path.strip_prefix(&root)
        && !relative.as_os_str().is_empty()
        && let Some(dir) = relative.to_str()
        && !dir.contains(['?', '*', '[', ']'])
    {
        options.pathspec(format!("{}/", dir.replace('\\', "/")));
    }
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false);
    let mut map = HashMap::new();
    for entry in repo.statuses(Some(&mut options))?.iter() {
        let Ok(file) = entry.path() else { continue };
        let status = entry.status();
        let mark = if status.is_conflicted() {
            "U"
        } else if status.contains(Status::WT_NEW) {
            "?"
        } else if status.contains(Status::INDEX_NEW) {
            "A"
        } else if status.intersects(Status::WT_DELETED | Status::INDEX_DELETED) {
            "D"
        } else {
            "M"
        };
        let full = root.join(file);
        if let Ok(relative) = full.strip_prefix(path) {
            map.insert(relative.to_owned(), mark);
            for ancestor in relative.ancestors().skip(1) {
                map.entry(ancestor.to_owned()).or_insert("*");
            }
        }
    }
    Ok(map)
}

pub fn tree(path: &Path, filters: &Filters, cli: &Cli) -> Result<String> {
    anyhow::ensure!(path.is_dir(), "expected a directory: {}", path.display());
    let marks = marks(&path.canonicalize()?).context("read Git status")?;
    let mut text = format!("{}/", name(path).trim_end_matches('/'));
    let mut limit = cli.budget as usize;
    let mut previous = PathBuf::new();
    for file in filters.walk(path, true)? {
        let rel = file.strip_prefix(path)?;
        let mut current = PathBuf::new();
        for (level, part) in rel.iter().enumerate() {
            current.push(part);
            if previous.starts_with(&current) {
                continue;
            }
            let dir = current != rel || file.is_dir();
            let mark = marks.get(&current).copied().unwrap_or(" ");
            write!(
                text,
                "\n{mark} {}{}{}",
                "  ".repeat(level),
                part.to_string_lossy(),
                if dir { "/" } else { "" }
            )?;
        }
        if enough(&text, &mut limit, cli) {
            break;
        }
        previous = rel.to_owned();
    }
    Ok(text)
}
