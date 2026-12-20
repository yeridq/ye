use crate::{
    Report,
    cli::{Cli, Query},
    compact, query,
};
use anyhow::{Result, ensure};
use clap::Parser;
use std::{env, ffi::OsString, fs, io, process::Command};

#[cfg(windows)]
pub(crate) mod lookup;

#[derive(clap::Args, Default)]
pub struct Options {
    #[arg(long, help = "Allow human-readable summaries for selected commands")]
    agent: bool,
    #[arg(long, help = "Show the selected handler without executing it")]
    pub plan: bool,
    #[arg(long, help="Report installed workflow tools without running them", conflicts_with_all=["argv","agent","plan"])]
    audit: bool,
    #[arg(last=true, num_args=1.., required_unless_present="audit")]
    pub(crate) argv: Vec<OsString>,
}

impl Options {
    pub(crate) fn parse(mut args: Vec<OsString>) -> Option<Self> {
        let agent = args.first().is_some_and(|s| s == "--agent");
        let split = usize::from(agent);
        if args.len() > split + 1 && args[split] == "--" {
            args.drain(..=split);
            return Some(Self {
                agent,
                argv: args,
                ..Self::default()
            });
        }
        crate::cli::parse_args(args)
    }
}

pub fn git_passthrough(argv: &[OsString]) -> bool {
    let Some((name, mut args)) = argv.split_first() else {
        return false;
    };
    if name != "git" {
        return false;
    }
    while args.len() >= 2 && args[0] == "-C" {
        args = &args[2..]
    }
    if args.first().is_some_and(|a| a == "diff") {
        let mut check = false;
        for arg in &args[1..] {
            match arg.to_str() {
                Some("--") => break,
                Some("--check") => check = true,
                Some("--staged" | "--cached" | "--no-color") => (),
                Some(value) if !value.starts_with('-') => (),
                _ => return false,
            }
        }
        return check;
    }
    args.first().is_some_and(|a| a == "status")
        && args[1..].iter().take_while(|a| *a != "--").any(|a| {
            matches!(
                a.to_str(),
                Some(
                    "--porcelain"
                        | "--porcelain=v1"
                        | "--porcelain=v2"
                        | "-z"
                        | "--null"
                        | "-sz"
                        | "-zs"
                )
            )
        })
}

pub(crate) fn rg_query(args: &[&str], direct: bool) -> Option<Query> {
    let mapped = crate::workflow::rewrite::search(args, direct)?;
    if mapped.get(1) == Some(&"find") {
        let mut search = crate::cli::Find::parse(mapped[2..].iter().map(OsString::from).collect())?;
        search.ripgrep = direct;
        return Some(Query::Find(search));
    }
    crate::cli::BatchOp::try_parse_from(mapped)
        .ok()
        .map(|p| p.op)
}

fn enabled(name: &str) -> bool {
    let listed = |key: &str| {
        env::var_os(key).map(|v| {
            v.to_string_lossy()
                .split(',')
                .any(|s| s.trim().eq_ignore_ascii_case(name))
        })
    };
    listed("YE_ROUTE_ALLOW").unwrap_or(true) && !listed("YE_ROUTE_EXCLUDE").unwrap_or(false)
}

#[cfg(windows)]
fn search_dirs(program: &std::ffi::OsStr, paths: &std::ffi::OsStr) -> Option<OsString> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GetLastError, INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::{
            FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, WIN32_FIND_DATAW,
        },
    };
    let name = program.to_str()?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let extensions = env::var_os("PATHEXT")?;
    if !extensions
        .to_str()?
        .split(';')
        .all(|ext| ext.starts_with('.') && ext[1..].bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return None;
    }
    let pattern = format!("{name}.*");
    let possible = |dir: &std::path::PathBuf, wide: &mut Vec<u16>| {
        let mut data = WIN32_FIND_DATAW::default();
        wide.clear();
        wide.extend(dir.join(&pattern).as_os_str().encode_wide().chain(Some(0)));
        let handle = unsafe {
            FindFirstFileExW(
                wide.as_ptr(),
                FindExInfoBasic,
                std::ptr::from_mut(&mut data).cast(),
                FindExSearchNameMatch,
                std::ptr::null(),
                0,
            )
        };
        if handle != INVALID_HANDLE_VALUE {
            unsafe { FindClose(handle) };
            return true;
        }
        !matches!(
            unsafe { GetLastError() },
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND
        )
    };
    if crate::tools::in_session()
        && crate::optimized::enabled()
        && let Some(filtered) = lookup::filtered(paths, |dir| possible(dir, &mut Vec::new()))
    {
        return Some(filtered);
    }
    let mut paths = env::split_paths(paths).peekable();
    let mut wide = Vec::new();
    while let Some(dir) = paths.peek() {
        if !dir.is_absolute()
            || dir.as_os_str().as_encoded_bytes().starts_with(br"\\")
            || possible(dir, &mut wide)
        {
            break;
        }
        paths.next();
    }
    paths.peek()?;
    env::join_paths(paths).ok()
}

