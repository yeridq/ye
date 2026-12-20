use crate::{Report, cli::Cli, runner, storage};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, ValueEnum};
use std::{
    ffi::OsString,
    fs,
    io::{self, IsTerminal, Read, Write},
    path::PathBuf,
    time::{Duration, Instant},
};

mod development;
mod files;
mod lines;
mod media;
mod network;
mod powershell;
mod session;
pub(crate) use session::active as in_session;
pub(crate) use session::version::Stamp;
mod shell;
mod system;
pub(crate) use system::{disks, processes};

#[derive(Args, Default)]
pub struct Options {
    #[arg(long, help = "Summarize the result. Add --store to save it for replay")]
    capture: bool,
    #[arg(long, short = 't', value_parser = clap::value_parser!(u64).range(1..), help = "Stop execution after SECONDS", value_name = "SECONDS")]
    timeout: Option<u64>,
}

#[derive(Args)]
pub struct Tool {
    #[command(flatten)]
    pub options: Options,
    #[arg(long, conflicts_with_all = ["argv", "capture", "timeout"], help = "Run trusted tool requests as JSON lines until EOF. Can write files and run programs")]
    pub session: bool,
    #[arg(required_unless_present = "session", num_args = 1.., trailing_var_arg = true, value_name = "ARG", help = "A name from ye tools followed by its arguments")]
    pub argv: Vec<OsString>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Engine {
    Bash,
    #[value(alias = "pwsh")]
    Powershell,
}

#[derive(Args)]
pub struct Shell {
    #[command(flatten)]
    options: Options,
    #[arg(value_enum, ignore_case = true)]
    engine: Engine,
    #[arg(
        required_unless_present = "file",
        conflicts_with = "file",
        help = "One string of trusted shell code"
    )]
    script: Option<String>,
    #[arg(short, long, help = "Run a script file")]
    file: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Builtin,
    Utility,
    Program,
    Cmdlet,
}

const GROUPS: &[(Group, &str, &str)] = &[
    (
        Group::Builtin,
        "Bash",
        "cd echo [ break kill printf continue time true test eval read : set",
    ),
    (
        Group::Utility,
        "Utilities",
        "grep cut head tail sed cat date ls awk tr nohup timeout wc sleep ps tee sort seq cp uniq rm basename stat mkdir paste bc find mv pkill fold od zcat xxd unzip file df du xargs",
    ),
    (
        Group::Program,
        "Programs",
        "npm python npx bash ping node powershell git curl tasklist wmic ffmpeg",
    ),
    (
        Group::Cmdlet,
        "PowerShell",
        "Select-Object ForEach-Object Select-String Start-Sleep Get-Content Invoke-RestMethod Where-Object Resolve-Path Get-NetTCPConnection New-Object Out-Null Get-ChildItem Get-Process Format-Table Get-CimInstance Start-Process Sort-Object ConvertTo-Json Measure-Object Get-Location Out-String Test-Path Get-Date Join-Path Get-Item Get-ItemProperty Set-Content ConvertFrom-Json Remove-Item Split-Path Set-Location Invoke-WebRequest Group-Object Format-List Stop-Process Get-PSDrive Copy-Item Get-Command Get-FileHash New-Item Move-Item Rename-Item Add-Content Out-File Tee-Object Write-Output Import-Csv Export-Csv",
    ),
];

pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    catalog().map(|(_, name)| name)
}

fn catalog() -> impl Iterator<Item = (Group, &'static str)> {
    GROUPS.iter().flat_map(|&(group, _, names)| {
        names
            .split_ascii_whitespace()
            .map(move |name| (group, name))
    })
}

fn lookup(input: &str) -> Result<(Group, &'static str)> {
    catalog()
        .find(|&(group, name)| {
            name == input || (group == Group::Cmdlet && name.eq_ignore_ascii_case(input))
        })
        .with_context(|| {
            format!("unknown command {input:?} · see ye tools, ye native -- PROGRAM or use ye run -- PROGRAM")
        })
}

