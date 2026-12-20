use crate::{
    Item, Report,
    cli::Cli,
    navigation,
    query::{discover, git, name, visit},
    storage,
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    env, fs,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};

struct Change {
    status: String,
    path: String,
    old: Option<String>,
}

fn changes() -> Result<Vec<Change>> {
    // Porcelain v1 -z always uses repository-relative names, including from a subdirectory.
    let raw = git(
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        None,
    )?;
    let mut entries = raw.split_terminator('\0');
    let mut result = Vec::new();
    while let Some(line) = entries.next() {
        let status = line.get(..2).context("invalid git status")?;
        let old = if status.contains(['R', 'C']) {
            Some(entries.next().context("missing original path")?.to_owned())
        } else {
            None
        };
        result.push(Change {
            status: status.into(),
            path: line.get(3..).context("missing git path")?.into(),
            old,
        });
    }
    Ok(result)
}

pub fn review(compact: bool) -> Result<String> {
    review_status(changes()?, false, compact)
}

fn conflict(status: &str) -> bool {
    matches!(status, "AA" | "DD" | "AU" | "UA" | "DU" | "UD" | "UU")
}

fn review_status(changes: Vec<Change>, paths_first: bool, compact: bool) -> Result<String> {
    if changes.is_empty() {
        return Ok("Clean working tree".into());
    }
    let mut staged = 0;
    let mut unstaged = 0;
    let mut untracked = 0;
    let mut conflicts = 0;
    let mut paths = Vec::new();
    let total = changes.len();
    for group in changes.chunk_by(|a, b| a.status == b.status) {
        let grouped = compact && group.len() >= 5 && !conflict(&group[0].status);
        if grouped {
            paths.push(format!("{} ×{}", group[0].status, group.len()));
        }
        for c in group {
            match c.status.as_str() {
                "??" => untracked += 1,
                status if conflict(status) => conflicts += 1,
                _ => {
                    staged += usize::from(!c.status.starts_with(' '));
                    unstaged += usize::from(!c.status.ends_with(' '));
                }
            }
            let display = |s: &str| s.chars().flat_map(char::escape_debug).collect::<String>();
            let from = c
                .old
                .as_deref()
                .map_or(String::new(), |old| format!("{} -> ", display(old)));
            let status = if grouped { "" } else { c.status.as_str() };
            paths.push(format!("{status} {from}{}", display(&c.path)));
        }
    }
    let mut rows = vec![format!(
        "{} files · {staged} staged · {unstaged} unstaged · {untracked} untracked · {conflicts} conflicts",
        total
    )];
    let stat = |cached: bool| {
        let mut args = vec!["diff", "--shortstat", "--no-ext-diff", "--no-textconv"];
        if cached {
            args.push("--cached");
        }
        git(&args, None)
    };
    // These two views are independent. Skip spawning Git entirely for empty areas.
    let (index, tree) = match (staged > 0, unstaged > 0) {
        (true, true) => std::thread::scope(|s| -> Result<_> {
            let index = s.spawn(|| stat(true));
            let tree = stat(false)?;
            Ok((index.join().expect("Git status worker")?, tree))
        })?,
        (true, false) => (stat(true)?, String::new()),
        (false, true) => (String::new(), stat(false)?),
        (false, false) => Default::default(),
    };
    if paths_first {
        rows.append(&mut paths);
    }
    for (label, value) in [("staged", index), ("unstaged", tree)] {
        if !value.is_empty() {
            rows.push(format!("{label} {}", value.trim()));
        }
    }
    rows.extend(paths);
    Ok(rows.join("\n"))
}

pub fn review_patch(path: Option<&Path>, cli: &Cli) -> Result<Report> {
    let mut changes = changes()?;
    changes.sort_by_key(|c| !conflict(&c.status));
    let tracked = changes.iter().any(|c| c.status != "??");
    let status = review_status(changes, true, false)?;
    let patch = |staged| -> Result<String> {
        if !tracked {
            return Ok("No changes".into());
        }
        let mut args = vec![
            "--literal-pathspecs",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
        ];
        if !cli.raw {
            args.push("-U1");
        }
        if staged {
            args.push("--cached");
        }
        let patch = git(&args, path)?;
        Ok(if patch.is_empty() {
            "No changes".into()
        } else if cli.compact() {
            patch
                .lines()
                .filter(|line| !line.starts_with("index "))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            patch
        })
    };
    let (staged, unstaged) = std::thread::scope(|scope| -> Result<_> {
        let stage = scope.spawn(|| patch(true));
        let tree = patch(false)?;
        Ok((stage.join().expect("Git patch worker")?, tree))
    })?;
    let items = [
        ("review", status),
        ("staged", staged),
        ("unstaged", unstaged),
    ]
    .into_iter()
    .map(|(op, text)| Item::from_report(op, Report::ok(text)))
    .collect();
    Ok(Report {
        items,
        ..Default::default()
    })
}

