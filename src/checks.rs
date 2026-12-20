//! Project detection never runs repository scripts. Only an explicit verify executes checks.
use crate::{
    Item, Report,
    cli::{Cli, Run, Verify},
    runner::Session,
    storage,
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeSet, fs, path::Path};

mod affected;
mod release;

struct Check {
    kind: &'static str,
    args: Vec<String>,
}

impl Check {
    // Name the step without echoing arbitrary arguments or environment data.
    fn identity(&self, index: usize, count: usize) -> String {
        let program = Path::new(&self.args[0])
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let mut label = format!("step {index}/{count} {program}");
        if self.kind == "check"
            && let Some(script) = self.args.get(1)
        {
            let path = Path::new(script);
            if !script.starts_with('-')
                && path.is_file()
                && matches!(
                    path.extension().and_then(|x| x.to_str()),
                    Some(
                        "js" | "ts"
                            | "cjs"
                            | "mjs"
                            | "py"
                            | "ps1"
                            | "cmd"
                            | "bat"
                            | "sh"
                            | "rb"
                            | "lua"
                            | "luau"
                    )
                )
            {
                label.push(' ');
                label.push_str(&crate::query::name(path));
                if let Some(stem) = path.file_stem().and_then(|v| v.to_str()) {
                    label.push_str(&format!(" · check {stem}"));
                }
            }
        }
        label
    }
}

#[derive(Default)]
struct Project {
    checks: Vec<Check>,
    tools: BTreeSet<&'static str>,
    manifests: Vec<&'static str>,
}
impl Project {
    fn add(&mut self, kind: &'static str, args: &[&'static str]) {
        self.tools.insert(args[0]);
        self.checks.push(Check {
            kind,
            args: args.iter().map(|s| s.to_string()).collect(),
        });
    }

    fn detect() -> Result<Self> {
        let mut p = Self::default();
        if Path::new("Cargo.toml").is_file() {
            p.manifests.push("Cargo.toml");
            p.tools.extend(["rustc", "cargo-clippy"]);
            p.add("build", &["cargo", "build"]);
            p.add("lint", &["cargo", "clippy", "--all-targets"]);
            p.add("test", &["cargo", "test"]);
        }
        if Path::new("package.json").is_file() {
            p.manifests.push("package.json");
            p.tools.insert("node");
            let bytes = fs::read("package.json")?;
            let pkg: serde_json::Value =
                serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))
                    .context("invalid package.json")?;
            let manager = pkg["packageManager"]
                .as_str()
                .and_then(|s| s.split('@').next());
            let program = ["pnpm", "yarn", "bun", "npm"]
                .into_iter()
                .find(|s| Some(*s) == manager)
                .or_else(|| {
                    [
                        ("pnpm-lock.yaml", "pnpm"),
                        ("yarn.lock", "yarn"),
                        ("bun.lock", "bun"),
                        ("bun.lockb", "bun"),
                    ]
                    .into_iter()
                    .find(|(file, _)| Path::new(file).is_file())
                    .map(|(_, p)| p)
                })
                .unwrap_or("npm");
            p.tools.insert(program);
            for name in ["build", "lint", "test"] {
                if pkg["scripts"][name]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    p.add(name, &[program, "run", name]);
                }
            }
        }
        if Path::new("go.mod").is_file() {
            p.manifests.push("go.mod");
            for (kind, sub) in [("build", "build"), ("lint", "vet"), ("test", "test")] {
                p.add(kind, &["go", sub, "./..."]);
            }
        }
        if let Some(file) = [
            "pyproject.toml",
            "pytest.ini",
            "setup.py",
            "requirements.txt",
        ]
        .into_iter()
        .find(|s| Path::new(s).is_file())
        {
            p.manifests.push(file);
            let py = if which::which("python").is_ok() {
                "python"
            } else {
                "python3"
            };
            let pyproject = if file == "pyproject.toml" {
                fs::read_to_string(file)?
            } else {
                String::new()
            };
            if pyproject.contains("[tool.ruff")
                || Path::new("ruff.toml").is_file()
                || Path::new(".ruff.toml").is_file()
            {
                p.add("lint", &[py, "-m", "ruff", "check", "."]);
            }
            p.add("test", &[py, "-m", "pytest"]);
        }
        Ok(p)
    }
}

fn checks(file: Option<&Path>) -> Result<Vec<Check>> {
    let Some(file) = file else {
        return Ok(Project::detect()?.checks);
    };
    let bytes = fs::read(file).with_context(|| file.display().to_string())?;
    let spec: Vec<Vec<String>> =
        serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))
            .context("expected JSON argument arrays")?;
    ensure!((1..=64).contains(&spec.len()), "expected 1–64 checks");
    spec.into_iter()
        .map(|args| {
            ensure!(
                args.first().is_some_and(|s| !s.trim().is_empty())
                    && !args.iter().any(|s| s.contains('\0')),
                "each check needs a program and valid arguments"
            );
            Ok(Check {
                kind: "check",
                args,
            })
        })
        .collect()
}

