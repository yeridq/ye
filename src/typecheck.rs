use crate::{Report, cli::Cli, query, storage, watch::Events};
use anyhow::{Context, Result};
use clap::Args;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
mod compiler;

#[derive(Args, Default)]
pub struct Check {
    #[arg(
        short = 'p',
        long,
        conflicts_with = "files",
        help = "TypeScript configuration or its directory"
    )]
    project: Option<PathBuf>,
    #[arg(
        value_name = "FILE",
        help = "Explicit TypeScript files, defaults to tsconfig.json or the current tree"
    )]
    files: Vec<PathBuf>,
    #[arg(long, help = "Enable strict null and implicit-any checks")]
    strict: bool,
    #[arg(long, help = "Skip checking declaration files")]
    skip_lib_check: bool,
    #[arg(long, help = "Ignore cached diagnostics and check all files")]
    full: bool,
    #[arg(
        short = 'w',
        long,
        help = "Keep the binder and library declarations warm until interrupted"
    )]
    pub watch: bool,
    #[arg(long,requires="watch",value_parser=clap::value_parser!(u32).range(1..),help="Stop after this many reports, including the initial check")]
    max_runs: Option<u32>,
    #[arg(long,short='t',requires="watch",value_parser=clap::value_parser!(u32).range(1..),help="Stop after this many idle seconds")]
    timeout: Option<u32>,
}

fn is_source(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext == "ts" || ext == "tsx")
}

