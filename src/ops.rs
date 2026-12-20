use crate::{
    Report,
    cli::{Cli, Run},
    runner, tools,
};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand, ValueEnum};
use std::{
    ffi::{OsStr, OsString},
    fmt::Write as _,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::Command,
};
pub(crate) mod files;
pub(crate) mod mp4;
mod native;
#[cfg(windows)]
mod rustup;
mod screen;

pub const NAMES: &str =
    "hash probe gpu append sys screenshot py uv cargo fmt compare process archive java rg";

#[derive(Args)]
pub struct Forward {
    #[arg(trailing_var_arg=true,allow_hyphen_values=true,num_args=0..,value_name="ARG")]
    args: Vec<OsString>,
}

#[derive(Args)]
pub struct Python {
    #[arg(
        long,
        value_name = "PATH",
        help = "Run this absolute interpreter path directly, skipping Python launcher selection"
    )]
    python_exe: Option<PathBuf>,
    #[command(flatten)]
    forward: Forward,
}

#[cfg(test)]
#[test]
fn fast_launcher_arguments_match_the_full_parser() {
    use crate::cli::Action;
    use clap::Parser;
    let launch = |options: Cli| {
        assert!(!options.raw && !options.json && !options.no_store && !options.store);
        match options.action {
            Action::Ops(Ops::Py(p)) => (p.python_exe, p.forward.args),
            Action::Ops(Ops::Uv(v)) => (None, v.args),
            _ => unreachable!(),
        }
    };
    for args in [
        vec![
            "py",
            "--python-exe",
            if cfg!(windows) {
                "C:\\bin\\py.exe"
            } else {
                "/bin/python"
            },
            "-c",
            "print(1)",
        ],
        vec!["uv", "--version"],
        vec!["py", "--version"],
        vec!["uv", "run", "--offline", "--", "--raw"],
        vec!["py", "job.py", "--no-store", "--python-exe", "x"],
        vec!["py", "--", "--raw", "--json"],
        vec!["py", "-c", "print(12)", "--store"],
        vec!["py", "-m", "json.tool", "--help"],
    ] {
        let quick = Cli::common_command(args.iter().map(OsString::from)).unwrap();
        let full = Cli::try_parse_from(std::iter::once("ye").chain(args)).unwrap();
        assert_eq!(launch(quick), launch(full));
    }
    for flag in [
        "--raw",
        "--store",
        "--json",
        "--help",
        "--python-exe",
        "--budget",
        "-C",
    ] {
        assert!(
            Cli::common_command(["py", flag, "file"].into_iter().map(OsString::from)).is_none()
        );
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub enum JdkTool {
    Javap,
    Jcmd,
    Jstat,
}

#[derive(Subcommand)]
pub enum Ops {
    #[command(about = "Stream SHA-256 or SHA-512 hashes for files or stdin")]
    Hash(files::Hash),
    #[command(
        about = "Read stream metadata without decoding the media",
        visible_alias = "ffprobe"
    )]
    Probe {
        file: PathBuf,
        #[arg(long, help = "Output ffprobe stream and format JSON")]
        streams: bool,
    },
    #[command(about = "Summarize NVIDIA utilization, memory, power and temperature")]
    Gpu {
        #[arg(long)]
        id: Option<u32>,
        #[arg(long, help = "Comma-separated nvidia-smi fields")]
        fields: Option<String>,
    },
    #[command(about = "Append UTF-8 lines or exact stdin bytes to a file")]
    Append(files::Append),
    #[command(about = "Show CPU, memory and filesystem capacity")]
    Sys,
    #[command(about = "Save the Windows desktop or a rectangular region as PNG")]
    Screenshot(screen::Screenshot),
    #[command(about = "Run the installed Python launcher with its original arguments")]
    Py(Python),
    #[command(about = "Run the installed uv with its original arguments")]
    Uv(Forward),
    #[command(about = "Run Cargo and summarize build, check or test results")]
    Cargo(Forward),
    #[command(about = "Run rustfmt with its original flags and compact diagnostics")]
    Fmt(Forward),
    #[command(about = "Compare two files as line multisets, preserving duplicate counts")]
    Compare(files::Compare),
    #[command(about = "List matching processes with PID, CPU seconds and resident memory")]
    Process {
        #[arg(value_name = "NAME_GLOB")]
        name: Option<String>,
        #[arg(long)]
        pid: Option<u32>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long)]
        by_cpu: bool,
    },
    #[command(about = "List, filter and summarize ZIP, JAR, TAR and compressed TAR entries")]
    Archive(files::Archive),
    #[command(about = "Run javap, jcmd or jstat and retain compact diagnostics")]
    Java {
        #[arg(long)]
        jdk: Option<PathBuf>,
        tool: JdkTool,
        #[command(flatten)]
        args: Forward,
    },
}