pub fn list(check: bool, name: Option<&str>) -> Result<Report> {
    if let Some(name) = name
        && crate::ops::NAMES.split_whitespace().any(|n| n == name)
    {
        return Ok(Report::ok(format!("ye {name} · see ye {name} --help")));
    }
    let names: std::collections::BTreeSet<_> = catalog().map(|(_, name)| name).collect();
    ensure!(names.len() == catalog().count(), "duplicate tool name");
    if let Some(input) = name {
        let (group, name) = lookup(input)?;
        let prefix = if matches!(name, "find" | "test" | "read") {
            "ye tool"
        } else {
            "ye"
        };
        let detail = match name {
            "npm" => {
                "locked installation, scripts, test, start, run, pkg get and dependency listing"
            }
            "npx" => "tsx and TypeScript checks",
            "node" => "embedded language subset, inline code and scripts",
            "python" => "embedded scripts, --native or -m for system Python",
            "git" => {
                "local repositories using libgit2, native Git for status --porcelain and diff --check"
            }
            "ffmpeg" => {
                "native image edits, optional FFmpeg 9 libraries for short H.264 exports, --native for system FFmpeg"
            }
            "powershell" => "native object pipelines",
            "wmic" => {
                "Windows WMI queries via CLASS [where FILTER] get FIELD[,FIELD] with key=value or /format:csv output"
            }
            "Get-ItemProperty" => {
                "file properties and Windows registry values, optional -Name NAME[,NAME]"
            }
            "Rename-Item" => "PATH -NewName NAME in the same directory, with -WhatIf or -PassThru",
            "Start-Process" | "nohup" => "start an explicit program",
            _ if group == Group::Cmdlet => "native object operation",
            _ => "in-process command",
        };
        return Ok(Report::ok(format!("{prefix} {name} [ARG...] · {detail}")));
    }
    if check {
        return Ok(Report::ok(format!(
            "{} native commands registered · no external tool lookup",
            names.len()
        )));
    }
    let mut text = vec![format!(
        "{} commands · ye NAME [ARG...] · use ye tool NAME for find, read and test",
        names.len()
    )];
    for (_, category, names) in GROUPS {
        text.push(format!("{category} · {names}"));
    }
    text.push(format!("Operations · {}", crate::ops::NAMES));
    text.push(
        "Use ye tools NAME for scope. Embedded languages support a subset of upstream commands."
            .into(),
    );
    Ok(Report::ok(text.join("\n")))
}

#[derive(Default)]
struct Output {
    out: Vec<u8>,
    err: Vec<u8>,
    code: i32,
}

impl Output {
    fn bytes(out: impl Into<Vec<u8>>) -> Self {
        Self {
            out: out.into(),
            ..Default::default()
        }
    }
    fn line(text: impl std::fmt::Display) -> Self {
        Self::bytes(format!("{text}\n"))
    }
    fn fail(code: i32, message: impl std::fmt::Display) -> Self {
        Self {
            code,
            err: format!("{message}\n").into_bytes(),
            ..Default::default()
        }
    }
}

fn stdin() -> Result<Vec<u8>> {
    if let Some(bytes) = session::input() {
        return Ok(bytes);
    }
    let mut data = Vec::new();
    if !io::stdin().is_terminal() {
        io::stdin().lock().read_to_end(&mut data)?;
    }
    Ok(data)
}

fn reader() -> Box<dyn io::BufRead> {
    match session::input() {
        Some(bytes) => Box::new(io::Cursor::new(bytes)),
        None => Box::new(io::stdin().lock()),
    }
}