fn config_path(project: Option<&Path>) -> PathBuf {
    match project {
        Some(p) if p.is_dir() => p.join("tsconfig.json"),
        Some(p) => p.to_owned(),
        None => "tsconfig.json".into(),
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Source {
    digest: String,
    global: bool,
    imports: Vec<String>,
    issues: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Snapshot {
    signature: String,
    files: BTreeMap<String, Source>,
    dependencies: BTreeMap<String, (u64, std::time::SystemTime)>,
    issues: Vec<String>,
    deferred: bool,
}

#[derive(Default)]
struct Engine {
    snapshot: Snapshot,
    cache: Option<PathBuf>,
    sources: compiler::Sources,
    inputs: Option<compiler::Inputs>,
}

#[derive(Clone, Copy)]
enum Output {
    Compact,
    Summary,
    Detail,
}

fn stamp(path: &str) -> Option<(u64, std::time::SystemTime)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

fn classify(name: &str, content: &str, digest: String) -> Source {
    let is_module = content.lines().map(str::trim_start).any(|s| {
        s.starts_with("import ")
            || s.starts_with("export ")
            || s.starts_with("export{")
            || s.starts_with("import{")
    });
    Source {
        digest,
        global: !is_module
            || name.ends_with(".d.ts")
            || content.contains("declare global")
            || content.contains("declare module")
            || Path::new(name).is_absolute(),
        imports: Vec::new(),
        issues: Vec::new(),
    }
}

fn affected(files: &BTreeMap<String, Source>, mut dirty: BTreeSet<String>) -> BTreeSet<String> {
    if dirty.is_empty() {
        return dirty;
    }
    if dirty.iter().any(|name| files[name].global) {
        dirty = files.keys().cloned().collect();
    }
    let mut reverse: HashMap<&String, Vec<&String>> = HashMap::new();
    for (name, source) in files {
        for path in &source.imports {
            reverse.entry(path).or_default().push(name);
        }
    }
    let mut pending: Vec<_> = dirty.iter().cloned().collect();
    while let Some(path) = pending.pop() {
        if let Some(dependents) = reverse.get(&path) {
            for &name in dependents {
                if dirty.insert(name.clone()) {
                    pending.push(name.clone());
                }
            }
        }
    }
    dirty
}

impl Engine {
    fn open(opts: &Check, store: bool) -> Result<Self> {
        if !store {
            return Ok(Self::default());
        }
        let key = serde_json::to_vec(&(
            std::env::current_dir()?,
            &opts.project,
            &opts.files,
            opts.strict,
            opts.skip_lib_check,
        ))?;
        let path = storage::cache_path("checks", &key)?;
        let mut engine = Self {
            cache: Some(path.clone()),
            ..Default::default()
        };
        if !opts.full
            && let Ok(data) = fs::read(path)
            && let Ok(saved) = serde_json::from_slice(&data)
        {
            engine.snapshot = saved;
        }
        Ok(engine)
    }

    fn check(
        &mut self,
        opts: &Check,
        output: Output,
        initial: bool,
        touched: &BTreeSet<PathBuf>,
    ) -> Result<Option<Report>> {
        let start = Instant::now();
        let cwd = std::env::current_dir()?;
        let existing = if !initial && !touched.is_empty() && self.inputs.is_some() {
            touched
                .iter()
                .map(|path| {
                    let name = query::name(path.strip_prefix(&cwd).unwrap_or(path));
                    (self.snapshot.files.contains_key(&name) && path.is_file())
                        .then(|| path.clone())
                })
                .collect::<Option<Vec<_>>>()
        } else {
            None
        };
        let partial = existing.is_some();
        let (paths, signature) = if let Some(paths) = existing {
            (paths, self.snapshot.signature.clone())
        } else {
            let inputs = compiler::Inputs::new(opts)?;
            let paths = inputs.files();
            let mut signature = Sha256::new();
            signature.update(env!("CARGO_PKG_VERSION"));
            signature.update(b"line-utf16-column");
            signature.update([opts.strict as u8, opts.skip_lib_check as u8]);
            for path in inputs.extends() {
                signature.update(fs::read(path)?);
            }
            let config = config_path(opts.project.as_deref());
            if opts.files.is_empty() && config.is_file() {
                signature.update(fs::read(config)?);
            }
            if let Ok(data) = fs::read("package.json") {
                signature.update(data);
            }
            self.inputs = Some(inputs);
            (paths, storage::fingerprint(&signature.finalize()))
        };
        let full = opts.full && initial
            || signature != self.snapshot.signature
            || !partial
                && self
                    .snapshot
                    .dependencies
                    .iter()
                    .any(|(path, s)| stamp(path) != Some(*s));
        let mut dirty = BTreeSet::new();
        let mut files = if partial {
            self.snapshot.files.clone()
        } else {
            BTreeMap::new()
        };
        let mut globals_changed = false;
        for path in paths {
            let name = query::name(path.strip_prefix(&cwd).unwrap_or(&path));
            let text = fs::read_to_string(&path).with_context(|| format!("missing {name}"))?;
            let hash = storage::fingerprint(text.as_bytes());
            let prev = self.snapshot.files.get(&name);
            if full || prev.is_none_or(|s| s.digest != hash) {
                dirty.insert(name.clone());
                globals_changed |= prev.is_some_and(|s| s.global);
                let next = classify(&name, &text, hash);
                files.insert(name, next);
            } else {
                files.insert(name, prev.unwrap().clone());
            }
        }
        let layout_changed = !files.keys().eq(self.snapshot.files.keys());
        if !initial && !layout_changed && dirty.is_empty() {
            return Ok(None);
        }
        let reset = full || layout_changed;
        let parsed = if !initial && !reset {
            dirty.len()
        } else if !dirty.is_empty() || opts.watch || layout_changed {
            files.len()
        } else {
            0
        };
        if reset {
            self.sources.clear();
        } else {
            self.sources.invalidate(&dirty, &query::name(&cwd));
        }
        if reset
            || globals_changed
            || !dirty.is_empty() && (self.snapshot.deferred || !self.snapshot.issues.is_empty())
        {
            dirty = files.keys().cloned().collect();
        }
        let dirty = affected(&files, dirty);
        if !dirty.is_empty() || opts.watch && initial {
            let inputs = self.inputs.as_ref().context("missing TypeScript inputs")?;
            let outcome = tsrs_compiler::worker_pool()
                .install(|| compiler::check(inputs, &self.sources, &mut files, &dirty))?;
            if !dirty.is_empty() {
                self.snapshot.deferred = outcome.deferred;
                self.snapshot.issues = outcome.issues;
                self.snapshot.dependencies = outcome
                    .dependencies
                    .into_iter()
                    .filter_map(|p| stamp(&p).map(|s| (p, s)))
                    .collect();
            }
        }
        self.snapshot.signature = signature;
        self.snapshot.files = files;
        let mut errors: Vec<_> = self.snapshot.issues.iter().map(String::as_str).collect();
        for source in self.snapshot.files.values() {
            errors.extend(source.issues.iter().map(String::as_str));
        }
        let count = self.snapshot.files.len();
        let summary = if errors.is_empty() {
            "ok".to_owned()
        } else if errors.len() == 1 {
            "1 error".to_owned()
        } else {
            format!("{} errors", errors.len())
        };
        let mut text = format!(
            "{summary} · {count} TypeScript files · {} checked · {} reused · {parsed} parsed · tsrs · {}ms",
            dirty.len(),
            count - dirty.len(),
            start.elapsed().as_millis()
        );
        let header_end = text.len();
        if matches!(output, Output::Detail) {
            for path in &dirty {
                text.push_str(&format!("\nchecked {path}"));
            }
        }
        if !errors.is_empty() {
            text.push('\n');
            text.push_str(&errors.join("\n"));
        }
        if !dirty.is_empty()
            && let Some(cache) = &self.cache
            && let Err(e) = storage::put_json(cache, &self.snapshot, true)
        {
            text += &format!("\ncache unavailable · {e}");
        }
        let captured = text.len() as u64;
        if matches!(output, Output::Compact) {
            if errors.len() == 1 {
                text.drain(..=header_end);
            } else {
                text.drain(summary.len()..header_end);
            }
        }
        Ok(Some(Report {
            code: if errors.is_empty() { 0 } else { 2 },
            captured,
            ..Report::ok(text)
        }))
    }
}

pub fn once(
    project: Option<PathBuf>,
    files: Vec<PathBuf>,
    strict: bool,
    skip_lib_check: bool,
) -> Result<Report> {
    let opts = Check {
        project,
        files,
        strict,
        skip_lib_check,
        ..Default::default()
    };
    Engine::default()
        .check(&opts, Output::Summary, true, &BTreeSet::new())?
        .context("missing check result")
}

pub fn run(opts: &Check, cli: &Cli) -> Result<Report> {
    let mut engine = Engine::open(opts, !cli.no_store)?;
    let output = if cli.detail {
        Output::Detail
    } else if cli.compact() && !opts.watch {
        Output::Compact
    } else {
        Output::Summary
    };
    if !opts.watch {
        return engine
            .check(opts, output, true, &BTreeSet::new())?
            .context("missing check result");
    }
    let mut events = Events::new()?;
    let config = std::path::absolute(config_path(opts.project.as_deref()))?;
    if opts.files.is_empty() {
        events.add(config.parent().context("missing project directory")?, true)?;
    } else {
        let mut folders = BTreeSet::new();
        for file in &opts.files {
            folders.insert(
                std::path::absolute(file)?
                    .parent()
                    .context("missing parent")?
                    .to_owned(),
            );
        }
        for folder in folders {
            events.add(&folder, false)?;
        }
    }
    let mut reports = 0;
    let mut retry = false;
    let mut touched = BTreeSet::new();
    let relevant = |event: &notify::Event| {
        event.kind.is_remove()
            || event.paths.iter().any(|p| {
                is_source(p)
                    || p.file_name() == config.file_name()
                    || p.is_dir()
                    || p.file_name().is_some_and(|f| {
                        f == ".gitignore"
                            || f == ".ignore"
                            || f == "package.json"
                            || f.to_string_lossy().ends_with(".json")
                    })
            })
    };
    let mut deadline = None;
    loop {
        let result = match engine.check(opts, output, reports == 0 || retry, &touched) {
            Ok(report) => {
                retry = false;
                report
            }
            Err(e) => {
                retry = true;
                Some(Report::error(e))
            }
        };
        if let Some(mut report) = result {
            let rendered = report.render(cli)?;
            let mut output = io::stdout().lock();
            writeln!(output, "{rendered}")?;
            output.flush()?;
            reports += 1;
            deadline = opts
                .timeout
                .map(|t| Instant::now() + Duration::from_secs(t.into()));
            if opts.max_runs.is_some_and(|n| reports >= n) {
                return Ok(Report {
                    code: report.code,
                    passthrough: true,
                    ..Default::default()
                });
            }
        }
        let Some(mut event) = events.wait(deadline, relevant)? else {
            return Ok(Report {
                code: 124,
                ..Report::ok("timeout · no TypeScript changes")
            });
        };
        touched.clear();
        let burst = Instant::now() + Duration::from_millis(150);
        let mut rescan = false;
        loop {
            rescan |= event.need_rescan() || event.paths.is_empty();
            touched.extend(event.paths);
            let quiet = (Instant::now() + Duration::from_millis(20)).min(burst);
            let Some(next) = events.wait(Some(quiet), relevant)? else {
                break;
            };
            event = next;
        }
        if rescan {
            touched.clear();
        }
    }
}
