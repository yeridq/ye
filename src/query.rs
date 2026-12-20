pub(crate) mod recent;
pub(crate) mod session;
use crate::discovery::Filters;
use crate::documents::DocumentSearch;
use crate::{
    Item, Report,
    cli::{BatchOp, Cli, Find, Lines, Query},
    navigation, replay,
};
use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch, sinks::Lossy};
use rayon::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock},
};

type Listing = OnceLock<Result<Vec<PathBuf>, String>>;
#[derive(Default)]
struct Snapshot {
    bytes: Vec<u8>,
    declarations: OnceLock<Result<navigation::Declarations, String>>,
    outline: OnceLock<Result<navigation::Outline, String>>,
}
impl Snapshot {
    fn text(&self, path: &Path) -> Result<&str> {
        std::str::from_utf8(&self.bytes).with_context(|| name(path))
    }
    fn declarations(&self, path: &Path) -> Result<&navigation::Declarations> {
        self.declarations
            .get_or_init(|| {
                self.text(path)
                    .and_then(|src| navigation::Declarations::new(path, src))
                    .map_err(|e| format!("{e:#}"))
            })
            .as_ref()
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}
#[derive(Default)]
pub struct Index {
    listings: Mutex<HashMap<PathBuf, Arc<Listing>>>,
    shared: HashMap<PathBuf, OnceLock<Option<Arc<Snapshot>>>>,
    cache: Option<Arc<session::Cache>>,
}
impl Index {
    fn for_batch(ops: &[Query]) -> Self {
        let mut index = Self::default();
        let mut seen = HashSet::new();
        for op in ops {
            if let Query::Read { file, .. }
            | Query::Locate { path: file, .. }
            | Query::Def { path: file, .. } = op
                && !seen.insert(file)
            {
                index.shared.entry(file.clone()).or_default();
            }
        }
        index
    }

    fn snapshot(&self, path: &Path) -> Option<Arc<Snapshot>> {
        if let Some(cache) = &self.cache {
            return cache.snapshot(path);
        }
        self.shared
            .get(path)?
            .get_or_init(|| {
                // Don't eagerly load large files or streams just to serve a range.
                let meta = path.metadata().ok()?;
                if !meta.is_file() || meta.len() > 512 * 1024 {
                    return None;
                }
                fs::read(path).ok().map(|bytes| {
                    Arc::new(Snapshot {
                        bytes,
                        ..Default::default()
                    })
                })
            })
            .clone()
    }

    fn files(&self, path: &Path) -> Result<Arc<Listing>> {
        let listing = self
            .listings
            .lock()
            .unwrap()
            .entry(path.into())
            .or_default()
            .clone();
        let result = listing.get_or_init(|| discover(path).map_err(|e| e.to_string()));
        if let Err(e) = result {
            bail!("{e}")
        }
        Ok(listing)
    }
}
pub(crate) fn discover(path: &Path) -> Result<Vec<PathBuf>> {
    if path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return Ok(vec![path.to_owned()]);
    }
    Filters::default().walk(path, false)
}
pub(crate) fn name(p: &Path) -> String {
    p.strip_prefix(".")
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

fn read(
    file: &Path,
    range: Option<Lines>,
    symbol: Option<&str>,
    cli: &Cli,
    index: &Index,
) -> Result<Report> {
    let snapshot = index.snapshot(file);
    if let Some(sym) = symbol {
        let owned;
        let (src, span) = if let Some(snapshot) = &snapshot {
            (
                snapshot.text(file)?,
                snapshot.declarations(file)?.get(file, sym)?.span,
            )
        } else {
            owned = fs::read_to_string(file).with_context(|| name(file))?;
            (owned.as_str(), navigation::locate(file, &owned, sym)?)
        };
        let mut text = read_lines(src.as_bytes(), file, Some(span), cli)?;
        if cli.compact() && matches!(cli.action, crate::Action::Batch { .. }) {
            text.insert_str(0, &format!("{}:{}-{}\n", name(file), span.0, span.1));
        }
        return Ok(recent::read(cli, file, Some(span), text));
    }
    let text = if let Some(snapshot) = snapshot {
        read_lines(snapshot.bytes.as_slice(), file, range, cli)?
    } else {
        let f = fs::File::open(file).with_context(|| name(file))?;
        let input = range_reader(f, range.map_or(1, |span| span.0));
        read_lines(input, file, range, cli)?
    };
    Ok(recent::read(cli, file, range, text))
}

fn range_reader(file: fs::File, first: usize) -> BufReader<fs::File> {
    if first > 2048 {
        BufReader::with_capacity(64 * 1024, file)
    } else {
        BufReader::new(file)
    }
}

fn skip_lines(input: &mut impl BufRead, mut left: usize) -> io::Result<()> {
    while left > 64 {
        let bytes = match input.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        if bytes.is_empty() {
            return Ok(());
        }
        let count = memchr::memchr_iter(b'\n', bytes).count();
        if count >= left {
            break;
        }
        let len = bytes.len();
        input.consume(len);
        left -= count;
    }
    for _ in 0..left {
        if input.skip_until(b'\n')? == 0 {
            break;
        }
    }
    Ok(())
}

struct RangeOutput {
    span: Lines,
    text: String,
    check_at: usize,
    done: bool,
}
impl RangeOutput {
    fn new(span: Lines, cli: &Cli) -> Self {
        Self {
            span,
            text: String::new(),
            check_at: (cli.budget as usize).saturating_mul(4),
            done: false,
        }
    }
    fn push(&mut self, n: usize, line: &str, cli: &Cli) {
        if self.done || n < self.span.0 {
            return;
        }
        let i = n - self.span.0;
        if i > 0 {
            self.text.push('\n');
        }
        if cli.compact() {
            if !cli.plain_read && i.is_multiple_of(10) {
                let _ = write!(self.text, "{n} ");
            }
        } else if !cli.raw {
            let _ = write!(self.text, "{n} | ");
        }
        self.text.push_str(
            line.strip_suffix("\r\n")
                .or_else(|| line.strip_suffix('\n'))
                .unwrap_or(line),
        );
        self.done = n == self.span.1 || enough(&self.text, &mut self.check_at, cli);
    }
}

fn ranges(
    mut input: impl BufRead,
    file: &Path,
    spans: &[Lines],
    cli: &Cli,
    whole_file: bool,
) -> Vec<Result<String>> {
    let mut outputs: Vec<_> = spans
        .iter()
        .map(|&span| RangeOutput::new(span, cli))
        .collect();
    let mut line = String::new();
    let first = spans.iter().map(|span| span.0).min().unwrap_or(1);
    let mut n = first - 1;
    let mut failure = skip_lines(&mut input, n).err();
    while failure.is_none() && outputs.iter().any(|r| !r.done) {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) => break,
            Err(e) => {
                failure = Some(e);
                break;
            }
            Ok(_) => n += 1,
        }
        for r in &mut outputs {
            r.push(n, &line, cli);
        }
    }
    outputs
        .into_iter()
        .map(|r| {
            if !r.done
                && let Some(e) = &failure
            {
                bail!("{}: {e}", name(file));
            }
            ensure!(
                n >= r.span.0 || (n == 0 && whole_file),
                "{} has no line {}",
                name(file),
                r.span.0
            );
            Ok(r.text)
        })
        .collect()
}

