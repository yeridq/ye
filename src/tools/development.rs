use super::{Output, shell};
mod packages;
use anyhow::{Context, Result, bail, ensure};
use git2::{DiffFormat, DiffOptions, Repository, Status, StatusOptions};
use std::{
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

fn status_path(path: &[u8], quote_high: bool) -> String {
    let mut escaped = String::with_capacity(path.len());
    let quote_high = quote_high || std::str::from_utf8(path).is_err();
    let mut start = 0;
    for (i, &b) in path.iter().enumerate() {
        if b > b' ' && !matches!(b, b'"' | b'\\' | 127) && (b.is_ascii() || !quote_high) {
            continue;
        }
        escaped.push_str(&String::from_utf8_lossy(&path[start..i]));
        start = i + 1;
        match b {
            b' ' => escaped.push(' '),
            b'"' => escaped.push_str("\\\""),
            b'\\' => escaped.push_str("\\\\"),
            7..=13 => {
                escaped.push('\\');
                escaped.push(b"abtnvfr"[(b - 7) as usize] as char);
            }
            _ => write!(escaped, "\\{b:03o}").unwrap(),
        }
    }
    if start == 0 {
        return String::from_utf8_lossy(path).into_owned();
    }
    escaped.push_str(&String::from_utf8_lossy(&path[start..]));
    format!("\"{escaped}\"")
}

pub fn run(name: &str, args: &[String]) -> Result<Output> {
    match name {
        "git" => git(args),
        "npm" => npm(args),
        "npx" => npx(args),
        _ => bail!("unknown development command"),
    }
}

fn git_diff<'a>(repo: &'a Repository, args: &[String]) -> Result<(git2::Diff<'a>, bool, bool)> {
    let mut opts = DiffOptions::new();
    opts.context_lines(1);
    let (mut cached, mut names, mut stats) = (false, false, false);
    let split = args.iter().position(|s| s == "--");
    let mut revisions = Vec::new();
    let mut paths = false;
    for arg in args {
        if paths {
            opts.pathspec(arg);
            continue;
        }
        match arg.as_str() {
            "--cached" | "--staged" => cached = true,
            "--name-only" => names = true,
            "--stat" => stats = true,
            "--" => paths = true,
            "--no-color" => (),
            _ if arg.starts_with('-') => bail!("unsupported diff option {arg}"),
            _ => {
                let path = split.is_none()
                    && (arg.contains(['*', '?', '['])
                        || repo.workdir().is_some_and(|p| p.join(arg).exists())
                        || repo.index()?.get_path(Path::new(arg), 0).is_some());
                if path {
                    ensure!(
                        repo.revparse(arg).is_err(),
                        "ambiguous revision or path {arg}, separate paths with --"
                    );
                    opts.pathspec(arg);
                    paths = true;
                } else {
                    let spec = repo.revparse(arg).with_context(|| {
                        format!("unknown revision {arg}, use -- before path filters")
                    })?;
                    let start = spec.from().context("expected a starting revision")?;
                    if let Some(end) = spec.to() {
                        ensure!(revisions.is_empty(), "expected one revision range");
                        let base = if spec.mode().contains(git2::RevparseMode::MERGE_BASE) {
                            let oid = repo.merge_base(
                                start.peel_to_commit()?.id(),
                                end.peel_to_commit()?.id(),
                            )?;
                            repo.find_commit(oid)?.tree()?
                        } else {
                            start.peel_to_tree()?
                        };
                        revisions.extend([base, end.peel_to_tree()?]);
                    } else {
                        revisions.push(start.peel_to_tree()?);
                    }
                }
            }
        }
    }
    let diff = match (cached, revisions.as_slice()) {
        (true, []) => {
            let head = repo.head().ok().map(|h| h.peel_to_tree()).transpose()?;
            repo.diff_tree_to_index(head.as_ref(), None, Some(&mut opts))?
        }
        (true, [tree]) => repo.diff_tree_to_index(Some(tree), None, Some(&mut opts))?,
        (false, []) => repo.diff_index_to_workdir(None, Some(&mut opts))?,
        (false, [tree]) => repo.diff_tree_to_workdir_with_index(Some(tree), Some(&mut opts))?,
        (false, [a, b]) => repo.diff_tree_to_tree(Some(a), Some(b), Some(&mut opts))?,
        _ => bail!("expected up to two revisions, or one with --cached"),
    };
    Ok((diff, names, stats))
}