fn dispatch(name: &str, args: &[String]) -> Result<Output> {
    let (group, name) = lookup(name)?;
    match name {
        "head" | "tail" | "grep" | "cut" | "cat" | "wc" | "tee" => lines::run(name, args),
        "ls" | "mkdir" | "rm" | "cp" | "mv" | "stat" | "du" | "zcat" | "unzip" | "cd" => {
            files::run(name, args)
        }
        "ps" | "tasklist" | "kill" | "pkill" | "wmic" | "df" | "nohup" | "sleep" => {
            system::run(name, args)
        }
        "curl" | "ping" => network::run(name, args),
        "npm" | "npx" | "git" => development::run(name, args),
        "ffmpeg" => media::run(args),
        "powershell" => powershell::program(args),
        "time" => {
            let start = Instant::now();
            let mut output = nested(args)?;
            writeln!(output.err, "real {:.3}s", start.elapsed().as_secs_f64())?;
            Ok(output)
        }
        "timeout" => {
            ensure!(!session::active(), "timeout requires a standalone command");
            let duration = system::duration(args.first().context("timeout SECONDS COMMAND")?)?;
            let args = args[1..].to_vec();
            timed(Some(duration), move || nested(&args))
        }
        _ if group == Group::Cmdlet => powershell::direct(name, args),
        _ => shell::builtin(name, args),
    }
}

pub fn tool(tool: &Tool, cli: &Cli) -> Result<Report> {
    if tool.session {
        return session::serve(cli);
    }
    invoke(&tool.argv, &tool.options, cli)
}

fn nested(args: &[String]) -> Result<Output> {
    let (name, args) = args.split_first().context("expected a native command")?;
    dispatch(name, args)
}

fn timed(
    limit: Option<Duration>,
    run: impl FnOnce() -> Result<Output> + Send + 'static,
) -> Result<Output> {
    let Some(limit) = limit else { return run() };
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let _ = tx.send(run());
        })?;
    match rx.recv_timeout(limit) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(Output::fail(124, "timeout")),
        Err(_) => bail!("command interrupted"),
    }
}

fn execute(
    cli: &Cli,
    opts: &Options,
    run: impl FnOnce() -> Result<Output> + Send + 'static,
) -> Result<Report> {
    let start = Instant::now();
    let mut output = timed(opts.timeout.map(Duration::from_secs), run)?;
    let size = (output.out.len() + output.err.len()) as u64;
    let capture = opts.capture || cli.json || cli.detail || opts.timeout.is_some();
    let binary = output.out.contains(&0) || std::str::from_utf8(&output.out).is_err();
    let direct = !cli.inside_task
        && (cli.raw || (!capture && (binary || size < cli.output_limit(output.code != 0) as u64)));
    if direct {
        for result in [
            io::stdout().lock().write_all(&output.out),
            io::stderr().lock().write_all(&output.err),
        ] {
            if let Err(error) = result
                && error.kind() != io::ErrorKind::BrokenPipe
            {
                return Err(error.into());
            }
        }
    }
    if capture {
        let state = match output.code {
            0 => "ok",
            124 => "timeout",
            _ => "failed",
        };
        output.out.truncate(storage::STREAM_LIMIT);
        output.err.truncate(storage::STREAM_LIMIT);
        let log = storage::Log {
            command: None,
            kind: cli.action.name().into(),
            code: output.code,
            elapsed: start.elapsed().as_millis(),
            state: state.into(),
            incomplete: size > (output.out.len() + output.err.len()) as u64,
            stderr_len: Some(output.err.len() as u64),
            out: output.out,
            err: output.err,
        };
        return runner::finish(log, size, state, cli);
    }
    let mut report = Report {
        code: output.code,
        captured: size,
        passthrough: direct,
        ..Report::default()
    };
    if !direct {
        report.text = crate::clean(&output.out);
        if !output.err.is_empty() {
            if !report.text.is_empty() && !report.text.ends_with('\n') {
                report.text.push('\n');
            }
            report.text += &crate::clean(&output.err);
        }
        crate::compact::remember(&mut report, cli, output.out, output.err);
    }
    Ok(report)
}