fn read_plain(mut input: impl Read, file: &Path, budget: usize) -> Result<String> {
    let mut bytes = Vec::new();
    let mut chunk = budget.saturating_add(2);
    loop {
        let n = (&mut input)
            .take(chunk as u64)
            .read_to_end(&mut bytes)
            .with_context(|| name(file))?;
        if n < chunk {
            break;
        }
        let end = match str::from_utf8(&bytes) {
            Ok(_) => bytes.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(e) => return Err(e).with_context(|| name(file)),
        };
        if crate::text::clean_log(&bytes[..end])
            .chars()
            .nth(budget)
            .is_some()
        {
            bytes.truncate(end);
            break;
        }
        chunk = chunk.saturating_mul(2);
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    String::from_utf8(bytes).with_context(|| name(file))
}

fn read_lines(input: impl BufRead, file: &Path, range: Option<Lines>, cli: &Cli) -> Result<String> {
    if range.is_none() && cli.compact() {
        return read_plain(input, file, cli.budget as usize);
    }
    ranges(
        input,
        file,
        &[range.unwrap_or(Lines(1, usize::MAX))],
        cli,
        range.is_none(),
    )
    .pop()
    .unwrap()
}

pub(crate) fn enough(text: &str, check_at: &mut usize, cli: &Cli) -> bool {
    if cli.raw || text.len() <= *check_at {
        return false;
    }
    *check_at = text.len().saturating_mul(2);
    crate::clean(text.as_bytes())
        .chars()
        .nth(cli.budget as usize)
        .is_some()
}

fn installed_git(root: &Path, launcher: &Path) -> Option<Command> {
    let cmd = root.join("cmd/git.exe");
    let bin = root.join("bin/git.exe");
    if !root.is_absolute()
        || (launcher != cmd && launcher != bin)
        || !root.join("etc/install-options.txt").is_file()
        || !root.join("usr/bin/sh.exe").is_file()
    {
        return None;
    }
    for path in [&cmd, &bin] {
        let meta = fs::symlink_metadata(path).ok()?;
        if !meta.is_file() || meta.len() > 256 * 1024 {
            return None;
        }
    }
    if fs::read(cmd).ok()? != fs::read(bin).ok()? {
        return None;
    }
    let mut runtimes = ["ucrt64/bin", "mingw64/bin"]
        .map(|folder| root.join(folder))
        .into_iter()
        .filter(|dir| dir.join("git.exe").is_file());
    let runtime = runtimes.next()?;
    if runtimes.next().is_some() {
        return None;
    }
    let mut path = std::env::join_paths([&runtime, &root.join("usr/bin")]).ok()?;
    path.push(";");
    path.push(std::env::var_os("PATH")?);
    let mut command = Command::new(runtime.join("git.exe"));
    command.env("PATH", path);
    Some(command)
}

fn git_command(args: &[&str]) -> Command {
    if cfg!(windows)
        && matches!(args, ["status" | "diff", ..])
        && let Some(base) = std::env::var_os("ProgramFiles")
        && let Ok(launcher) = which::which("git.exe")
        && let Some(command) = installed_git(&Path::new(&base).join("Git"), &launcher)
    {
        return command;
    }
    Command::new("git")
}

pub(crate) fn git(args: &[&str], path: Option<&Path>) -> Result<String> {
    let mut git = git_command(args);
    git.args([
        "--no-pager",
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "color.ui=false",
        "-c",
        "core.quotePath=false",
    ])
    .args(args);
    if let Some(p) = path {
        git.arg("--").arg(p);
    }
    let out = git.output().context("start git")?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr).trim_end()
    );
    Ok(String::from_utf8_lossy(&out.stdout)
        .trim_end_matches(['\r', '\n'])
        .to_owned())
}
// Starting Rayon costs more than a small, direct read. Keep small batches on the caller.
pub(crate) fn visit<T: Send>(
    files: &[PathBuf],
    min_parallel: usize,
    f: impl Fn(&PathBuf) -> Result<T> + Sync + Send,
) -> Result<Vec<T>> {
    if files.len() < min_parallel {
        files.iter().map(f).collect()
    } else {
        pool();
        files.par_iter().map(f).collect()
    }
}
struct MatchingLines {
    count: u64,
    first_only: bool,
}

impl Sink for MatchingLines {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, _: &SinkMatch<'_>) -> io::Result<bool> {
        self.count += 1;
        Ok(!self.first_only)
    }
}