fn test_path(p: &str) -> bool {
    let lower = p.to_ascii_lowercase();
    let path = Path::new(&lower);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    lower
        .split('/')
        .any(|s| matches!(s, "test" | "tests" | "__tests__" | "spec" | "specs"))
        || stem == "test"
        || stem == "tests"
        || stem.starts_with("test_")
        || [".test", ".spec", "_test", "_tests", ".tests"]
            .iter()
            .any(|s| stem.ends_with(s))
}

fn runnable_test(file: &str) -> bool {
    let path = Path::new(file);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    match path.extension().and_then(|s| s.to_str()) {
        Some("py") => stem.starts_with("test_") || stem.ends_with("_test"),
        Some("ts" | "js" | "tsx" | "jsx" | "mts" | "cts" | "mjs" | "cjs") => {
            stem == "test"
                || stem.starts_with("test-")
                || stem.ends_with(".test")
                || stem.ends_with(".spec")
                || stem.ends_with("-test")
                || stem.ends_with("_test")
                || file.split('/').any(|part| part == "__tests__")
        }
        _ => test_path(file),
    }
}

// Normalize without requiring the target to still exist (deletions and renames).
pub(crate) fn relative(path: &Path) -> Option<String> {
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(c) => result.push(c),
            Component::CurDir => {}
            Component::ParentDir if result.pop() => {}
            _ => return None,
        }
    }
    Some(name(&result))
}

type Edges = BTreeMap<String, BTreeMap<String, usize>>;

fn aliases(path: &str) -> Vec<String> {
    let mut names = vec![path.to_string()];
    let p = Path::new(path);
    if navigation::language(p).is_some() {
        let stem = name(&p.with_extension(""));
        if matches!(
            p.file_stem().and_then(|s| s.to_str()),
            Some("mod" | "index" | "__init__" | "init")
        ) {
            names.push(name(p.parent().unwrap()));
        }
        if matches!(p.extension().and_then(|s| s.to_str()), Some("ts" | "tsx")) {
            names.push(format!("{stem}.js"));
        }
        names.push(stem);
    }
    names
}

fn module_specs(src: &str) -> impl Iterator<Item = regex::Match<'_>> {
    static JS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?m)(?:\bfrom\s*|\bimport\s*(?:\(\s*)?|\brequire\s*\(\s*|^\s*(?:Import-Module|\.)\s+)['"](\.\.?[/\\][^'"\r\n]+)['"]"#).unwrap()
    });
    JS.captures_iter(src).filter_map(|cap| cap.get(1))
}