fn essential(index: usize, count: usize, result: &Report, cli: &Cli) -> String {
    let mut label = format!("step {index}/{count}");
    if cli.compact() && result.code == 0 {
        label.push_str(" exit 0");
    }
    if let Some(id) = &result.run {
        label.push_str(&format!(" ye errors {id}"));
    } else if result.capture.save_failed {
        label.push_str(" SAVE FAILED");
    }
    if result.capture.incomplete {
        label.push_str(" INCOMPLETE CAPTURE");
    }
    if matches!(
        result.capture.state,
        "timeout" | "cancelled" | "launch failed"
    ) {
        label.push(' ');
        label.push_str(result.capture.state);
    }
    label.push_str(" …");
    label
}

pub fn verify(options: &Verify, cli: &Cli) -> Result<Report> {
    let mut selection = None;
    let mut steps = if options.affected {
        let impact = crate::changes::affected_tests()?;
        if impact.changed.is_empty() {
            return Ok(Report::ok("No changes · no tests to run"));
        }
        let (steps, note) = affected::select(impact)?;
        selection = Some(note);
        steps
    } else if options.actions {
        let mut program = "actionlint".to_string();
        if !options.plan && which::which("actionlint").is_err() {
            let installed = std::env::var_os("LOCALAPPDATA")
                .map(std::path::PathBuf::from)
                .map(|p| p.join("ye/tools/actionlint-1.7.12/actionlint.exe"))
                .filter(|p| cfg!(windows) && p.is_file())
                .context("install actionlint on PATH to use verify --actions")?;
            program = installed.to_string_lossy().into_owned();
        }
        vec![Check {
            kind: "workflow",
            args: vec![program, "-no-color".into()],
        }]
    } else {
        checks(options.file.as_deref())?
    };
    if matches!(cli.action, crate::cli::Action::Creation(_)) && !options.plan {
        for step in &mut steps {
            if step.args[0] == "ye" {
                step.kind = "ye";
                step.args[0] = std::env::current_exe()?
                    .to_str()
                    .context("invalid ye path")?
                    .to_owned();
                step.args.insert(1, "--no-store".into());
            }
        }
    }
    ensure!(
        !steps.is_empty(),
        "no checks detected here · use ye verify --file checks.json"
    );
    let jobs = usize::from(options.jobs.unwrap_or(1)).min(steps.len());
    ensure!(
        jobs == 1 || !cli.raw,
        "use --jobs 1 with --raw to preserve stream order"
    );
    if options.plan {
        let mut plan: Vec<String> = selection.into_iter().collect();
        if jobs > 1 {
            plan.push(format!(
                "groups of {jobs} independent checks · stdin closed"
            ));
        }
        for step in steps {
            plan.push(format!(
                "{} {}",
                step.kind,
                serde_json::to_string(&step.args)?
            ));
        }
        return Ok(Report::ok(plan.join("\n")));
    }
    let minimum = steps.len() * if cli.json { 128 } else { 82 } + 64;
    ensure!(
        cli.raw || cli.budget as usize >= minimum,
        "increase --budget to at least {minimum} for these checks"
    );
    let session = Session::new()?;
    let mut report = Report::default();
    let count = steps.len();
    let run = |check: &Check| {
        let argv: Vec<_> = check.args.iter().map(std::ffi::OsString::from).collect();
        // Windows Command does not apply PATHEXT for npm.cmd and other shims.
        #[cfg(windows)]
        let argv = {
            let mut argv = argv;
            if let Ok(path) = crate::route::executable(&argv[0]) {
                argv[0] = path.into();
            }
            argv
        };
        let run = Run {
            remember: false,
            timeout: options.timeout,
            argv,
            argv_file: None,
        };
        crate::runner::capture(&session, &run, cli, check.kind)
    };
    let pool = (jobs > 1)
        .then(|| rayon::ThreadPoolBuilder::new().num_threads(jobs).build())
        .transpose()?;
    for (group, checks) in steps.chunks(jobs).enumerate() {
        let offset = group * jobs;
        let mut stop = false;
        let identities = checks
            .iter()
            .enumerate()
            .map(|(i, step)| step.identity(offset + i + 1, count))
            .collect::<Vec<_>>();
        let replies = if let Some(pool) = &pool {
            use rayon::prelude::*;
            pool.install(|| checks.par_iter().map(run).collect::<Vec<_>>())
        } else {
            vec![run(&checks[0])]
        };
        for (index, ((check, identity), result)) in
            checks.iter().zip(identities).zip(replies).enumerate()
        {
            let mut result = result?;
            let i = offset + index;
            if !cli.raw {
                if let Some(note) = selection.take() {
                    result.text.push_str(&format!("\n{note}"));
                }
                // Keep status and replay information ahead of potentially long paths.
                if check.kind == "check" && cli.compact() && result.text.starts_with("exit ") {
                    result.text.insert_str(0, "child ");
                }
                let end = result.text.find('\n').unwrap_or(result.text.len());
                result.text.insert_str(end, &format!(" · {identity}"));
            }
            report.captured += result.captured;
            report.cancelled |= result.cancelled;
            if result.code != 0 && (report.code == 0 || result.cancelled) {
                report.code = result.code;
            }
            if !cli.raw || !result.passthrough {
                let essential = essential(i + 1, count, &result, cli);
                report.items.push(Item {
                    essential,
                    op: check.kind,
                    code: result.code,
                    text: result.text,
                    truncated: result.truncated,
                });
            }
            stop |= result.cancelled || (options.fail_fast && result.code != 0);
        }
        if stop {
            break;
        }
    }
    report.passthrough = report.items.is_empty();
    Ok(report)
}