fn find(index: &Index, search: &Find, cli: &Cli) -> Result<Report> {
    if search.filters.active() {
        if let [root] = search.paths.as_slice() {
            let mut files = search.filters.walk(root, false)?;
            let explicit = files.len() == 1 && files[0] == *root;
            for file in &mut files {
                if let Ok(relative) = file.strip_prefix(".") {
                    *file = relative.to_owned();
                }
            }
            return find_in(&files, search, cli, explicit);
        }
        let mut files = Vec::new();
        for root in &search.paths {
            files.extend(
                search
                    .filters
                    .walk(root, false)?
                    .into_iter()
                    .map(|p| p.strip_prefix(".").unwrap_or(&p).to_owned()),
            );
        }
        files.sort_unstable();
        files.dedup();
        return find_in(&files, search, cli, false);
    }
    if let [path] = search.paths.as_slice() {
        let listing = index.files(path)?;
        let files = listing.get().unwrap().as_ref().unwrap();
        return find_in(files, search, cli, files.len() == 1 && files[0] == *path);
    }
    let mut files = Vec::new();
    for path in &search.paths {
        let listing = index.files(path)?;
        files.extend(
            listing
                .get()
                .unwrap()
                .as_ref()
                .unwrap()
                .iter()
                .map(|p| p.strip_prefix(".").unwrap_or(p).to_owned()),
        );
    }
    files.sort_unstable();
    files.dedup();
    find_in(&files, search, cli, false)
}

fn display_line<'a>(line: &'a str, search: &Find) -> std::borrow::Cow<'a, str> {
    let line = line.trim_end_matches(['\n', '\r']);
    if let Some(max) = search.max_columns
        && line.len() > max as usize
        && let Some((i, _)) = line.char_indices().nth(max as usize)
    {
        return if search.max_columns_preview {
            format!("{}…", &line[..i]).into()
        } else {
            "[omitted long line]".into()
        };
    }
    line.into()
}

fn selected_hits(
    files: &[PathBuf],
    search: &Find,
    re: &grep_regex::RegexMatcher,
    cli: &Cli,
    explicit: bool,
) -> Result<Report> {
    let mut window = search.selection.window();
    let mut scanner = SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(0))
        .build();
    let mut text = String::new();
    let mut previous = None;
    let mut check_at = cli.budget as usize;
    let mut emit = |(index, n, line): (usize, u64, String)| {
        if previous.is_some() {
            text.push('\n');
        }
        if !search.plain {
            if previous != Some(index) && !(cli.compact() && explicit) {
                let _ = writeln!(text, "{}", name(&files[index]));
            }
            let sep = if cli.compact() { " " } else { " | " };
            let _ = write!(text, "{n}{sep}");
        }
        previous = Some(index);
        text.push_str(&line);
        !enough(&text, &mut check_at, cli)
    };
    let mut more = true;
    for (index, path) in files.iter().enumerate() {
        if window.done() || !more {
            break;
        }
        scanner
            .scan_file(
                search.documents,
                re,
                path,
                Lossy(|n, line| {
                    if let Some(row) = window.push(|| {
                        (
                            index,
                            n,
                            search.selection.project(&display_line(line, search)),
                        )
                    }) {
                        more = emit(row);
                    }
                    Ok(more && !window.done())
                }),
            )
            .with_context(|| name(path))?;
    }
    for row in window.pending {
        if !emit(row) {
            break;
        }
    }
    if previous.is_none() && cli.raw {
        return Ok(Report {
            code: 1,
            passthrough: true,
            ..Default::default()
        });
    }
    if previous.is_none() && !search.plain {
        return Ok(Report::ok("No matches"));
    }
    Ok(Report {
        passthrough: previous.is_none() && !cli.json,
        ..Report::ok(text)
    })
}

#[derive(Default)]
struct SearchBlock {
    text: String,
    empty_match: bool,
    original: Option<String>,
    check_at: usize,
}

impl SearchBlock {
    fn retain_original(&mut self, changed: bool, cli: &Cli, append: impl FnOnce(&mut String)) {
        if changed && self.original.is_none() {
            self.original = Some(self.text.clone());
            self.check_at = cli.budget as usize;
        }
        if self.check_at != usize::MAX
            && let Some(original) = &mut self.original
        {
            append(original);
            if enough(original, &mut self.check_at, cli) {
                self.check_at = usize::MAX;
            }
        }
    }

    fn append(&mut self, block: Self, cli: &Cli) {
        if self.text.is_empty() {
            *self = block;
            return;
        }
        self.retain_original(block.original.is_some(), cli, |original| {
            original.push('\n');
            original.push_str(block.original.as_deref().unwrap_or(&block.text));
        });
        self.text.push('\n');
        self.text.push_str(&block.text);
    }

    fn exceeds_window(&self, limit: usize) -> bool {
        self.check_at == usize::MAX
            && self.text.len() > limit / 2
            && self.text.chars().count() > limit / 2
    }

    fn finish(self, limit: usize) -> String {
        if let Some(original) = self.original
            && original.len() >= limit
            && self.text.len() > limit / 2
            && original.chars().count() >= limit
            && self.text.chars().count() > limit / 2
        {
            return original;
        }
        self.text
    }
}

#[derive(Default)]
struct HitGroup {
    start: usize,
    body: usize,
    first: u64,
    last: u64,
    step: u64,
    range: Option<usize>,
    hits: usize,
    spans: usize,
}

impl HitGroup {
    fn finish(&self, text: &mut String) {
        if self.step <= 1 && self.spans >= 3 && self.hits >= 6 {
            text.insert_str(self.start, &format!("[{} hits] ", self.hits));
        }
    }