fn git(mut args: &[String]) -> Result<Output> {
    let mut path = PathBuf::from(".");
    while args.first().is_some_and(|a| a == "-C") {
        path.push(args.get(1).context("missing directory")?);
        args = &args[2..];
    }
    let (op, args) = args.split_first().context("expected a Git operation")?;
    if op == "--version" || op == "version" {
        let (a, b, c) = git2::Version::get().libgit2_version();
        return Ok(Output::line(format!("ye git · libgit2 {a}.{b}.{c}")));
    }
    if op == "init" {
        ensure!(
            args.len() <= 1 && !args.first().is_some_and(|a| a.starts_with('-')),
            "use git init [DIR]"
        );
        if let Some(dir) = args.first() {
            path.push(dir);
        }
        return Ok(Output::line(Repository::init(path)?.path().display()));
    }
    let repo = Repository::discover(&path)?;
    let mut text = String::new();
    match op.as_str() {
        "status" => {
            let mut opts = StatusOptions::new();
            ensure!(
                args.iter().all(|a| matches!(
                    a.as_str(),
                    "-s" | "--short"
                        | "-u"
                        | "-uall"
                        | "-uno"
                        | "-unormal"
                        | "--untracked-files=all"
                        | "--untracked-files=no"
                        | "--untracked-files=normal"
                )),
                "unsupported status options, use ye native -- git status ..."
            );
            opts.include_untracked(
                !args
                    .iter()
                    .any(|s| matches!(s.as_str(), "-uno" | "--untracked-files=no")),
            )
            .recurse_untracked_dirs(
                args.iter()
                    .any(|s| matches!(s.as_str(), "-u" | "-uall" | "--untracked-files=all")),
            )
            .renames_head_to_index(true);
            let quote_high = repo.config()?.get_bool("core.quotepath").unwrap_or(true);
            let entries = repo.statuses(Some(&mut opts))?;
            for entry in entries.iter() {
                let s = entry.status();
                let code = if s.contains(Status::WT_NEW) {
                    "??".to_owned()
                } else if s.contains(Status::CONFLICTED) {
                    "UU".into()
                } else {
                    let letter = |flags: [Status; 5]| {
                        flags
                            .iter()
                            .zip(['A', 'D', 'M', 'R', 'T'])
                            .find(|(f, _)| s.contains(**f))
                            .map_or(' ', |pair| pair.1)
                    };
                    format!(
                        "{}{}",
                        letter([
                            Status::INDEX_NEW,
                            Status::INDEX_DELETED,
                            Status::INDEX_MODIFIED,
                            Status::INDEX_RENAMED,
                            Status::INDEX_TYPECHANGE
                        ]),
                        letter([
                            Status::WT_NEW,
                            Status::WT_DELETED,
                            Status::WT_MODIFIED,
                            Status::WT_RENAMED,
                            Status::WT_TYPECHANGE
                        ])
                    )
                };
                let path = if s.contains(Status::INDEX_RENAMED)
                    && let Some(delta) = entry.head_to_index()
                    && let Some(old) = delta.old_file().path_bytes()
                    && let Some(new) = delta.new_file().path_bytes()
                {
                    format!(
                        "{} -> {}",
                        status_path(old, quote_high),
                        status_path(new, quote_high)
                    )
                } else {
                    status_path(entry.path_bytes(), quote_high)
                };
                writeln!(text, "{code} {path}").unwrap();
            }
        }
        "diff" => {
            let (diff, names, stats) = git_diff(&repo, args)?;
            if stats {
                let s = diff.stats()?;
                text = format!(
                    "{} files +{} -{}\n",
                    s.files_changed(),
                    s.insertions(),
                    s.deletions()
                );
            } else {
                diff.print(
                    if names {
                        DiffFormat::NameOnly
                    } else {
                        DiffFormat::Patch
                    },
                    |_, _, line| {
                        if matches!(line.origin(), '+' | '-' | ' ') {
                            text.push(line.origin());
                        }
                        text.push_str(&String::from_utf8_lossy(line.content()));
                        true
                    },
                )?;
            }
        }
        "branch" if args == ["--show-current"] => {
            let head = repo.find_reference("HEAD")?;
            let Some(name) = head
                .symbolic_target_bytes()
                .and_then(|s| s.strip_prefix(b"refs/heads/"))
            else {
                return Ok(Output::default());
            };
            let mut line = name.to_vec();
            line.push(b'\n');
            return Ok(Output::bytes(line));
        }
        "rev-parse" if args == ["--show-toplevel"] => {
            let root = repo.workdir().context("bare repository")?;
            text = format!(
                "{}\n",
                crate::query::name(root.components().collect::<PathBuf>().as_path())
            )
        }
        "rev-parse" if args == ["--is-inside-work-tree"] || args == ["--is-inside-git-dir"] => {
            let cwd = path.canonicalize()?;
            let git_dir = cwd.starts_with(repo.path().canonicalize()?);
            let result = if args[0] == "--is-inside-git-dir" {
                git_dir
            } else if let Some(root) = repo.workdir() {
                !git_dir && cwd.starts_with(root.canonicalize()?)
            } else {
                false
            };
            return Ok(Output::line(result));
        }
        "rev-parse" if args == ["--is-bare-repository"] => {
            return Ok(Output::line(repo.is_bare()));
        }
        "rev-parse" => {
            let mut rev = None;
            let mut short = false;
            for arg in args {
                match arg.as_str() {
                    "--short" => short = true,
                    "--verify" => {}
                    s if !s.starts_with('-') && rev.is_none() => rev = Some(s),
                    _ => {
                        bail!("unsupported rev-parse arguments, use ye native -- git rev-parse ...")
                    }
                }
            }
            if args.is_empty() {
                return Ok(Output::default());
            }
            let object = repo.revparse_single(rev.context("expected a revision")?)?;
            if short {
                let id = object.short_id()?;
                return Ok(Output::line(id.as_str().context("invalid object ID")?));
            }
            return Ok(Output::line(object.id()));
        }
        "log" => {
            let mut max = 10usize;
            let mut it = args.iter();
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "-n" => max = it.next().context("missing count")?.parse()?,
                    "--oneline" => {}
                    _ if arg.starts_with('-') => {
                        max = arg
                            .trim_start_matches('-')
                            .trim_start_matches('n')
                            .parse()?
                    }
                    _ => bail!("expected git log -n N"),
                }
            }
            let mut walk = repo.revwalk()?;
            walk.push_head()?;
            for oid in walk.take(max) {
                let commit = repo.find_commit(oid?)?;
                text.push_str(&format!(
                    "{} {}\n",
                    &commit.id().to_string()[..7],
                    commit.summary()?.unwrap_or_default()
                ));
            }
        }
        "ls-files" => {
            let mut options = true;
            let mut zero = false;
            let mut full = false;
            let mut specs = Vec::new();
            for arg in args {
                match arg.as_str() {
                    "--" if options => options = false,
                    "-z" if options => zero = true,
                    "-c" | "--cached" if options => {}
                    "--full-name" if options => full = true,
                    s => {
                        ensure!(
                            !(options && s.starts_with('-'))
                                && !s.starts_with(':')
                                && !s.is_empty(),
                            "unsupported ls-files argument, use ye native -- git ls-files ..."
                        );
                        let normalized = s.replace('\\', "/");
                        ensure!(
                            !Path::new(&normalized).is_absolute()
                                && !normalized.split('/').any(|part| part == ".."),
                            "use ye native -- git ls-files for paths outside this directory"
                        );
                        let name = normalized.trim_start_matches("./");
                        specs.push(if name.is_empty() || name == "." {
                            "*".to_owned()
                        } else {
                            name.to_owned()
                        });
                    }
                }
            }
            let root = repo
                .workdir()
                .context("expected a Git worktree")?
                .canonicalize()?;
            let cwd = path.canonicalize()?;
            let prefix = cwd.strip_prefix(root)?;
            let filter = (!specs.is_empty())
                .then(|| git2::Pathspec::new(&specs))
                .transpose()?;
            for file in repo.index()?.iter() {
                let name = std::str::from_utf8(&file.path)?;
                let Ok(local) = Path::new(name).strip_prefix(prefix) else {
                    continue;
                };
                if filter
                    .as_ref()
                    .is_some_and(|p| !p.matches_path(local, git2::PathspecFlags::USE_CASE))
                {
                    continue;
                }
                text.push_str(if full {
                    name
                } else {
                    local.to_str().context("invalid Git path")?
                });
                text.push(if zero { '\0' } else { '\n' });
            }
        }
        "show" => {
            let object = repo.revparse_single(args.first().map_or("HEAD", String::as_str))?;
            if let Some(blob) = object.as_blob() {
                return Ok(Output::bytes(blob.content()));
            }
            text.push_str(
                object
                    .as_commit()
                    .context("expected commit or blob")?
                    .message()
                    .unwrap_or_default(),
            );
        }
        _ => bail!(
            "native git supports status, diff, branch --show-current, rev-parse, log, ls-files, show and init"
        ),
    }
    Ok(Output::bytes(text))
}