pub(crate) fn requested_tools(require: &[String], cli: &Cli) -> Report {
    let mut lines = Vec::new();
    let mut seen = BTreeSet::new();
    let mut missing = false;
    for name in require.iter().filter(|name| seen.insert(*name)) {
        match crate::route::executable(name) {
            Ok(path) if !cli.compact() => lines.push(format!("{name} {}", path.display())),
            Ok(_) => lines.push(name.clone()),
            Err(_) => {
                missing = true;
                lines.push(format!("missing {name}"));
            }
        }
    }
    Report {
        code: i32::from(missing),
        ..Report::ok(if cli.compact() && !missing {
            format!("ok {}", lines.join(" "))
        } else {
            lines.join("\n")
        })
    }
}

pub fn doctor(
    require: &[String],
    online: bool,
    fix: bool,
    plan: bool,
    release: bool,
    cli: &Cli,
) -> Result<Report> {
    let project = Project::detect()?;
    let mut lines = vec![format!(
        "ye {} · {} · {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        if project.manifests.is_empty() {
            "no recognized manifest".into()
        } else {
            project.manifests.join(", ")
        }
    )];
    let mut required = project.tools;
    required.extend(require.iter().map(String::as_str));
    if storage::project()?.join(".git").exists() {
        required.insert("git");
    }
    let mut missing = false;
    if fix {
        lines.extend(crate::workflow::repair(plan)?);
    }
    if release {
        missing |= release::inspect(&mut lines, &mut required, &project.manifests)?;
    }
    let mut optional = BTreeSet::from(["git", "codex"]);
    for manifest in &project.manifests {
        let file = match *manifest {
            "Cargo.toml" => "main.rs",
            "package.json" => "index.ts",
            "go.mod" => "main.go",
            _ => "main.py",
        };
        optional.insert(crate::refs::server(Path::new(file)));
    }
    // Preserve --require order, even when a requested tool is also auto-detected.
    let mut seen = BTreeSet::new();
    let mut missing_requested = Vec::new();
    for name in require
        .iter()
        .map(String::as_str)
        .chain(
            required
                .iter()
                .copied()
                .chain(optional.difference(&required).copied()),
        )
        .filter(|n| seen.insert(*n))
    {
        match crate::route::executable(name) {
            Ok(path) => lines.push(format!(
                "ok {name}{}",
                if cli.compact() {
                    String::new()
                } else {
                    format!(" {}", path.display())
                }
            )),
            Err(_) if required.contains(name) => {
                if require.iter().any(|s| s == name) {
                    missing_requested.push(name);
                }
                lines.push(format!("missing {name} on PATH"));
                missing = true;
            }
            Err(_) => lines.push(format!("optional {name} unavailable")),
        }
    }
    if !require.is_empty() {
        let summary = if missing_requested.is_empty() {
            "none".into()
        } else {
            missing_requested.join(", ")
        };
        lines.insert(
            0,
            format!("PATH lookup only · requested tools missing: {summary}"),
        );
    }
    if !release {
        missing |= installation_diagnostics(&mut lines, cli);
    }
    if online || !release {
        match crate::updates::diagnosis(online, cli.no_store || release) {
            Ok(note) => lines.push(note),
            Err(err) => {
                lines.push(format!("Version check failed · {err:#}"));
                missing |= online;
            }
        }
    }
    if release {
        lines.insert(
            0,
            if missing {
                "Release checks blocked"
            } else {
                "Local release checks passed"
            }
            .into(),
        );
    }
    Ok(Report {
        code: i32::from(missing),
        ..Report::ok(lines.join("\n"))
    })
}