pub(crate) fn forward(program: &OsStr, args: &[OsString], kind: &str, cli: &Cli) -> Result<Report> {
    let run = Run {
        argv: std::iter::once(program.to_owned())
            .chain(args.iter().cloned())
            .collect(),
        timeout: None,
        remember: false,
        argv_file: None,
    };
    if matches!(kind, "py" | "uv")
        && (cli.compact() || cli.raw)
        && !cli.explicit_budget
        && !cli.save_runs()
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
    {
        return crate::route::external(&run.argv, cli, cli.action.name());
    }
    runner::capture(runner::Session::new()?.as_ref(), &run, cli, kind)
}

pub(crate) fn compiler_command(args: &[OsString]) -> Option<Command> {
    #[cfg(windows)]
    {
        rustup::direct(args)
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        None
    }
}

impl Ops {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hash(_) => "hash",
            Self::Probe { .. } => "probe",
            Self::Gpu { .. } => "gpu",
            Self::Append(_) => "append",
            Self::Sys => "sys",
            Self::Screenshot(_) => "screenshot",
            Self::Py(_) => "py",
            Self::Uv(_) => "uv",
            Self::Cargo(_) => "cargo",
            Self::Fmt(_) => "fmt",
            Self::Compare(_) => "compare",
            Self::Process { .. } => "process",
            Self::Archive(_) => "archive",
            Self::Java { .. } => "java",
        }
    }
    pub fn run(&self, cli: &Cli) -> Result<Report> {
        match self {
            Self::Hash(o) => o.run(),
            Self::Append(o) => o.run().map(|mut r| {
                r.passthrough = !cli.json;
                r
            }),
            Self::Compare(o) => o.run(),
            Self::Archive(o) => o.run(cli),
            Self::Screenshot(o) => o.run(cli),
            Self::Probe { file, streams } => probe(file, *streams),
            Self::Gpu { id, fields } => {
                if !cli.raw
                    && fields.is_none()
                    && let Some(text) = native::gpu(*id)
                {
                    return Ok(Report::ok(text));
                }
                let custom = fields.is_some();
                let fields = fields.as_deref().unwrap_or(
                    "index,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw"
                );
                ensure!(
                    !fields.is_empty()
                        && fields
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"._,-".contains(&c)),
                    "invalid GPU fields"
                );
                let mut cmd = Command::new("nvidia-smi");
                if let Some(id) = id {
                    cmd.args(["-i", &id.to_string()]);
                }
                let csv = output(cmd.args([
                    format!("--query-gpu={fields}"),
                    "--format=csv,nounits".into(),
                ]))?;
                if cli.raw || custom {
                    return Ok(Report::ok(csv.trim_end()));
                }
                let mut lines = Vec::new();
                for row in csv::Reader::from_reader(csv.as_bytes()).records() {
                    let r = row?;
                    ensure!(r.len() == 7, "unexpected GPU report");
                    let v = |i: usize| r[i].trim();
                    lines.push(format!(
                        "{} {} · GPU {}% · {}/{} MiB · {}°C · {} W",
                        v(0),
                        v(1),
                        v(2),
                        v(3),
                        v(4),
                        v(5),
                        v(6)
                    ));
                }
                Ok(Report::ok(lines.join("\n")))
            }
            Self::Sys => {
                use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};
                let s = System::new_with_specifics(
                    RefreshKind::nothing()
                        .with_memory(MemoryRefreshKind::everything())
                        .with_cpu(CpuRefreshKind::nothing()),
                );
                let gib = |n: u64| n as f64 / 1073741824.;
                let mut text = format!(
                    "{} · {} · {} logical CPUs\nRAM {:.1}/{:.1} GiB available",
                    System::long_os_version().unwrap_or_default(),
                    s.cpus().first().map_or("", |c| c.brand()).trim(),
                    s.cpus().len(),
                    gib(s.available_memory()),
                    gib(s.total_memory())
                );
                for d in tools::disks() {
                    write!(
                        text,
                        "\n{} {:.1}/{:.1} GiB free",
                        d["Root"].as_str().unwrap_or("?"),
                        gib(d["Free"].as_u64().unwrap_or(0)),
                        gib(d["Total"].as_u64().unwrap_or(0))
                    )?;
                }
                Ok(Report::ok(text))
            }
            Self::Process {
                name,
                pid,
                limit,
                by_cpu,
            } => {
                let mut rows = tools::processes(*pid, name.as_deref(), false)?;
                let key = if *by_cpu { "CPU" } else { "WorkingSet64" };
                rows.sort_by(|a, b| {
                    b[key]
                        .as_f64()
                        .unwrap_or(0.)
                        .total_cmp(&a[key].as_f64().unwrap_or(0.))
                });
                if *limit > 0 {
                    rows.truncate(*limit);
                }
                if cli.raw {
                    return Ok(Report::ok(serde_json::to_string(&rows)?));
                }
                let mut text = String::from("PID MiB CPU(s) NAME");
                for r in rows {
                    write!(
                        text,
                        "\n{} {} {:.2} {}",
                        r["Id"],
                        r["WorkingSet64"].as_u64().unwrap_or_default() / 1048576,
                        r["CPU"].as_f64().unwrap_or_default(),
                        r["Name"].as_str().unwrap_or("?")
                    )?;
                }
                Ok(Report::ok(text))
            }
            Self::Py(a) => {
                let selected;
                let program = if let Some(path) = &a.python_exe {
                    ensure!(
                        path.is_absolute() && path.is_file(),
                        "--python-exe requires an absolute path to an existing interpreter"
                    );
                    path.as_os_str()
                } else if cli.compact()
                    && !cli.explicit_budget
                    && !cli.save_runs()
                    && let Some(path) = crate::optimized::interpreter(&a.forward.args)
                {
                    selected = path;
                    selected.as_os_str()
                } else {
                    OsStr::new("py")
                };
                forward(program, &a.forward.args, "py", cli)
            }
            Self::Uv(a) => {
                if a.args.len() == 1
                    && a.args[0] == "--version"
                    && cli.compact()
                    && !cli.explicit_budget
                    && !cli.save_runs()
                    && let Some(report) = crate::optimized::uv_version()
                {
                    return Ok(report);
                }
                forward(OsStr::new("uv"), &a.args, "uv", cli)
            }
            Self::Cargo(a) => {
                let kind = match a.args.first().and_then(|s| s.to_str()) {
                    Some("test" | "t") => "test",
                    Some("build" | "b" | "check" | "clippy") => "build",
                    _ => "run",
                };
                forward(OsStr::new("cargo"), &a.args, kind, cli)
            }
            Self::Fmt(a) => forward(OsStr::new("rustfmt"), &a.args, "rustfmt", cli),
            Self::Java { jdk, tool, args } => {
                let name = match tool {
                    JdkTool::Javap => "javap",
                    JdkTool::Jcmd => "jcmd",
                    JdkTool::Jstat => "jstat",
                };
                let program = jdk
                    .clone()
                    .or_else(|| std::env::var_os("JAVA_HOME").map(PathBuf::from))
                    .map_or_else(
                        || PathBuf::from(name),
                        |p| {
                            p.join("bin")
                                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
                        },
                    );
                if cli.compact()
                    && matches!(tool, JdkTool::Javap)
                    && let Some(text) = native::javap(&program, &args.args)
                {
                    return Ok(Report::ok(text));
                }
                forward(program.as_os_str(), &args.args, name, cli)
            }
        }
    }
}