    fn push(&mut self, block: &mut SearchBlock, n: u64, line: &str, cli: &Cli) {
        let gap = n.saturating_sub(self.last);
        let adjacent = gap == 1;
        let periodic = self.step > 1 && self.hits >= 6;
        let repeat = self.hits > 0
            && self.hits < 128
            && n > self.last
            && (if periodic {
                gap == self.step
            } else {
                adjacent || self.spans < 12
            })
            && !line.is_empty()
            && &block.text[self.body..] == line;
        block.retain_original(repeat, cli, |original| {
            let _ = write!(original, "\n{n} {line}");
        });
        let text = &mut block.text;
        if repeat && self.hits >= 5 && self.step > 1 && gap == self.step {
            text.truncate(self.start);
            let _ = write!(
                text,
                "[{} hits, step {}] {}-",
                self.hits + 1,
                self.step,
                self.first
            );
        } else if repeat {
            if self.hits == 1 {
                self.step = gap;
            } else if gap != self.step {
                self.step = 0;
            }
            let end = self.body - 1;
            let separator = if adjacent {
                let start = self.range.unwrap_or(end);
                text.truncate(start);
                self.range = Some(start);
                '-'
            } else {
                text.truncate(end);
                self.range = None;
                self.spans += 1;
                ','
            };
            text.push(separator);
        } else {
            self.finish(text);
            if !text.is_empty() {
                text.push('\n');
            }
            self.start = text.len();
            self.first = n;
            self.step = 0;
            self.hits = 0;
            self.spans = 1;
            self.range = None;
        }
        let _ = write!(text, "{n} ");
        self.body = text.len();
        text.push_str(line);
        self.last = n;
        self.hits += 1;
    }
}

struct Surrounding<'a> {
    search: &'a Find,
    path: Option<&'a Path>,
    ripgrep: bool,
    wrote: bool,
    text: String,
    limit: usize,
    cli: &'a Cli,
}

impl Surrounding<'_> {
    fn push(&mut self, n: Option<u64>, bytes: &[u8], marker: char) -> io::Result<bool> {
        if self.wrote {
            self.text.push('\n');
        }
        self.wrote = true;
        let line = String::from_utf8_lossy(bytes);
        if self.ripgrep {
            if let Some(path) = self.path {
                let _ = write!(self.text, "{}{marker}", path.display());
            }
            if self.search.line_number {
                let _ = write!(self.text, "{}{marker}", n.unwrap());
            }
        } else {
            let _ = write!(self.text, "{}{marker} ", n.unwrap());
        }
        self.text.push_str(&display_line(&line, self.search));
        Ok(!enough(&self.text, &mut self.limit, self.cli))
    }
}

impl Sink for Surrounding<'_> {
    type Error = io::Error;
    fn matched(&mut self, _: &Searcher, m: &SinkMatch<'_>) -> io::Result<bool> {
        self.push(m.line_number(), m.bytes(), ':')
    }
    fn context(&mut self, _: &Searcher, m: &grep_searcher::SinkContext<'_>) -> io::Result<bool> {
        self.push(m.line_number(), m.bytes(), '-')
    }
    fn context_break(&mut self, _: &Searcher) -> io::Result<bool> {
        if self.ripgrep {
            self.text.push_str("\n--");
        }
        Ok(true)
    }
}

fn find_in(files: &[PathBuf], search: &Find, cli: &Cli, explicit: bool) -> Result<Report> {
    let re = RegexMatcherBuilder::new()
        .case_insensitive(search.ignore_case)
        .fixed_strings(search.fixed_strings)
        .build(&search.pattern)?;
    if search.selection.active() || search.plain {
        return selected_hits(files, search, &re, cli, explicit);
    }
    let compact = cli.compact();
    let ripgrep = search.ripgrep && !cli.json && !cli.detail;
    let summary = search.count || search.files_with_matches;
    let mut results = SearchBlock::default();
    let mut check_at = cli.budget as usize;
    let context = search.context.unwrap_or_default() as usize;
    let scanner = || {
        SearcherBuilder::new()
            .line_number(!summary)
            .before_context(context)
            .after_context(context)
            .binary_detection(BinaryDetection::quit(0))
            .build()
    };
    let scan = |scanner: &mut Searcher, p: &PathBuf| -> Result<SearchBlock> {
        let mut block = SearchBlock::default();
        if context > 0 || (ripgrep && !summary) {
            let mut sink = Surrounding {
                search,
                path: (!explicit).then_some(p),
                ripgrep,
                wrote: false,
                text: String::new(),
                limit: cli.budget as usize,
                cli,
            };
            scanner
                .scan_file(search.documents, &re, p, &mut sink)
                .with_context(|| name(p))?;
            block.empty_match = sink.wrote && sink.text.is_empty();
            block.text = if !ripgrep && !sink.text.is_empty() && !(compact && explicit) {
                format!("{}\n{}", name(p), sink.text)
            } else {
                sink.text
            };
            return Ok(block);
        }
        if summary {
            let mut hits = MatchingLines {
                count: 0,
                first_only: search.files_with_matches,
            };
            scanner
                .scan_file(search.documents, &re, p, &mut hits)
                .with_context(|| name(p))?;
            block.text = match hits.count {
                0 if ripgrep || cli.raw || !explicit || hits.first_only => String::new(),
                _ if ripgrep && hits.first_only => p.display().to_string(),
                n if ripgrep && !explicit => format!("{}:{n}", p.display()),
                n if ripgrep => n.to_string(),
                _ if hits.first_only => name(p),
                n if compact && explicit => n.to_string(),
                n => format!("{n} {}", name(p)),
            };
            return Ok(block);
        }
        let mut local_limit = cli.budget as usize;
        let group = compact
            && matches!(
                cli.action,
                crate::Action::Query(_) | crate::Action::Batch { .. }
            )
            && !search.pattern.is_empty()
            && !search.line_number
            && search.max_columns.is_none()
            && !search.documents;
        let mut hits = HitGroup::default();
        scanner
            .scan_file(
                search.documents,
                &re,
                p,
                Lossy(|n, line| {
                    if block.text.is_empty() && !(compact && explicit) {
                        block.text = name(p);
                    }
                    let line = display_line(line, search);
                    if group {
                        hits.push(&mut block, n, &line, cli);
                    } else {
                        let text = &mut block.text;
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        let sep = if compact { " " } else { " | " };
                        let _ = write!(text, "{n}{sep}{line}");
                    }
                    Ok(!block.exceeds_window(cli.budget as usize)
                        && !enough(&block.text, &mut local_limit, cli))
                }),
            )
            .with_context(|| name(p))?;
        hits.finish(&mut block.text);
        Ok(block)
    };
    let mut local = scanner();
    for wave in files.chunks(64) {
        let chunk: Vec<SearchBlock> = if wave.len() < 16 {
            wave.iter()
                .map(|p| scan(&mut local, p))
                .collect::<Result<_>>()?
        } else {
            pool();
            wave.par_iter()
                .map_init(scanner, scan)
                .collect::<Result<_>>()?
        };
        for block in chunk
            .into_iter()
            .filter(|s| s.empty_match || !s.text.is_empty())
        {
            if block.empty_match {
                return Ok(Report::ok(""));
            }
            if ripgrep && context > 0 && !results.text.is_empty() {
                results.text.push_str("\n--");
            }
            results.append(block, cli);
            if results.exceeds_window(cli.budget as usize)
                || enough(&results.text, &mut check_at, cli)
            {
                return Ok(Report::ok(results.original.unwrap_or(results.text)));
            }
        }
    }
    let results = results.finish(cli.budget as usize);
    if (cli.raw || ripgrep) && results.is_empty() {
        return Ok(Report {
            code: 1,
            passthrough: true,
            ..Default::default()
        });
    }
    Ok(Report::ok(if results.is_empty() {
        "No matches".into()
    } else {
        results
    }))
}