fn installation_diagnostics(lines: &mut Vec<String>, cli: &Cli) -> bool {
    let mut missing = false;
    let mut copies = BTreeSet::new();
    let mut first_on_path = None;
    if let Ok(exe) = std::env::current_exe().and_then(fs::canonicalize) {
        copies.insert(exe);
    }
    if let Some(path) = std::env::var_os("PATH") {
        for folder in std::env::split_paths(&path).filter(|p| p.is_absolute()) {
            let exe = folder.join(format!("ye{}", std::env::consts::EXE_SUFFIX));
            if exe.is_file()
                && let Ok(exe) = fs::canonicalize(exe)
            {
                first_on_path.get_or_insert_with(|| exe.clone());
                copies.insert(exe);
            }
        }
    }
    if copies.len() > 1 {
        lines.push(format!("Multiple Ye installations · {}", copies.len()));
        if let Some(first) = first_on_path {
            lines.push(format!("  PATH selects {}", first.display()));
            copies.remove(&first);
        }
        lines.extend(copies.iter().take(3).map(|p| format!("  {}", p.display())));
    }
    match crate::workflow::State::load() {
        Ok(state) => {
            for (name, client) in ["codex", "claude"]
                .into_iter()
                .zip(crate::mcp::install::CLIENTS)
            {
                match crate::workflow::hooks::diagnose(name, state.enabled(name)) {
                    Ok((notes, problem)) => {
                        missing |= problem;
                        lines.extend(notes);
                    }
                    Err(err) => {
                        missing = true;
                        lines.push(format!("{name} hook error · {err:#}"));
                    }
                }
                match crate::mcp::install::status(client) {
                    Ok(crate::mcp::install::Status::Missing) => {}
                    Ok(status) => lines.push(format!("{name} MCP · {}", status.label())),
                    Err(err) => {
                        missing = true;
                        lines.push(format!("{name} MCP error · {err:#}"));
                    }
                }
            }
        }
        Err(err) => {
            missing |= !cli.no_store || storage::base_dir().is_ok();
            lines.push(format!("Cannot read workflow · {err:#}"));
        }
    }
    match crate::updates::integrity() {
        Ok(Some(note)) => lines.push(note),
        Ok(None) => {}
        Err(err) => {
            missing = true;
            lines.push(format!("Managed installation damaged · {err:#}"));
        }
    }
    if cli.save_runs() {
        match storage::check_dir() {
            Ok(()) => lines.push("ok log storage".into()),
            Err(e) => {
                missing = true;
                lines.push(format!("log storage unavailable · {e}"));
            }
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::CaptureInfo;
    use clap::Parser;

    #[test]
    fn verify_minimum_covers_complete_metadata() {
        let id = "y-Ab1234567890";
        for flags in [vec![], vec!["--json"], vec!["--detail"]] {
            let mut cli = Cli::try_parse_from(["ye", "verify"].into_iter().chain(flags)).unwrap();
            for (state, code) in [("failed", i32::MIN), ("ok", 0), ("timeout", 124)] {
                let mut report = Report {
                    code,
                    ..Default::default()
                };
                let count = 64;
                cli.budget = (count * if cli.json { 128 } else { 82 } + 64) as u32;
                for n in 1..=count {
                    let result = Report {
                        code,
                        run: Some(id.into()),
                        truncated: true,
                        capture: CaptureInfo {
                            state,
                            incomplete: true,
                            save_failed: false,
                        },
                        ..Default::default()
                    };
                    report.items.push(Item {
                        op: "check",
                        code,
                        truncated: true,
                        text: format!(
                            "{} · step {n}/{count} {}\n{}",
                            crate::runner::heading(
                                &storage::Log {
                                    code,
                                    state: state.into(),
                                    incomplete: true,
                                    ..Default::default()
                                },
                                Some(id),
                                cli.compact()
                            ),
                            "long path 你好 ".repeat(25),
                            "log".repeat(100)
                        ),
                        essential: essential(n, count, &result, &cli),
                    });
                }
                let rendered = report.render(&cli).unwrap();
                assert!(
                    rendered.chars().count() < cli.budget as usize,
                    "{} / {} ({state})",
                    rendered.chars().count(),
                    cli.budget
                );
                assert_eq!(rendered.matches(id).count(), count);
                assert_eq!(rendered.matches("INCOMPLETE CAPTURE").count(), count);
            }
        }
    }
}