fn method_summary(
    mut out: String,
    names: std::collections::BTreeMap<impl AsRef<str>, usize>,
) -> String {
    let members = names.values().sum::<usize>();
    out.push_str(&format!(" · {members} signatures\n"));
    out.push_str(
        &names
            .iter()
            .map(|(name, count)| {
                let name = name.as_ref();
                if *count == 1 {
                    name.to_owned()
                } else {
                    format!("{name}×{count}")
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    );
    out
}

pub(crate) fn summary(kind: &str, code: i32, bytes: &[u8]) -> Option<crate::diagnostics::Summary> {
    if !matches!(kind, "javap" | "jcmd" | "jstat" | "rustfmt") {
        return None;
    }
    let input = crate::clean(bytes);
    let lines = input.lines().collect::<Vec<_>>();
    let text = match kind {
        "javap" if code == 0 && lines.len() > 10 => {
            let mut out = String::new();
            let mut names = std::collections::BTreeMap::<&str, usize>::new();
            for line in lines {
                if line.ends_with('{') && !line.starts_with(' ') {
                    if !out.is_empty() {
                        return None;
                    }
                    out.push_str(line.trim_end_matches(" {"));
                } else if line.trim_end().ends_with(';')
                    && let Some((sig, _)) = line.split_once('(')
                    && let Some(name) = sig.split_whitespace().next_back()
                {
                    *names.entry(name).or_default() += 1;
                }
            }
            if out.is_empty() || names.is_empty() {
                return None;
            }
            method_summary(out, names)
        }
        "jstat" if code == 0 && lines.len() > 3 => format!(
            "{}\n{} samples · latest\n{}",
            lines[0],
            lines.len() - 1,
            lines.last()?
        ),
        "jcmd" if code == 0 && lines.len() > 12 => format!(
            "{}\n… {} lines omitted\n{}",
            lines[..5].join("\n"),
            lines.len() - 10,
            lines[lines.len() - 5..].join("\n")
        ),
        "rustfmt" if code == 1 && lines.first()?.starts_with("Diff in ") && lines.len() > 10 => {
            let count = lines.iter().filter(|s| s.starts_with("Diff in ")).count();
            format!("{count} formatting differences\n{}", lines[..10].join("\n"))
        }
        _ => return None,
    };
    Some(crate::diagnostics::Summary {
        text,
        partial: true,
    })
}

fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .output()
        .with_context(|| format!("cannot run {}", cmd.get_program().to_string_lossy()))?;
    if !out.status.success() {
        bail!(
            "{} failed ({}) {}",
            cmd.get_program().to_string_lossy(),
            out.status,
            crate::clean(&out.stderr).trim()
        )
    }
    Ok(String::from_utf8(out.stdout)?)
}

pub(crate) fn probe(file: &Path, streams: bool) -> Result<Report> {
    ensure!(file.is_file(), "expected a local media file");
    if !streams && let Some(info) = mp4::metadata(file) {
        return describe_media(&info);
    }
    let mut cmd = Command::new("ffprobe");
    cmd.args(["-v", "error"]);
    if streams {
        cmd.args(["-show_format", "-show_streams"]);
    } else {
        cmd.args(["-show_entries","format=format_name,duration,size,bit_rate:stream=index,codec_name,codec_type,width,height,avg_frame_rate,nb_frames,pix_fmt,duration,bit_rate,sample_rate,channels"]);
    }
    let data = output(
        cmd.args(["-of", "json", "-i"])
            .arg(std::path::absolute(file)?),
    )?;
    let info: serde_json::Value = serde_json::from_str(&data)?;
    if streams {
        return Ok(Report::ok(serde_json::to_string(&info)?));
    }
    describe_media(&info)
}

fn describe_media(info: &serde_json::Value) -> Result<Report> {
    let fmt = &info["format"];
    let value = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => "?".into(),
        _ => v.to_string(),
    };
    let mut text = format!(
        "{} · {}s · {} bytes · {} bps",
        value(&fmt["format_name"]),
        value(&fmt["duration"]),
        value(&fmt["size"]),
        value(&fmt["bit_rate"])
    );
    for s in info["streams"]
        .as_array()
        .context("missing media streams")?
    {
        write!(
            text,
            "\n#{} {} {}",
            s["index"],
            value(&s["codec_type"]),
            value(&s["codec_name"])
        )?;
        match s["codec_type"].as_str() {
            Some("video") => write!(
                text,
                " {}x{} {} fps {} frames {}",
                s["width"],
                s["height"],
                value(&s["avg_frame_rate"]),
                value(&s["nb_frames"]),
                value(&s["pix_fmt"])
            )?,
            Some("audio") => write!(text, " {} Hz {}ch", value(&s["sample_rate"]), s["channels"])?,
            _ => (),
        }
        if let Some(d) = s["duration"].as_str() {
            write!(text, " {d}s")?;
        }
        if let Some(b) = s["bit_rate"].as_str() {
            write!(text, " {b} bps")?;
        }
    }
    Ok(Report::ok(text))
}