pub(crate) fn executable(
    program: impl AsRef<std::ffi::OsStr>,
) -> Result<std::path::PathBuf, which::Error> {
    let program = program.as_ref();
    #[cfg(windows)]
    if let Some(paths) = env::var_os("PATH").and_then(|paths| search_dirs(program, &paths))
        && let Ok(cwd) = env::current_dir()
    {
        return which::which_in(program, Some(paths), cwd);
    }
    which::which(program)
}

#[cfg(all(test, windows))]
#[test]
fn executable_search_preserves_path_precedence_and_extension_order() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let empty = root.join("empty");
    let first = root.join("older tools");
    let second = root.join("new tools");
    for dir in [&empty, &first, &second] {
        fs::create_dir(dir).unwrap();
    }
    let paths = env::join_paths([&empty, &first, &second]).unwrap();
    let lookup = || {
        let filtered =
            search_dirs("fixture-tool".as_ref(), &paths).unwrap_or_else(|| paths.clone());
        let expected = which::which_in("fixture-tool", Some(&paths), root).ok();
        let actual = which::which_in("fixture-tool", Some(filtered), root).ok();
        assert_eq!(actual, expected);
    };
    lookup();
    fs::write(second.join("fixture-tool.exe"), []).unwrap();
    lookup();
    fs::write(first.join("fixture-tool.cmd"), []).unwrap();
    lookup();
    fs::write(first.join("fixture-tool.exe"), []).unwrap();
    lookup();
    fs::write(empty.join("fixture-tool.config"), []).unwrap();
    lookup();
    fs::remove_file(first.join("fixture-tool.exe")).unwrap();
    lookup();
    assert!(search_dirs("fixture-tool.exe".as_ref(), &paths).is_none());
    assert!(search_dirs(r"tools\fixture-tool".as_ref(), &paths).is_none());
}

pub fn external(argv: &[OsString], cli: &Cli, op: &'static str) -> Result<Report> {
    ensure!(
        !crate::tools::in_session(),
        "native fallback requires a standalone invocation"
    );
    ensure!(
        !cli.json && !cli.detail && !cli.explicit_budget,
        "inherited streams require plain output, use ye run -- PROGRAM for formatted capture"
    );
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| anyhow::anyhow!("expected a program after --"))?;
    let Some(path) = original_program(program)? else {
        eprintln!(
            "{} not found on PATH, check ye route --audit",
            program.to_string_lossy()
        );
        return Ok(Report {
            code: 127,
            passthrough: true,
            route: Some(op),
            ..Default::default()
        });
    };
    Ok(Report {
        code: exit_code(Command::new(path).args(args).status()?),
        passthrough: true,
        route: Some(op),
        ..Default::default()
    })
}

pub(crate) fn original_program(program: &std::ffi::OsStr) -> Result<Option<std::path::PathBuf>> {
    let Ok(path) = executable(program) else {
        return Ok(None);
    };
    let path = crate::workflow::original(path);
    let resolved = path.canonicalize();
    #[cfg(windows)]
    let resolved = resolved.or_else(|error| {
        use windows_sys::Win32::Foundation::ERROR_CANT_ACCESS_FILE;
        if error.raw_os_error() == Some(ERROR_CANT_ACCESS_FILE as i32)
            && path
                .parent()
                .is_some_and(|dir| dir.ends_with("Microsoft/WindowsApps"))
            && path.symlink_metadata()?.len() == 0
        {
            Ok(path.clone())
        } else {
            Err(error)
        }
    });
    ensure!(
        resolved? != env::current_exe()?.canonicalize()?,
        "refusing to dispatch Ye to itself"
    );
    Ok(Some(path))
}

pub(crate) fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(1))
    }
    #[cfg(not(unix))]
    {
        status.code().unwrap_or(1)
    }
}

fn plain_log(path: &str) -> bool {
    use std::io::Read;
    let mut bom = [0u8; 2];
    fs::File::open(path).is_ok_and(|mut f| {
        f.metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 16 * 1024 * 1024)
            && (f.read_exact(&mut bom).is_err() || !matches!(bom, [255, 254] | [254, 255]))
    })
}

pub fn run(opts: &Options, cli: &Cli) -> Result<Report> {
    if opts.audit {
        let lines = [
            "ye",
            "git",
            "rg",
            "rtk",
            "brief-log",
            "codex",
            "claude",
            "node",
            "tsc",
            "pwsh",
            "powershell",
            "bash",
            "cat",
        ]
        .map(|name| {
            let path = which::which(name)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "missing".into());
            format!("{name} · {path}")
        });
        return Ok(Report::ok(lines.join("\n")));
    }
    dispatch(&opts.argv, opts.agent, opts.plan, cli)
}

pub(crate) fn prefer_native(part: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Policy {
        version: u32,
        native: Vec<String>,
    }
    let Some(path) = env::var_os("YE_ROUTE_POLICY") else {
        return false;
    };
    let path = std::path::Path::new(&path);
    if !path.is_absolute()
        || !path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 16384)
    {
        return false;
    }
    fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice::<Policy>(&data).ok())
        .is_some_and(|p| {
            p.version == 1
                && p.native.iter().any(|name| {
                    name == part || (name == "search" && matches!(part, "find" | "files"))
                })
        })
}