fn locations(p: &Path, found: Vec<&navigation::Symbol>, damaged: bool) -> (String, bool) {
    let path = name(p);
    let mut text = String::new();
    if damaged {
        let _ = writeln!(text, "{path} · syntax errors, partial outline");
    }
    for sym in found {
        let _ = writeln!(text, "{path}:{}-{} {}", sym.span.0, sym.span.1, sym.name);
    }
    text.pop();
    (text, damaged)
}

fn may_define(path: &Path, src: &str, terms: &[&str]) -> bool {
    let contains = |text: &str, term: &str| {
        navigation::selector(term)
            .0
            .rsplit(['.', ':', '/'])
            .all(|part| text.contains(part))
    };
    if path
        .extension()
        .is_some_and(|ext| ext.to_string_lossy().to_ascii_lowercase().starts_with("ps"))
    {
        let folded = src.to_ascii_lowercase();
        return terms
            .iter()
            .any(|term| contains(&folded, &term.to_ascii_lowercase()));
    }
    terms.iter().any(|term| contains(src, term))
}

fn definitions(
    p: &Path,
    explicit: bool,
    terms: &[&str],
    index: &Index,
    cli: &Cli,
) -> Result<(String, bool)> {
    let owned;
    let cached = index.snapshot(p);
    let snapshot = if let Some(snapshot) = &cached {
        snapshot
    } else {
        owned = Snapshot {
            bytes: fs::read(p).with_context(|| name(p))?,
            ..Default::default()
        };
        &owned
    };
    let src = snapshot.text(p)?;
    if !explicit && !may_define(p, src, terms) {
        return Ok((String::new(), false));
    }
    let defs = snapshot.declarations(p)?;
    let mut found: Vec<_> = terms.iter().flat_map(|t| defs.matches(p, t)).collect();
    if terms.len() > 1 {
        found.sort_by_key(|sym| sym.name_offset);
        found.dedup_by_key(|sym| sym.name_offset);
    }
    if defs.damaged() {
        return Ok(locations(p, found, true));
    }
    if explicit
        && cli.compact()
        && !cli.inside_task
        && matches!(cli.action, crate::Action::Query(Query::Def { .. }))
        && let [sym] = found.as_slice()
        && let [term] = terms
        && sym.name.eq_ignore_ascii_case(term)
    {
        return Ok((read_lines(src.as_bytes(), p, Some(sym.span), cli)?, false));
    }
    Ok(bodies(p, src, &found, cli))
}

fn bodies(p: &Path, src: &str, mut found: &[&navigation::Symbol], cli: &Cli) -> (String, bool) {
    let path = name(p);
    let mut text = String::new();
    let mut limit = cli.budget as usize;
    let mut lines = src.lines().enumerate().peekable();
    while let Some(first) = found.first() {
        let Lines(start, mut end) = first.span;
        while let Some((sym, rest)) = found.split_first().filter(|(sym, _)| sym.span.0 <= end) {
            let _ = writeln!(text, "{path}:{}-{} {}", sym.span.0, sym.span.1, sym.name);
            if enough(&text, &mut limit, cli) {
                return (text, true);
            }
            end = end.max(sym.span.1);
            found = rest;
        }
        while let Some((i, line)) = lines.next_if(|(i, _)| *i < end) {
            let n = i + 1;
            if n < start {
                continue;
            }
            if cli.detail || cli.json {
                let _ = write!(text, "{n} | ");
            } else if cli.compact() && n > start && (n - start).is_multiple_of(10) {
                let _ = write!(text, "{n} ");
            }
            let _ = writeln!(text, "{line}");
            if enough(&text, &mut limit, cli) {
                return (text, true);
            }
        }
    }
    text.pop();
    (text, false)
}