fn npm(args: &[String]) -> Result<Output> {
    let op = args.first().map(String::as_str).unwrap_or("run");
    if matches!(op, "install" | "i" | "ci") {
        return packages::install(&args[1..]);
    }
    if matches!(op, "--version" | "-v") {
        return Ok(Output::line(concat!("ye npm ", env!("CARGO_PKG_VERSION"))));
    }
    let pkg: serde_json::Value =
        serde_json::from_slice(&fs::read("package.json").context("package.json")?)?;
    if op == "pkg" && args.get(1).is_some_and(|a| a == "get") {
        let mut value = &pkg;
        if let Some(field) = args.get(2) {
            for part in field.split('.') {
                value = &value[part];
            }
        }
        return Ok(Output::line(value));
    }
    if matches!(op, "list" | "ls") {
        let mut output = String::new();
        for section in ["dependencies", "devDependencies", "optionalDependencies"] {
            if let Some(deps) = pkg[section].as_object() {
                for (dep, requested) in deps {
                    let actual = fs::read(Path::new("node_modules").join(dep).join("package.json"))
                        .ok()
                        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
                    let version = actual.as_ref().and_then(|v| v["version"].as_str());
                    output.push_str(&format!(
                        "{dep} {}\n",
                        version.map_or_else(|| format!("missing {requested}"), str::to_owned)
                    ));
                }
            }
        }
        return Ok(Output::bytes(output));
    }
    let scripts = pkg["scripts"]
        .as_object()
        .context("no scripts in package.json")?;
    let (name, rest) = match op {
        "run" | "run-script" if args.len() <= 1 => {
            return Ok(Output::line(
                scripts.keys().cloned().collect::<Vec<_>>().join(" "),
            ));
        }
        "run" | "run-script" => (&args[1][..], &args[2..]),
        "test" | "start" | "stop" | "restart" => (op, &args[1..]),
        "t" => ("test", &args[1..]),
        _ => bail!("native npm supports run, start, test, stop, restart, ls and pkg get"),
    };
    let source = scripts
        .get(name)
        .and_then(|s| s.as_str())
        .context("unknown package script")?;
    let extra = rest.strip_prefix(&["--".to_string()]).unwrap_or(rest);
    if let Some(simple) = simple_script(source, extra)? {
        return Ok(simple);
    }
    shell::script(&format!("{source} \"$@\""), extra)
}

