use crate::{Report, cli::Server, discovery::Filters, navigation, query::name, refs, storage};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, ValueEnum};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use url::Url;

mod workspace;

#[derive(Args)]
pub struct Rename {
    file: PathBuf,
    #[arg(help = "Declaration path or one-based LINE:COLUMN (UTF-16)")]
    symbol: String,
    new_name: String,
    #[arg(
        long,
        conflicts_with = "apply",
        help = "Preview replacement positions and new text without writing files"
    )]
    locations: bool,
    #[arg(long)]
    apply: bool,
    #[command(flatten)]
    lsp: Server,
}

#[derive(Clone, Copy, ValueEnum, PartialEq)]
enum Mode {
    Replace,
    Before,
    After,
    Delete,
}

#[derive(Args)]
pub struct Edit {
    file: PathBuf,
    #[arg(help = "Qualified declaration, e.g. Service.save or Service/save[1]")]
    symbol: String,
    #[arg(help = "Delete requires a language server reporting zero references")]
    mode: Mode,
    #[arg(help = "Complete declaration(s), omit to read stdin")]
    text: Option<String>,
    #[arg(long)]
    apply: bool,
    #[command(flatten)]
    lsp: Server,
}

#[derive(Args)]
pub struct Replace {
    needle: String,
    replacement: String,
    path: PathBuf,
    #[arg(long, help = "Use Rust regex syntax and $1 or $name substitutions")]
    regex: bool,
    #[arg(
        long,
        help = "Require this many matches across all files before selecting occurrences"
    )]
    expected: Option<usize>,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Apply only these one-based preview numbers"
    )]
    occurrence: Vec<usize>,
    #[arg(long, help = "Write changes, requires --expected for multiple matches")]
    apply: bool,
    #[command(flatten)]
    filters: Filters,
}

const MAX_FILE: usize = 8 * 1024 * 1024;
const MAX_TOTAL: usize = 64 * 1024 * 1024;

pub fn input(text: Option<&str>) -> Result<String> {
    if let Some(s) = text {
        return Ok(s.to_owned());
    }
    let mut buf = String::new();
    io::stdin()
        .take(MAX_FILE as u64 + 1)
        .read_to_string(&mut buf)?;
    ensure!(buf.len() <= MAX_FILE, "input exceeds 8 MiB");
    Ok(buf)
}

fn target(root: &Path, path: &Path) -> Result<PathBuf> {
    let p = path.canonicalize().with_context(|| name(path))?;
    let rel = p.strip_prefix(root).context("edit outside workspace")?;
    ensure!(
        path.symlink_metadata()?.is_file() && p.is_file(),
        "expected a regular file"
    );
    ensure!(
        !rel.components()
            .any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case(".git")),
        "cannot edit Git metadata"
    );
    ensure!(
        p.metadata()?.len() <= MAX_FILE as u64,
        "file exceeds 8 MiB: {}",
        name(rel)
    );
    Ok(p)
}

fn read(p: &Path) -> Result<String> {
    let text = fs::read_to_string(p).with_context(|| name(p))?;
    ensure!(!text.contains('\0'), "binary file: {}", name(p));
    Ok(text)
}

struct Change {
    path: PathBuf,
    old: String,
    new: String,
}