fn imports(file: &str, src: &str) -> BTreeMap<String, usize> {
    static PY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^\s*(?:from\s+([\w.]+)\s+import\s+([\w, ]+)|import[ \t]+([\w., \t]+))")
            .unwrap()
    });
    static RS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)\bmod\s+(\w+)\s*;|\b(?:use\s+)?((?:\w+::)+\w*)").unwrap()
    });
    static LUA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\brequire\s*\(\s*script\.((?:Parent\.)+)([\w.]+)").unwrap());
    let p = Path::new(file);
    let dir = p.parent().unwrap();
    let mut paths = BTreeMap::new();
    let mut insert = |path: PathBuf, at: usize| {
        if let Some(s) = relative(&path)
            && !s.is_empty()
        {
            paths.entry(s).or_insert(at);
        }
    };
    match p.extension().and_then(|s| s.to_str()) {
        Some("rs") => {
            let base = p
                .ancestors()
                .find(|s| s.ends_with("src"))
                .unwrap_or(Path::new("src"));
            let module = if matches!(
                p.file_stem().and_then(|s| s.to_str()),
                Some("mod" | "main" | "lib")
            ) {
                dir.to_owned()
            } else {
                p.with_extension("")
            };
            for cap in RS.captures_iter(src) {
                let at = cap.get(0).unwrap().start();
                if let Some(child) = cap.get(1) {
                    insert(module.join(child.as_str()), at);
                    continue;
                }
                let mut parts = cap[2].split("::").peekable();
                let mut prefix = match parts.peek() {
                    Some(&"crate") => {
                        parts.next();
                        base.to_owned()
                    }
                    Some(&"super" | &"self") => module.clone(),
                    _ => base.to_owned(),
                };
                for part in parts {
                    match part {
                        "" | "self" => continue,
                        "super" => {
                            prefix.pop();
                        }
                        _ => prefix.push(part),
                    }
                    insert(prefix.clone(), at);
                }
                // Integration tests can refer to the library by crate name.
                if !file.starts_with("src/")
                    && let Some((_, rest)) = cap[2].split_once("::")
                {
                    let mut path = PathBuf::from("src");
                    for part in rest.split("::") {
                        path.push(part);
                        insert(path.clone(), at);
                    }
                }
            }
        }
        Some("py" | "pyi") => {
            for cap in PY.captures_iter(src) {
                if let Some(list) = cap.get(3) {
                    for item in list
                        .as_str()
                        .split(',')
                        .filter_map(|s| s.split_whitespace().next())
                    {
                        let module = PathBuf::from(item.replace('.', "/"));
                        insert(module.clone(), list.start());
                        insert(Path::new("src").join(module), list.start());
                    }
                    continue;
                }
                let module = cap.get(1).unwrap();
                let at = module.start();
                let module = module.as_str();
                let tail = module.trim_start_matches('.');
                let dots = module.len() - tail.len();
                let mut root = PathBuf::new();
                if dots > 0 {
                    root.push(dir);
                    for _ in 1..dots {
                        root.push("..");
                    }
                }
                let path = root.join(tail.replace('.', "/"));
                insert(path.clone(), at);
                if dots == 0 {
                    insert(Path::new("src").join(&path), at);
                }
                if let Some(names) = cap.get(2) {
                    for s in names
                        .as_str()
                        .split(',')
                        .filter_map(|s| s.split_whitespace().next())
                    {
                        insert(path.join(s), at);
                        if dots == 0 {
                            insert(Path::new("src").join(&path).join(s), at);
                        }
                    }
                }
            }
        }
        _ => {
            for spec in module_specs(src) {
                insert(dir.join(spec.as_str().replace('\\', "/")), spec.start());
            }
            for cap in LUA.captures_iter(src) {
                let mut root = dir.to_owned();
                for _ in 1..cap[1].matches("Parent.").count() {
                    root.push("..");
                }
                insert(
                    root.join(cap[2].replace('.', "/")),
                    cap.get(2).unwrap().start(),
                );
            }
        }
    }
    if !paths.is_empty() {
        let breaks: Vec<_> = src.match_indices('\n').map(|(i, _)| i).collect();
        for at in paths.values_mut() {
            *at = breaks.partition_point(|i| *i < *at) + 1;
        }
    }
    paths
}

struct Imports {
    rel: String,
    inline: bool,
    modules: BTreeMap<String, usize>,
}

fn scan_file(root: &Path, file: &Path) -> Result<Option<Imports>> {
    let rel = name(file.strip_prefix(root)?);
    if file.metadata().map_or(true, |m| m.len() > 2 * 1024 * 1024) {
        return Ok(None);
    }
    let Ok(src) = fs::read_to_string(file) else {
        return Ok(None);
    };
    let inline = rel.ends_with(".rs")
        && src.lines().any(|s| {
            let s = s.trim_start();
            s.starts_with("#[test]") || s.starts_with("#[cfg(test)]")
        });
    let modules = imports(&rel, &src);
    Ok(Some(Imports {
        rel,
        inline,
        modules,
    }))
}

#[derive(Default)]
pub(crate) struct Impact {
    pub changed: BTreeSet<String>,
    pub tests: BTreeSet<String>,
    pub incomplete: bool,
}

pub fn affected(paths: &[PathBuf], tests: bool, paths_only: bool) -> Result<String> {
    scan_affected(paths, tests, paths_only, None)
}

pub(crate) fn affected_tests() -> Result<Impact> {
    let mut impact = Impact::default();
    scan_affected(&[], true, true, Some(&mut impact))?;
    Ok(impact)
}