fn outline(
    files: &[PathBuf],
    explicit: bool,
    query: &Query,
    index: &Index,
    cli: &Cli,
) -> Result<Report> {
    let terms = match query {
        Query::Locate { symbol, .. } => vec![symbol.as_str()],
        Query::Def { symbol, also, .. } => {
            ensure!(also.len() < 64, "expected 1–64 symbols");
            std::iter::once(symbol)
                .chain(also)
                .map(String::as_str)
                .collect()
        }
        _ => vec![],
    };
    ensure!(
        terms.iter().all(|s| !s.trim().is_empty()),
        "provide a symbol"
    );
    let mut result = Report::default();
    let mut limit = cli.budget as usize;
    let mut remaining = files;
    while !remaining.is_empty() {
        let (wave, rest) = remaining.split_at(remaining.len().min(32));
        remaining = rest;
        let parts = visit(wave, 4, |p| {
            if !explicit && navigation::language(p).is_none() {
                return Ok(None);
            }
            if matches!(query, Query::Def { .. }) {
                return definitions(p, explicit, &terms, index, cli).map(Some);
            }
            let snapshot = index.snapshot(p);
            if let [needle] = terms.as_slice()
                && let Query::Locate {
                    substring: false,
                    filter,
                    ..
                } = query
                && let Some(snapshot) = &snapshot
            {
                let defs = snapshot.declarations(p)?;
                let mut found = defs.matches(p, needle);
                found.retain(|s| filter.accepts(s));
                return Ok(Some(locations(p, found, defs.damaged())));
            }
            let owned;
            let src = if let Some(snapshot) = &snapshot {
                snapshot.text(p)?
            } else {
                owned = fs::read_to_string(p).with_context(|| name(p))?;
                &owned
            };
            if let Query::Locate {
                symbol: needle,
                substring,
                filter,
                ..
            } = query
            {
                let defs = navigation::definitions(p, src)?;
                let mut found = if *substring {
                    defs.entries
                        .iter()
                        .filter(|s| navigation::contains(p, s, needle))
                        .collect()
                } else {
                    navigation::matching(p, &defs, needle)
                };
                found.retain(|s| filter.accepts(s));
                return Ok(Some(locations(p, found, defs.damaged)));
            }
            let parsed;
            let outline = if let Some(snapshot) = snapshot.as_ref() {
                snapshot
                    .outline
                    .get_or_init(|| navigation::parse(p, src).map_err(|e| format!("{e:#}")))
                    .as_ref()
                    .map_err(|e| anyhow::anyhow!("{e}"))?
            } else {
                parsed = navigation::parse(p, src)?;
                &parsed
            };
            let mut entries = outline
                .entries
                .iter()
                .filter(|sym| !matches!(query, Query::Map { filter, .. } if !filter.accepts(sym)))
                .peekable();
            if entries.peek().is_none() && !outline.damaged {
                return Ok(None);
            }
            let mut text = if explicit
                && cli.compact()
                && !cli.inside_task
                && !outline.damaged
                && matches!(cli.action, crate::Action::Query(Query::Map { .. }))
            {
                String::new()
            } else {
                name(p)
            };
            if outline.damaged {
                text += " · syntax errors, partial outline";
            }
            for sym in entries {
                if cli.compact() {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    let _ = write!(text, "{} {}", sym.span.0, sym.signature);
                } else {
                    let _ = write!(text, "\n{}-{} | {}", sym.span.0, sym.span.1, sym.signature);
                }
            }
            Ok(Some((text, outline.damaged)))
        })?;
        for (text, partial) in parts.into_iter().flatten() {
            if text.is_empty() {
                continue;
            }
            if result.text.is_empty() && matches!(query, Query::Locate { .. }) && !cli.compact() {
                result.text.push_str("Syntactic declarations");
            }
            if !result.text.is_empty() {
                result.text.push('\n');
            }
            result.text.push_str(&text);
            result.truncated |= partial;
            if enough(&result.text, &mut limit, cli) {
                visit(remaining, 4, |p| {
                    if navigation::language(p).is_some() {
                        fs::read_to_string(p).with_context(|| name(p))?;
                    }
                    Ok(())
                })?;
                return Ok(result);
            }
        }
    }
    if result.text.is_empty() {
        result.text = "No matches".into();
    }
    Ok(result)
}

struct ContextQuery<'a> {
    term: &'a str,
    needle: regex::Regex,
    cli: &'a Cli,
}

impl ContextQuery<'_> {
    fn scan(&self, p: &Path, dirty: bool, full: [bool; 4]) -> Result<[String; 4]> {
        let mut out: [String; 4] = Default::default();
        let path = name(p);
        let lower = path.to_lowercase();
        let rank = if dirty {
            1
        } else if lower.contains("test") || lower.contains("spec.") {
            2
        } else {
            3
        };
        let data = fs::read(p).with_context(|| name(p))?;
        let Ok(src) = std::str::from_utf8(&data) else {
            return Ok(out);
        };
        if src.contains('\0') || (full[0] && full[rank]) || !self.needle.is_match(src) {
            return Ok(out);
        }
        let mut spans = Vec::new();
        if navigation::language(p).is_some() {
            for sym in navigation::definitions(p, src)?.entries {
                if !sym.import
                    && sym
                        .name
                        .rsplit('.')
                        .next()
                        .is_some_and(|n| n.to_lowercase() == self.term)
                {
                    spans.push(sym.span);
                }
            }
        }
        let mut definitions = spans.into_iter().peekable();
        let mut seen = HashSet::new();
        let mut limits = [self.cli.budget as usize; 4];
        let mut filled = full;
        for (i, raw) in src.lines().enumerate() {
            if filled[rank] && (filled[0] || definitions.peek().is_none()) {
                break;
            }
            let Some(hit) = self.needle.find(raw) else {
                continue;
            };
            let n = i + 1;
            let mut def = false;
            while let Some(span) = definitions.next_if(|span| span.0 <= n) {
                def |= n <= span.1;
            }
            let r = if def { 0 } else { rank };
            if filled[r] {
                continue;
            }
            let leading = (raw.len() - raw.trim_start().len()).min(hit.start());
            let l = &raw[leading..raw.trim_end().len().max(hit.end())];
            let excerpt = if l.chars().nth(240).is_some() {
                let start = l[..hit.start() - leading]
                    .chars()
                    .count()
                    .saturating_sub(80);
                format!(
                    "{}{}…",
                    if start > 0 { "…" } else { "" },
                    l.chars().skip(start).take(240).collect::<String>()
                )
            } else {
                l.to_owned()
            };
            if !def && !seen.insert(excerpt.clone()) {
                continue;
            }
            let tag = ["def", "changed", "test", "use"][r];
            if self.cli.compact() {
                if out[r].is_empty() {
                    let _ = write!(out[r], "{tag} {path}:");
                }
                let _ = writeln!(out[r], "{n} {excerpt}");
            } else {
                let _ = writeln!(out[r], "{tag} {path}:{n} | {excerpt}");
            }
            filled[r] = enough(&out[r], &mut limits[r], self.cli);
        }
        Ok(out)
    }
}