pub fn invoke(argv: &[OsString], opts: &Options, cli: &Cli) -> Result<Report> {
    if !cli.inside_task && opts.timeout.is_none() {
        let name = argv.first().and_then(|s| s.to_str()).unwrap_or("");
        if name == "rg" {
            if argv.len() == 2 && (argv[1] == "--help" || argv[1] == "-h") {
                return Ok(Report::ok(
                    "ye rg [-inFlc] [-g GLOB] [-C LINES] [--hidden] [--no-ignore] [--max-columns N] [--max-columns-preview] PATTERN [PATH...]\nye rg --files [-g GLOB] [--hidden] [--no-ignore] [PATH]\nUse -g '!GLOB' for exclusions.",
                ));
            }
            let args = argv[1..]
                .iter()
                .map(|a| a.to_str().context("expected Unicode arguments"))
                .collect::<Result<Vec<_>>>()?;
            let q = crate::route::rg_query(&args, true)
                .context("unsupported rg arguments, use ye native -- rg")?;
            return crate::query::one(&q, &Default::default(), cli);
        }
        if matches!(name, "python" | "ffmpeg") {
            let args = &argv[1..];
            if name == "python"
                && cli.compact()
                && let Some(text) = shell::json_tool(args)
            {
                return Ok(Report::ok(text));
            }
            let first = args.first().and_then(|s| s.to_str());
            let external = first == Some("--native")
                || if name == "python" {
                    matches!(
                        first,
                        Some("-m" | "-X" | "-I" | "-u" | "-B" | "-O" | "-E" | "-S" | "-s" | "-W")
                    )
                } else {
                    media::external(args)
                };
            if external {
                let tuned = if name == "ffmpeg" && first != Some("--native") {
                    media::short_decode(args, cli.compact() && !opts.capture)
                } else {
                    None
                };
                let args = if first == Some("--native") {
                    &args[1..]
                } else {
                    match &tuned {
                        #[cfg(windows)]
                        Some(media::ShortDecode::Complete) => {
                            return Ok(Report {
                                passthrough: true,
                                ..Report::default()
                            });
                        }
                        Some(media::ShortDecode::External(args)) => args,
                        None => args,
                    }
                };
                return crate::ops::forward(&argv[0], args, name, cli);
            }
        }
    }
    let args = argv
        .iter()
        .map(|s| {
            s.to_str()
                .map(str::to_owned)
                .context("expected Unicode arguments")
        })
        .collect::<Result<Vec<_>>>()?;
    execute(cli, opts, move || nested(&args))
}

pub(crate) fn task_tool(argv: &[OsString], parallel: bool) -> Result<&'static str> {
    let (_, name) = lookup(
        argv.first()
            .and_then(|s| s.to_str())
            .context("missing command")?,
    )?;
    ensure!(
        !matches!(
            name,
            "Start-Process" | "nohup" | "powershell" | "time" | "timeout" | "cd" | "Set-Location"
        ),
        "{name} is unavailable in named tasks"
    );
    if parallel {
        ensure!(
            matches!(
                name,
                "date"
                    | "echo"
                    | "stat"
                    | "ls"
                    | "du"
                    | "df"
                    | "Get-Content"
                    | "Get-Item"
                    | "Get-ItemProperty"
                    | "Get-ChildItem"
                    | "Test-Path"
                    | "Get-Process"
                    | "Get-Date"
                    | "Get-NetTCPConnection"
                    | "Resolve-Path"
                    | "Get-CimInstance"
                    | "Get-Location"
            ) || (name == "npx" && argv.get(1).is_some_and(|s| s == "tsc")),
            "parallel steps require independent native reads or checks"
        );
    }
    Ok(name)
}

pub fn script(shell: &Shell, cli: &Cli) -> Result<Report> {
    let source = match &shell.file {
        Some(path) => fs::read_to_string(path).with_context(|| path.display().to_string())?,
        None => shell.script.clone().context("missing script")?,
    };
    let engine = shell.engine;
    execute(cli, &shell.options, move || match engine {
        Engine::Bash => shell::script(&source, &[]),
        Engine::Powershell => powershell::pipeline(&source),
    })
}