fn scan_affected(
    paths: &[PathBuf],
    tests: bool,
    paths_only: bool,
    mut selection: Option<&mut Impact>,
) -> Result<String> {
    let root = storage::project()?;
    let mut seeds = BTreeSet::new();
    if paths.is_empty() {
        for change in changes()? {
            seeds.insert(change.path);
            if let Some(old) = change.old {
                seeds.insert(old);
            }
        }
    } else {
        let cwd = env::current_dir()?.canonicalize()?;
        for p in paths {
            let full = cwd.join(p);
            let full = match full.canonicalize() {
                Ok(actual) => actual,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => full
                    .ancestors()
                    .skip(1)
                    .find_map(|base| {
                        let parent = base.canonicalize().ok()?;
                        Some(parent.join(full.strip_prefix(base).ok()?))
                    })
                    .unwrap_or(full),
                Err(err) => return Err(err.into()),
            };
            let rel = relative(full.strip_prefix(&root).context("path outside workspace")?)
                .filter(|s| !s.is_empty())
                .context("expected a workspace file")?;
            ensure!(!root.join(&rel).is_dir(), "expected a file: {rel}");
            seeds.insert(rel);
        }
    }
    if seeds.is_empty() {
        return Ok("No changes".into());
    }
    let mut edges = Edges::new();
    let mut skipped = 0;
    let mut scanned = 0;
    let mut inline = BTreeSet::new();
    let files: Vec<_> = discover(&root)?
        .into_iter()
        .filter(|p| navigation::language(p).is_some())
        .collect();
    for wave in files.chunks(64) {
        for parsed in visit(wave, 16, |file| scan_file(&root, file))? {
            let Some(parsed) = parsed else {
                skipped += 1;
                continue;
            };
            if parsed.inline {
                inline.insert(parsed.rel.clone());
            }
            scanned += 1;
            for (module, line) in parsed.modules {
                edges
                    .entry(module)
                    .or_default()
                    .insert(parsed.rel.clone(), line);
            }
        }
    }
    let mut queue: VecDeque<_> = seeds.iter().cloned().collect();
    let mut visited = seeds.clone();
    let mut results = BTreeMap::new();
    let mut parents = BTreeMap::new();
    let mut hits = 0;
    let mut dependencies: BTreeMap<String, Vec<String>> = BTreeMap::new();
    while let Some(file) = queue.pop_front() {
        let is_test = inline.contains(&file)
            || if selection.is_some() {
                runnable_test(&file)
            } else {
                test_path(&file)
            };
        hits += usize::from(is_test);
        if !tests || is_test {
            let kind = if seeds.contains(&file) {
                "changed"
            } else {
                "dependent"
            };
            let row = if paths_only {
                String::new()
            } else {
                format!("{kind}{}{file}", if is_test { " test " } else { " " })
            };
            results.insert(file.clone(), row);
        }
        for key in aliases(&file) {
            for (importer, line) in edges.get(&key).into_iter().flatten() {
                if selection.is_some() {
                    dependencies
                        .entry(importer.clone())
                        .or_default()
                        .push(file.clone());
                }
                if visited.insert(importer.clone()) {
                    if !paths_only {
                        parents.insert(importer.clone(), (file.clone(), *line));
                    }
                    queue.push_back(importer.clone());
                }
            }
        }
    }
    if let Some(impact) = selection.take() {
        let mut covered: BTreeSet<_> = results.keys().cloned().collect();
        let mut pending: Vec<_> = covered.iter().cloned().collect();
        while let Some(test) = pending.pop() {
            for path in dependencies.get(&test).into_iter().flatten() {
                if covered.insert(path.clone()) {
                    pending.push(path.clone());
                }
            }
        }
        impact.incomplete = skipped != 0
            || !seeds.is_subset(&covered)
            || seeds.iter().any(|file| {
                let path = Path::new(file);
                path.ends_with("conftest.py") || !root.join(path).is_file()
            });
        impact.changed = seeds;
        impact.tests = results.into_keys().collect();
        return Ok(String::new());
    }
    if paths_only && skipped == 0 {
        return Ok(results.into_keys().collect::<Vec<_>>().join("\n"));
    }
    let mut text = format!(
        "{} changed · {} likely dependents · {hits} test files · static imports across {scanned} source files",
        seeds.len(),
        visited.len() - seeds.len()
    );
    if skipped > 0 {
        text.push_str(&format!(" · {skipped} files skipped"));
    }
    // The first BFS parent gives a shortest import chain. Keep shared edges once.
    let mut proof = BTreeSet::new();
    for (path, row) in &results {
        text.push('\n');
        text.push_str(if paths_only { path } else { row });
        let mut current = path;
        while let Some((next, line)) = parents.get(current) {
            if !proof.insert((current, *line, next)) {
                break;
            }
            current = next;
        }
    }
    if !proof.is_empty() {
        text.push_str("\nImport paths (importer:line → dependency)");
        for (source, line, target) in proof {
            text.push_str(&format!("\n{source}:{line} → {target}"));
        }
    }
    Ok(text)
}