fn changed_files(root: &Path) -> HashSet<String> {
    if !root.join(".git").exists() {
        return HashSet::new();
    }
    if [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ]
    .iter()
    .all(|key| std::env::var_os(key).is_none())
        && let Ok(repo) = git2::Repository::open(root)
        && let Ok(entries) =
            repo.statuses(Some(git2::StatusOptions::new().include_untracked(false)))
    {
        return entries
            .iter()
            .filter_map(|e| e.path().ok().map(str::to_owned))
            .collect();
    }
    git(
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=no",
        ],
        None,
    )
    .unwrap_or_default()
    .split('\0')
    .filter_map(|s| s.get(3..).map(str::to_owned))
    .collect()
}

fn context(files: &[PathBuf], term: &str, run: Option<&str>, cli: &Cli) -> Result<Report> {
    ensure!(!term.trim().is_empty(), "provide a search term");
    let term = term.to_lowercase();
    let root = crate::storage::project()?;
    let changed = changed_files(&root);
    let cwd = std::env::current_dir()?.canonicalize()?;
    let needle = regex::RegexBuilder::new(&regex::escape(&term))
        .case_insensitive(true)
        .build()?;
    let query = ContextQuery {
        term: &term,
        needle,
        cli,
    };
    let mut ranks: [String; 4] = Default::default();
    let mut limits = [cli.budget as usize; 4];
    let mut full = [false; 4];
    for wave in files.chunks(32) {
        let blocks = visit(wave, 4, |p| {
            let git_path = cwd.join(p);
            let dirty = changed.contains(name(git_path.strip_prefix(&root).unwrap_or(p)).as_str());
            query.scan(p, dirty, full)
        })?;
        for parts in blocks {
            for (r, part) in parts.into_iter().enumerate() {
                if !full[r] && !part.is_empty() {
                    ranks[r].push_str(&part);
                    if enough(&ranks[r], &mut limits[r], cli) {
                        full[r..].fill(true);
                    }
                }
            }
        }
    }
    let mut report = if let Some(id) = run {
        let mut r = replay::summary(id, cli.compact())?;
        r.text.push('\n');
        r
    } else {
        Report::default()
    };
    for bucket in ranks {
        report.text.push_str(&bucket);
    }
    if report.text.is_empty() {
        report.text = "No matches".into();
    }
    report.text.truncate(report.text.trim_end().len());
    Ok(report)
}
pub(crate) fn pool() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let n = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .min(8);
        let _ = rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build_global();
    });
}
pub fn one(query: &Query, index: &Index, cli: &Cli) -> Result<Report> {
    let raw = cli.raw;
    let result = match query {
        Query::Read {
            file,
            lines,
            range,
            symbol,
        } => return read(file, lines.or(*range), symbol.as_deref(), cli, index),
        Query::Status => {
            let text = git(&["status", "--short", "--branch"], None)?;
            if text.is_empty() {
                "clean".into()
            } else {
                text
            }
        }
        Query::Diff { staged, path } => {
            let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
            if !raw {
                args.push("-U1")
            }
            if *staged {
                args.push("--cached")
            }
            let text = git(&args, path.as_deref())?;
            if text.is_empty() {
                "No changes".into()
            } else {
                text
            }
        }
        Query::Find(search) => return find(index, search, cli),
        Query::Tree { path, filters } => crate::discovery::tree(path, filters, cli)?,
        Query::Files {
            path,
            filters,
            name: needle,
        } => {
            let needle = needle.to_lowercase();
            let filtered;
            let listing;
            let files = if filters.active() {
                filtered = filters.walk(path, false)?;
                &filtered
            } else {
                listing = index.files(path)?;
                listing.get().unwrap().as_ref().unwrap()
            };
            let mut text = String::new();
            let mut limit = cli.budget as usize;
            for path in files {
                if !needle.is_empty()
                    && !path
                        .file_name()
                        .is_some_and(|f| f.to_string_lossy().to_lowercase().contains(&needle))
                {
                    continue;
                }
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&name(path));
                if enough(&text, &mut limit, cli) {
                    break;
                }
            }
            if text.is_empty() {
                "No matches".into()
            } else {
                text
            }
        }
        Query::Map { path, .. }
        | Query::Locate { path, .. }
        | Query::Def { path, .. }
        | Query::Context { path, .. } => {
            let listing = index.files(path)?;
            let files = listing.get().unwrap().as_ref().unwrap();
            match query {
                Query::Map { .. } | Query::Locate { .. } | Query::Def { .. } => {
                    return outline(
                        files,
                        files.len() == 1 && files[0] == *path,
                        query,
                        index,
                        cli,
                    );
                }
                Query::Context { term, run, .. } => {
                    return context(files, term, run.as_deref(), cli);
                }
                _ => unreachable!(),
            }
        }
    };
    Ok(Report::ok(result))
}

pub fn batch(file: Option<&Path>, cli: &Cli) -> Result<Report> {
    let mut bytes = vec![];
    if let Some(p) = file {
        bytes = fs::read(p).with_context(|| name(p))?;
    } else {
        io::stdin().read_to_end(&mut bytes)?;
    }
    let spec: Vec<Vec<String>> =
        serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))
            .context("expected JSON argument arrays, e.g. [[\"status\"]]")?;
    validate_batch(spec.len(), cli)?;
    // Parse and execute each distinct read-only request once. Keep every response
    // slot (including repeated failures) in the caller's order.
    let mut positions = HashMap::new();
    let mut order = Vec::with_capacity(spec.len());
    let mut ops = Vec::new();
    for (i, args) in spec.iter().enumerate() {
        if let Some(&pos) = positions.get(args) {
            order.push(pos);
            continue;
        }
        let op =
            BatchOp::try_parse_from(std::iter::once("ye").chain(args.iter().map(String::as_str)))
                .map_err(|e| {
                anyhow::anyhow!(
                    "operation {}: {}",
                    i + 1,
                    e.to_string().lines().next().unwrap_or("invalid operation")
                )
            })?;
        positions.insert(args, ops.len());
        order.push(ops.len());
        ops.push(op.op);
    }
    let index = Index::for_batch(&ops);
    let run = |op: &Query| {
        let r = one(op, &index, cli).unwrap_or_else(Report::error);
        Item::from_report(op.name(), r)
    };
    let items = if let [op] = ops.as_slice() {
        vec![run(op)]
    } else {
        pool();
        ops.par_iter().map(run).collect()
    };
    let items = if items.len() == order.len() {
        items
    } else {
        order.into_iter().map(|i| items[i].clone()).collect()
    };
    if ops.iter().all(numbered) {
        return Ok(excerpts(items, cli, false));
    }
    Ok(batch_report(items))
}

