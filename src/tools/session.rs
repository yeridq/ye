use super::{Cli, Output, Report, nested, powershell, shell};
use crate::replies::{Replies, Slot};
use crate::{analysis::Analyze, cli::Action, creation::Creation, ops::Ops};
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use clap::Parser;
use serde::{Deserialize, Serialize};
pub(crate) mod version;
use std::{
    cell::RefCell,
    io::{self, BufRead, Read, Write},
};

thread_local! {
    static INPUT: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

struct Session;

impl Drop for Session {
    fn drop(&mut self) {
        INPUT.set(None);
        shell::end_session();
        #[cfg(windows)]
        super::system::end_session();
    }
}

pub(super) fn input() -> Option<Vec<u8>> {
    INPUT.with_borrow_mut(|data| data.as_mut().map(std::mem::take))
}

pub(crate) fn active() -> bool {
    INPUT.with_borrow(Option::is_some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    args: Vec<String>,
    stdin: Option<String>,
    stdin_base64: Option<String>,
    #[serde(default)]
    raw: bool,
    reuse_version: Option<bool>,
    slot: Option<Slot>,
}

#[derive(Serialize)]
struct Response {
    code: i32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    truncated: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    out: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    err: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    out_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    err_base64: Option<String>,
}

fn encode(bytes: Vec<u8>) -> (String, Option<String>) {
    match String::from_utf8(bytes) {
        Ok(text) => (text, None),
        Err(err) => (String::new(), Some(STANDARD.encode(err.as_bytes()))),
    }
}

fn local(
    args: &[String],
    version: &mut version::Cache,
    reuse: Option<bool>,
) -> Result<(Output, bool)> {
    use std::path::Path;
    let mut cli = match Cli::common_command(args.iter().skip(1).map(Into::into)) {
        Some(cli) => cli,
        None => Cli::try_parse_from(args)?,
    };
    ensure!(
        cli.cwd.is_none()
            && (!cli.raw || matches!(cli.action, Action::Watch(_)))
            && !cli.store
            && !cli.json,
        "use the session directory and JSON framing without replay"
    );
    cli.no_store = true;
    cli.explicit_budget = args.iter().take_while(|a| *a != "--").any(|a| {
        a == "--budget"
            || a.starts_with("--budget=")
            || a == "-b"
            || a.strip_prefix("-b")
                .is_some_and(|n| n.parse::<u32>().is_ok())
    });
    if let Action::Native { argv, batch, jobs } = &cli.action {
        ensure!(
            !cli.detail && !cli.explicit_budget,
            "native programs return unformatted streams"
        );
        let response = crate::runner::native_request(
            argv,
            batch.as_deref(),
            *jobs,
            &input().unwrap_or_default(),
        )?;
        return Ok((
            Output {
                code: response.code,
                out: response.out,
                err: response.err,
            },
            response.truncated,
        ));
    }
    let supported = match &cli.action {
        Action::Query(_)
        | Action::Slice { .. }
        | Action::Batch { file: Some(_) }
        | Action::Run(_)
        | Action::Test(_)
        | Action::Verify(_)
        | Action::Creation(Creation::Build { .. })
        | Action::Review { .. }
        | Action::Affected { .. }
        | Action::Brief { .. }
        | Action::Watch(_)
        | Action::Tools { .. }
        | Action::Gh { repo: Some(_), .. }
        | Action::Analyze(Analyze::Ast { .. } | Analyze::Scc { .. } | Analyze::Typos { .. })
        | Action::Ops(Ops::Py(_) | Ops::Uv(_) | Ops::Cargo(_) | Ops::Fmt(_)) => true,
        Action::Analyze(Analyze::Jdiff { before, after }) => {
            before != Path::new("-") && after != Path::new("-")
        }
        Action::Analyze(Analyze::Yq { file, .. }) | Action::Jq { file, .. } => {
            file != Path::new("-")
        }
        Action::Doctor { only: true, .. } => true,
        Action::Check(opts) => !opts.watch,
        Action::Shortcut(argv) | Action::Auto { argv } => {
            argv.first().is_some_and(|name| name == "rg")
        }
        Action::Logs(opts) => opts.last || opts.input != "-",
        Action::Compact { input } | Action::Errors { input, .. } => input != "-",
        Action::Filter(opts) => opts.file != Path::new("-"),
        _ => false,
    };
    ensure!(supported, "use a standalone invocation for this command");
    let mut report = match reuse {
        Some(true) => version.query(&cli)?,
        Some(false) if args == ["ye", "uv", "--version"] => crate::ops::forward(
            std::ffi::OsStr::new("uv"),
            &["--version".into()],
            "uv",
            &cli,
        )?,
        _ => crate::execute(&cli)?,
    };
    let mut rendered = report.render(&cli)?;
    if !report.passthrough {
        rendered.push('\n');
    }
    let mut output = Output {
        code: report.code,
        out: rendered.into_bytes(),
        err: Vec::new(),
    };
    if report.to_stderr(&cli) {
        std::mem::swap(&mut output.out, &mut output.err);
    }
    Ok((output, report.truncated))
}

fn bound(bytes: &mut Vec<u8>, budget: usize) -> bool {
    if bytes.len() <= budget || bytes.contains(&0) || std::str::from_utf8(bytes).is_err() {
        return false;
    }
    let mut text = String::from_utf8(std::mem::take(bytes)).unwrap();
    let reduced = crate::compact::reduce(
        &mut text,
        budget,
        "\n… truncated · set raw=true for full tool output",
        false,
    );
    *bytes = text.into_bytes();
    reduced
}

fn answer(request: Request, cli: &Cli, version: &mut version::Cache) -> Result<(Output, bool)> {
    crate::runner::Session::begin_request();
    ensure!(
        !request.raw || request.slot.is_none(),
        "raw requires a full reply without a slot"
    );
    ensure!(
        request.reuse_version != Some(true) || request.args == ["ye", "uv", "--version"],
        "reuse_version requires exactly ye uv --version"
    );
    let bytes = match (request.stdin, request.stdin_base64) {
        (Some(_), Some(_)) => bail!("provide only one stdin field"),
        (None, Some(encoded)) => STANDARD.decode(encoded)?,
        (text, None) => text.unwrap_or_default().into_bytes(),
    };
    if request.args.first().is_some_and(|s| s == "ye") {
        ensure!(
            (bytes.is_empty() || request.args.get(1).is_some_and(|v| v == "native"))
                && !request.raw,
            "use file operands and standard formatting for Ye commands in a tool session"
        );
    }
    INPUT.set(Some(bytes));
    let output = match request.args.as_slice() {
        [engine, name, script] if engine == "shell" && name == "bash" => shell::script(script, &[]),
        [engine, name, script] if engine == "shell" && name == "powershell" => {
            powershell::pipeline(script)
        }
        [prefix, args @ ..] if prefix == "tool" => nested(args),
        [prefix, ..] if prefix == "ye" => {
            let answer = local(&request.args, version, request.reuse_version);
            INPUT.set(None);
            return answer;
        }
        args => nested(args),
    };
    INPUT.set(None);
    let mut output = output?;
    let mut truncated = false;
    if !request.raw {
        let budget = cli.output_limit(output.code != 0);
        let err = output.err.len().min(budget / 2);
        truncated |= bound(&mut output.out, budget - err);
        truncated |= bound(&mut output.err, budget - output.out.len().min(budget / 2));
    }
    Ok((output, truncated))
}

pub(super) fn serve(cli: &Cli) -> Result<Report> {
    ensure!(
        !cli.inside_task && !cli.raw && !cli.store && !cli.detail && !cli.explicit_budget,
        "tool --session uses JSON lines without formatting or replay"
    );
    let initial = std::env::current_dir()?;
    let _session = Session;
    let mut reader = io::stdin().lock();
    let mut writer = io::BufWriter::new(io::stdout().lock());
    let mut line = Vec::new();
    let mut version = version::Cache::default();
    let mut replies = Replies::default();
    const LIMIT: usize = 1024 * 1024;
    loop {
        line.clear();
        if reader
            .by_ref()
            .take(LIMIT as u64 + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        let mut slot = None;
        let (response, truncated) = if line.len() > LIMIT {
            if !line.ends_with(b"\n") {
                reader.skip_until(b'\n')?;
            }
            (Output::fail(2, "request exceeds 1 MiB"), false)
        } else {
            serde_json::from_slice(&line)
                .map_err(Into::into)
                .and_then(|request: Request| {
                    slot = request.slot;
                    answer(request, cli, &mut version)
                })
                .unwrap_or_else(|e| (Output::fail(2, format!("{e:#}")), false))
        };
        if std::env::current_dir()? != initial {
            std::env::set_current_dir(&initial)?;
        }
        let (out, out_base64) = encode(response.out);
        let (err, err_base64) = encode(response.err);
        let response = Response {
            code: response.code,
            truncated,
            out,
            err,
            out_base64,
            err_base64,
        };
        if response.code != 0
            || response.truncated
            || !response.err.is_empty()
            || response.err_base64.is_some()
            || response.out_base64.is_some()
            || response.out.len() > LIMIT
            || (slot.is_some() && response.out.contains('\0'))
        {
            replies.clear();
            slot = None;
        }
        if let Some(slot) = slot
            && replies.unchanged(slot, &line, response.out.as_bytes())
        {
            writer.write_all(b"null")?;
        } else {
            serde_json::to_writer(&mut writer, &response)?;
        }
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    Ok(Report {
        passthrough: true,
        ..Default::default()
    })
}