pub fn dispatch(argv: &[OsString], agent: bool, plan: bool, cli: &Cli) -> Result<Report> {
    let agent = agent && !cli.raw;
    if (!agent && argv[0] != "cat") || argv.iter().any(|a| a.to_str().is_none()) {
        return if plan {
            Ok(Report::ok("native fallback"))
        } else {
            external(argv, cli, "fallback")
        };
    }
    let args = argv
        .iter()
        .map(|s| s.to_str().unwrap_or(""))
        .collect::<Vec<_>>();
    let literal = matches!(args.as_slice(), ["rg", "-F", pattern, file]
        if agent && !pattern.starts_with('-') && !file.starts_with('-') && fs::metadata(file).is_ok_and(|m| m.is_file()));
    let search = if !literal && agent && args[0] == "rg" {
        rg_query(
            &args[1..],
            matches!(cli.action, crate::cli::Action::Auto { .. }),
        )
    } else {
        None
    };
    let op = match args.as_slice() {
        ["git", "status"] | ["git", "status", "-s" | "--short"] | ["rtk", "git", "status"]
            if agent && enabled("git") =>
        {
            "status"
        }
        ["git", "diff"] | ["git", "diff", "--staged" | "--cached"] if agent => "diff",
        ["rg", ..] if literal => "find",
        ["rg", ..] if search.is_some() => "search",
        ["Get-FileHash", file] | ["Get-FileHash", "-Path" | "-LiteralPath", file]
            if agent && !file.starts_with('-') && std::path::Path::new(file).is_file() =>
        {
            "hash"
        }
        ["Get-Content", file] | ["Get-Content", "-Path" | "-LiteralPath", file]
            if agent
                && !file.is_empty()
                && !file.starts_with('-')
                && !file.contains(['*', '?', '[']) =>
        {
            "read"
        }
        ["brief-log", file]
            if agent && !file.is_empty() && !file.starts_with('-') && plain_log(file) =>
        {
            "compact"
        }
        ["cat", file]
            if !file.is_empty()
                && !file.starts_with('-')
                && fs::metadata(file).is_ok_and(|m| m.is_file()) =>
        {
            "cat"
        }
        _ => "fallback",
    };
    let part = match op {
        "find" => "search",
        "cat" | "hash" => "read",
        "compact" => "logs",
        other => other,
    };
    let state = crate::workflow::State::load()?;
    let bypass = agent
        && !cli.json
        && !cli.detail
        && !cli.explicit_budget
        && matches!(args[0], "git" | "rg" | "cat")
        && prefer_native(if matches!(search, Some(Query::Files { .. })) {
            "files"
        } else if part == "search" {
            "find"
        } else {
            part
        })
        && executable(args[0]).is_ok();
    let op = if !bypass
        && enabled(args[0])
        && (state.fresh || (state.enabled(part) && state.enabled(args[0])))
    {
        op
    } else {
        "fallback"
    };
    if plan {
        return Ok(Report::ok(match op {
            "fallback" => "native fallback",
            "cat" => "ye cat · streaming",
            "compact" => "ye compact",
            "diff" => "ye diff",
            "read" => "ye read",
            "find" => "ye find -F",
            "search" => {
                if matches!(search, Some(Query::Files { .. })) {
                    "ye files"
                } else {
                    "ye find"
                }
            }
            "hash" => "ye hash",
            _ => "ye status",
        }));
    }
    let mut report = match op {
        "search" => query::one(&search.unwrap(), &query::Index::default(), cli)?,
        "hash" => {
            let parsed = Cli::try_parse_from(["ye", "hash", "--", args.last().unwrap()])?;
            crate::execute(&parsed)?
        }
        "status" => query::one(&Query::Status, &query::Index::default(), cli)?,
        "compact" => compact::run(args[1], cli)?,
        "read" => query::one(
            &Query::Read {
                file: argv.last().unwrap().clone().into(),
                range: None,
                lines: None,
                symbol: None,
            },
            &query::Index::default(),
            cli,
        )?,
        "diff" => query::one(
            &Query::Diff {
                staged: args.len() == 3,
                path: None,
            },
            &query::Index::default(),
            cli,
        )?,
        "find" => {
            let q = Query::Find(crate::cli::Find {
                fixed_strings: true,
                ripgrep: matches!(cli.action, crate::cli::Action::Auto { .. }),
                pattern: args[2].into(),
                paths: vec![args[3].into()],
                ..Default::default()
            });
            query::one(&q, &query::Index::default(), cli)?
        }
        "cat" => {
            ensure!(
                !cli.json && !cli.detail && !cli.explicit_budget,
                "streaming cat requires plain output"
            );
            let mut file = fs::File::open(&argv[1])?;
            io::copy(&mut file, &mut io::stdout().lock())?;
            Report {
                passthrough: true,
                ..Default::default()
            }
        }
        _ => return external(argv, cli, "fallback"),
    };
    report.route = Some(op);
    Ok(report)
}