fn stage(path: &Path, text: &str) -> Result<NamedTempFile> {
    let mut tmp = NamedTempFile::new_in(path.parent().context("missing directory")?)?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file()
        .set_permissions(path.metadata()?.permissions())?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

fn validate_changes(root: &Path, changes: &[Change]) -> Result<()> {
    ensure!(!changes.is_empty(), "no changes");
    for c in changes {
        ensure!(
            c.new.len() <= MAX_FILE && !c.new.contains('\0'),
            "invalid or oversized output"
        );
        if navigation::language(&c.path).is_some()
            && navigation::definitions(&c.path, &c.new)?.damaged
        {
            bail!(
                "syntax errors after edit in {}",
                name(c.path.strip_prefix(root)?)
            );
        }
    }
    Ok(())
}

fn finish(
    root: &Path,
    changes: Vec<Change>,
    details: String,
    apply: bool,
    compact: bool,
) -> Result<Report> {
    validate_changes(root, &changes)?;
    if apply {
        let staged = changes
            .iter()
            .map(|c| stage(&c.path, &c.new))
            .collect::<Result<Vec<_>>>()?;
        for (i, (c, tmp)) in changes.iter().zip(staged).enumerate() {
            let publish = || -> Result<()> {
                ensure!(
                    target(root, &c.path)? == c.path && read(&c.path)? == c.old,
                    "changed during edit: {}",
                    name(&c.path)
                );
                tmp.persist(&c.path)?;
                Ok(())
            };
            if let Err(err) = publish() {
                let mut failed = vec![];
                for prior in changes[..i].iter().rev() {
                    if read(&prior.path).ok().as_ref() != Some(&prior.new)
                        || stage(&prior.path, &prior.old)
                            .and_then(|f| Ok(f.persist(&prior.path)?))
                            .is_err()
                    {
                        failed.push(name(&prior.path));
                    }
                }
                ensure!(
                    failed.is_empty(),
                    "{err:#}; rollback failed for {}",
                    failed.join(", ")
                );
                return Err(err);
            }
        }
    }
    let action = if apply {
        "Applied"
    } else {
        "Preview (use --apply to write)"
    };
    if compact && changes.len() == 1 {
        return Ok(Report::ok(format!("{action}\n{details}")));
    }
    Ok(Report::ok(format!(
        "{action} · {} file(s)\n{details}",
        changes.len()
    )))
}

fn snippet(text: &str) -> String {
    let mut s = text.escape_debug().take(181).collect::<String>();
    crate::clip(&mut s, 180, "…");
    s
}

pub fn symbol(opts: &Edit, compact: bool) -> Result<Report> {
    let root = storage::project()?;
    let path = target(&root, &opts.file)?;
    let old = read(&path)?;
    let sym = if navigation::language(&path).is_some() {
        navigation::declaration_at(&path, &old, &opts.symbol)?
    } else {
        refs::server_declaration(&opts.lsp, &root, &path, &old, &opts.symbol)?
    };
    let mut range = sym.bytes;
    if matches!(opts.mode, Mode::Before | Mode::Delete) {
        range.start = sym.attached_start;
    }
    let start = old[..range.start].rfind('\n').map_or(0, |i| i + 1);
    let indent = &old[start..range.start];
    let newline = if old.contains("\r\n") { "\r\n" } else { "\n" };
    let replacement = if opts.mode == Mode::Delete {
        ensure!(
            opts.text.is_none(),
            "delete does not accept replacement text"
        );
        refs::ensure_unused(&opts.lsp, &root, &path, &old, sym.name_offset)?;
        let tail = &old[range.end..];
        if indent.trim().is_empty() && tail.split('\n').next().unwrap_or("").trim().is_empty() {
            range.start = start;
            range.end += tail.find('\n').map_or(tail.len(), |i| i + 1);
        }
        String::new()
    } else {
        let body = input(opts.text.as_deref())?;
        ensure!(
            !body.trim().is_empty(),
            "empty edit · use delete for checked removal"
        );
        let body = body.trim_end_matches(['\r', '\n']).replace("\r\n", "\n");
        let body = if !indent.is_empty() && indent.trim().is_empty() {
            let prefix = if body.starts_with(indent) { "" } else { indent };
            body.split('\n')
                .enumerate()
                .map(|(i, s)| {
                    if i == 0 {
                        s.strip_prefix(indent).unwrap_or(s).to_owned()
                    } else if s.is_empty() {
                        String::new()
                    } else {
                        format!("{prefix}{s}")
                    }
                })
                .collect::<Vec<_>>()
                .join(newline)
        } else {
            body.replace('\n', newline)
        };
        match opts.mode {
            Mode::Replace => body,
            Mode::Before | Mode::After => {
                ensure!(
                    indent.trim().is_empty(),
                    "insert requires a standalone declaration"
                );
                if opts.mode == Mode::Before {
                    range.end = range.start;
                    format!("{body}{newline}{indent}")
                } else {
                    let tail = &old[range.end..];
                    let suffix = tail.split('\n').next().unwrap_or("").trim_end_matches('\r');
                    ensure!(
                        suffix.trim().is_empty()
                            || suffix.trim_start().starts_with("//")
                            || suffix.trim_start().starts_with('#'),
                        "unexpected text after declaration"
                    );
                    range.start = range.end + suffix.len();
                    range.end = range.start;
                    format!("{newline}{indent}{body}")
                }
            }
            Mode::Delete => unreachable!(),
        }
    };
    let details = format!(
        "{}:{}-{} {}\n- {}\n+ {}",
        name(path.strip_prefix(&root)?),
        sym.span.0,
        sym.span.1,
        sym.name,
        old[range.clone()].replace('\n', "\n- "),
        replacement.replace('\n', "\n+ ")
    );
    let mut new = old.clone();
    new.replace_range(range, &replacement);
    ensure!(old != new, "no changes");
    finish(
        &root,
        vec![Change { path, old, new }],
        details,
        opts.apply,
        compact,
    )
}

pub fn rename(opts: &Rename, compact: bool) -> Result<Report> {
    let root = storage::project()?;
    let path = target(&root, &opts.file)?;
    let old = read(&path)?;
    ensure!(
        !opts.new_name.is_empty()
            && !opts
                .new_name
                .chars()
                .any(|c| c.is_control() || c.is_whitespace()),
        "expected a new symbol name"
    );
    let started = std::time::SystemTime::now();
    let edits = refs::rename(&opts.lsp, &root, &path, &old, &opts.symbol, &opts.new_name)?;
    ensure!(read(&path)? == old, "target changed during rename");
    let (changes, details) = workspace::plan(&root, &path, &edits, started, opts.locations)?;
    if opts.locations {
        validate_changes(&root, &changes)?;
        return Ok(Report::ok(details.trim_end_matches('\n')));
    }
    finish(&root, changes, details, opts.apply, compact)
}

pub fn replace(opts: &Replace, compact: bool) -> Result<Report> {
    use std::fmt::Write;
    ensure!(!opts.needle.is_empty(), "provide a nonempty pattern");
    let root = storage::project()?;
    ensure!(
        opts.path.canonicalize()?.starts_with(&root),
        "path outside workspace"
    );
    let pattern = if opts.regex {
        opts.needle.clone()
    } else {
        regex::escape(&opts.needle)
    };
    let regex = regex::Regex::new(&pattern)?;
    let files = opts.filters.walk(&opts.path, false)?;
    let mut details = String::new();
    let mut changes = Vec::new();
    let mut count = 0;
    let mut total = 0;
    let selected = opts
        .occurrence
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    let single = opts.path.is_file();
    for candidate in files {
        if !single && !crate::brief::allowed(&candidate) {
            continue;
        }
        let path = target(&root, &candidate)?;
        let old = read(&path)?;
        let mut new = String::new();
        let mut prev = 0;
        let mut scanned = 0;
        let mut line = 1;
        for captures in regex.captures_iter(&old) {
            let hit = captures.get(0).unwrap();
            count += 1;
            ensure!(
                count <= 100_000,
                "more than 100000 matches · narrow the search"
            );
            line += old[scanned..hit.start()]
                .bytes()
                .filter(|&b| b == b'\n')
                .count();
            scanned = hit.start();
            if !selected.is_empty() && !selected.contains(&count) {
                continue;
            }
            new.push_str(&old[prev..hit.start()]);
            let start = new.len();
            if opts.regex {
                captures.expand(&opts.replacement, &mut new);
            } else {
                new.push_str(&opts.replacement);
            }
            ensure!(new.len() <= MAX_FILE, "replacement exceeds 8 MiB");
            writeln!(
                details,
                "#{count} {}:{line} - {} + {}",
                name(path.strip_prefix(&root)?),
                snippet(hit.as_str()),
                snippet(&new[start..])
            )?;
            prev = hit.end();
        }
        if prev > 0 || !new.is_empty() {
            new.push_str(&old[prev..]);
            if old != new {
                total += old.len() + new.len();
                ensure!(total <= MAX_TOTAL, "edit exceeds 64 MiB");
                changes.push(Change { path, old, new });
            }
        }
    }
    ensure!(
        selected.iter().all(|i| *i > 0 && *i <= count),
        "occurrence outside 1..={count}"
    );
    if let Some(n) = opts.expected {
        ensure!(count == n, "expected {n} matches, found {count}");
    } else {
        ensure!(
            !opts.apply || count <= 1,
            "found {count} matches · verify preview and pass --expected {count}"
        );
    }
    finish(
        &root,
        changes,
        format!("{count} matches\n{details}"),
        opts.apply,
        compact,
    )
}