pub(crate) fn numbered(query: &Query) -> bool {
    match query {
        Query::Read { range, lines, .. } => range.is_some() || lines.is_some(),
        Query::Find(search) => {
            !search.count
                && !search.files_with_matches
                && !search.plain
                && search.context.is_none()
                && !search.selection.active()
        }
        _ => false,
    }
}

fn excerpts(items: Vec<Item>, cli: &Cli, from_start: bool) -> Report {
    if cli.compact()
        && !cli.explicit_budget
        && !cli.inside_task
        && !cli.save_runs()
        && items.len() > 1
        && items.iter().all(|item| {
            item.code == 0
                && !item.truncated
                && item
                    .text
                    .split_once(' ')
                    .is_some_and(|(n, _)| n.parse::<usize>().is_ok())
        })
        && items.iter().map(|i| i.text.len() + 1).sum::<usize>() <= cli.output_limit(false)
    {
        let mut text = String::new();
        for (i, item) in items.iter().enumerate() {
            if i != 0 {
                text.push('\n');
            }
            let body = if i == 0 && from_start {
                item.text.strip_prefix("1 ").unwrap_or(&item.text)
            } else {
                &item.text
            };
            text.push_str(body);
        }
        return Report::ok(text);
    }
    batch_report(items)
}

pub(crate) fn validate_batch(n: usize, cli: &Cli) -> Result<()> {
    ensure!((1..=64).contains(&n), "expected 1–64 operations");
    let minimum = n * if cli.json { 100 } else { 60 } + 64;
    ensure!(
        cli.raw || cli.budget as usize >= minimum,
        "increase --budget to at least {minimum}"
    );
    Ok(())
}

pub fn slice(file: &Path, spans: &[Lines], cli: &Cli) -> Result<Report> {
    validate_batch(spans.len(), cli)?;
    let mut results = match fs::File::open(file) {
        Ok(input) => {
            let first = spans.iter().map(|span| span.0).min().unwrap_or(1);
            ranges(range_reader(input, first), file, spans, cli, false)
        }
        Err(e) => spans
            .iter()
            .map(|_| Err(anyhow::anyhow!("{}: {e}", name(file))))
            .collect(),
    };
    let captured = if results.iter().all(Result::is_ok) {
        let mut sections: Vec<_> = spans
            .iter()
            .zip(&mut results)
            .map(|(&span, result)| (Some(span), result.as_mut().unwrap()))
            .collect();
        recent::reduce(cli, file, &mut sections)
    } else {
        0
    };
    let mut report = excerpts(
        results
            .into_iter()
            .map(|r| Item::from_report("read", r.map(Report::ok).unwrap_or_else(Report::error)))
            .collect(),
        cli,
        spans.first().is_some_and(|s| s.0 == 1),
    );
    report.captured = captured;
    Ok(report)
}

pub(crate) fn batch_report(items: Vec<Item>) -> Report {
    let code = if items.iter().any(|i| i.code != 0) {
        1
    } else {
        0
    };
    Report {
        items,
        code,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn git_queries_respect_custom_launchers_and_ambiguous_installs() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for file in [
            "cmd/git.exe",
            "bin/git.exe",
            "etc/install-options.txt",
            "usr/bin/sh.exe",
            "ucrt64/bin/git.exe",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "fixture").unwrap();
        }
        let launcher = root.join("cmd/git.exe");
        let command = installed_git(root, &launcher).unwrap();
        assert_eq!(
            Path::new(command.get_program()),
            root.join("ucrt64/bin/git.exe")
        );
        assert!(installed_git(root, &root.join("other/git.exe")).is_none());
        fs::create_dir_all(root.join("mingw64/bin")).unwrap();
        fs::write(root.join("mingw64/bin/git.exe"), "fixture").unwrap();
        assert!(installed_git(root, &launcher).is_none());
        fs::remove_file(root.join("ucrt64/bin/git.exe")).unwrap();
        assert!(installed_git(root, &launcher).is_some());
        fs::write(&launcher, "custom").unwrap();
        assert!(installed_git(root, &launcher).is_none());
    }

    #[test]
    fn ranges_do_not_parse_and_symbol_workers_share_one_index() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("a.ts");
        fs::write(
            &file,
            "export function first() {}\nexport function next() {}\n",
        )
        .unwrap();
        let ops = [1, 2].map(|n| Query::Read {
            file: file.clone(),
            range: Some(Lines(n, n)),
            lines: None,
            symbol: None,
        });
        let cli = Cli::try_parse_from(["ye", "batch"]).unwrap();
        let index = Index::for_batch(&ops);
        for op in &ops {
            one(op, &index, &cli).unwrap();
        }
        let snapshot = index.snapshot(&file).unwrap();
        assert!(snapshot.declarations.get().is_none());
        fs::write(&file, "changed after snapshot").unwrap();
        std::thread::scope(|scope| {
            let first = scope.spawn(|| snapshot.declarations(&file).unwrap());
            let next = snapshot.declarations(&file).unwrap();
            assert!(std::ptr::eq(first.join().unwrap(), next));
            assert_eq!(next.get(&file, "next").unwrap().span.0, 2);
            assert_eq!(next.get(&file, "first").unwrap().span.0, 1);
        });
    }
}