fn simple_script(source: &str, extra: &[String]) -> Result<Option<Output>> {
    let words = shell_words::split(source)?;
    let Some((name, args)) = words.split_first() else {
        return Ok(Some(Output::default()));
    };
    if args
        .iter()
        .any(|a| matches!(a.as_str(), "&&" | "||" | "|" | ";" | ">" | "<"))
    {
        return Ok(None);
    }
    let args = args.iter().chain(extra).cloned().collect::<Vec<_>>();
    Ok(match name.as_str() {
        "tsc" => Some(typecheck(&args)?),
        "tsx" => Some(shell::builtin("ts", &args)?),
        "npx" => Some(npx(&args)?),
        "node" | "python" => Some(shell::builtin(name, &args)?),
        _ => None,
    })
}

fn npx(args: &[String]) -> Result<Output> {
    let mut it = args
        .iter()
        .skip_while(|a| matches!(a.as_str(), "-y" | "--yes" | "--no-install"));
    let cmd = it.next().context("npx tsx FILE or npx tsc --noEmit")?;
    let args = it.cloned().collect::<Vec<_>>();
    match cmd.as_str() {
        "-v" | "--version" => Ok(Output::line(concat!("ye npx ", env!("CARGO_PKG_VERSION")))),
        "tsx" => shell::builtin("ts", &args),
        "tsc" => typecheck(&args),
        _ => bail!("native npx supports tsx and tsc"),
    }
}

fn typecheck(args: &[String]) -> Result<Output> {
    let mut it = args.iter();
    let mut selected = Vec::new();
    let mut project = None;
    let mut strict = false;
    let mut skip_lib_check = false;
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--noEmit" => {}
            "--skipLibCheck" => skip_lib_check = true,
            "--strict" => strict = true,
            "--version" | "-v" => return Ok(Output::line("tsrs 7.1.0-rc.4")),
            "--pretty" => {
                if it
                    .clone()
                    .next()
                    .is_some_and(|a| matches!(a.as_str(), "true" | "false"))
                {
                    it.next();
                }
            }
            "--project" | "-p" => {
                project = Some(PathBuf::from(it.next().context("missing project")?))
            }
            _ if arg.starts_with('-') => bail!("unsupported tsc option {arg}"),
            _ => selected.push(PathBuf::from(arg)),
        }
    }
    let report = crate::typecheck::once(project, selected, strict, skip_lib_check)?;
    Ok(if report.code == 0 {
        Output::line(report.text)
    } else {
        Output::fail(report.code, report.text)
    })
}
