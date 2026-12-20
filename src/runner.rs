use crate::{
    Report,
    cli::{Action, Cli, Run},
    diagnostics,
    storage::{self, Log, STREAM_LIMIT},
};
use anyhow::{Context, Result, ensure};
use process_wrap::std::*;
mod native;
pub(crate) use native::{native_batch, native_request};
use std::{
    fs,
    io::{self, Read, Write},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) struct Capture {
    pub buf: Vec<u8>,
    size: u64,
    pub failed: bool,
}
pub(crate) fn drain(mut reader: impl Read, mut echo: Option<impl Write>, retain: bool) -> Capture {
    let mut c = Capture {
        buf: Vec::new(),
        size: 0,
        failed: false,
    };
    let mut chunk = [0; 32 * 1024];
    loop {
        let n = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                c.failed = true;
                break;
            }
        };
        if let Some(w) = &mut echo
            && w.write_all(&chunk[..n]).is_err()
        {
            echo = None
        }
        c.size += n as u64;
        if !retain {
            continue;
        }
        let keep = n.min(STREAM_LIMIT - c.buf.len());
        c.buf.extend_from_slice(&chunk[..keep]);
        if keep < n {
            c.failed = true;
        }
    }
    if let Some(w) = &mut echo {
        let _ = w.flush();
    }
    c
}
#[derive(Default)]
pub(crate) struct CaptureInfo {
    pub incomplete: bool,
    pub save_failed: bool,
    pub state: &'static str,
}

fn combined(mut log: Log) -> Vec<u8> {
    if log.out.is_empty() {
        return log.err;
    }
    if !log.err.is_empty() {
        if !log.out.ends_with(b"\n") {
            log.out.push(b'\n');
        }
        log.out.extend_from_slice(&log.err);
    }
    log.out
}

pub(crate) fn heading(log: &Log, id: Option<&str>, compact: bool) -> String {
    let mut text = if compact && matches!(log.state.as_str(), "ok" | "failed") {
        format!("exit {} {}ms", log.code, log.elapsed)
    } else {
        format!("{} · exit {} · {} ms", log.state, log.code, log.elapsed)
    };
    if log.incomplete {
        text += " · INCOMPLETE CAPTURE";
    }
    if let Some(id) = id {
        text += &format!(" ye errors {id}")
    }
    text
}
pub fn run(args: &Run, cli: &Cli) -> Result<Report> {
    let kind = if matches!(cli.action, Action::Test(_)) {
        "test"
    } else {
        "run"
    };
    capture(Session::new()?.as_ref(), args, cli, kind)
}

// One control handler for the entire invocation, including multi-step verification.
#[derive(Default)]
pub struct Session {
    cancelled: AtomicBool,
    #[cfg(windows)]
    jobs: std::sync::Mutex<std::collections::BTreeMap<u32, Box<dyn Fn() + Send + Sync>>>,
}

static HANDLER: std::sync::OnceLock<Arc<Session>> = std::sync::OnceLock::new();

#[cfg(windows)]
struct ActiveJob<'a>(&'a Session, u32);

#[cfg(windows)]
impl Drop for ActiveJob<'_> {
    fn drop(&mut self) {
        self.0.jobs.lock().unwrap().remove(&self.1);
    }
}

impl Session {
    #[cfg(windows)]
    fn register(&self, child: &mut dyn ChildWrapper) -> Result<ActiveJob<'_>> {
        let pid = child.inner_mut().id();
        let wrapped = (child as &dyn std::any::Any)
            .downcast_ref::<JobObjectChild>()
            .context("missing Windows job")?;
        let job = wrapped.job_handle().clone();
        Ok(self.attach(pid, move || {
            let _ = job.terminate(130);
        }))
    }

    #[cfg(windows)]
    fn attach(&self, pid: u32, stop: impl Fn() + Send + Sync + 'static) -> ActiveJob<'_> {
        let mut jobs = self.jobs.lock().unwrap();
        if self.cancelled.load(Ordering::Acquire) {
            stop();
        }
        jobs.insert(pid, Box::new(stop));
        ActiveJob(self, pid)
    }

    pub(crate) fn begin_request() {
        if let Some(session) = HANDLER.get() {
            #[cfg(windows)]
            let _jobs = session.jobs.lock().unwrap();
            session.cancelled.store(false, Ordering::Release);
        }
    }

    pub fn new() -> Result<Arc<Self>> {
        if let Some(session) = HANDLER.get() {
            return Ok(Arc::clone(session));
        }
        let session = Arc::new(Self::default());
        let target = session.clone();
        ctrlc::set_handler(move || {
            #[cfg(windows)]
            let jobs = target.jobs.lock().unwrap();
            target.cancelled.store(true, Ordering::Release);
            #[cfg(windows)]
            for stop in jobs.values() {
                stop();
            }
        })?;
        let _ = HANDLER.set(Arc::clone(&session));
        Ok(session)
    }
}

pub fn capture(session: &Session, args: &Run, cli: &Cli, kind: &str) -> Result<Report> {
    let argv = if let Some(file) = &args.argv_file {
        let bytes = fs::read(file).with_context(|| file.display().to_string())?;
        let a: Vec<String> =
            serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))?;
        ensure!(
            a.first().is_some_and(|s| !s.is_empty()),
            "expected JSON program and arguments"
        );
        a.into_iter().map(Into::into).collect()
    } else {
        args.argv.clone()
    };
    let mut command = if matches!(
        cli.action,
        Action::Ops(crate::ops::Ops::Cargo(_) | crate::ops::Ops::Fmt(_))
    ) {
        crate::ops::compiler_command(&argv).unwrap_or_else(|| Command::new(&argv[0]))
    } else {
        Command::new(&argv[0])
    };
    command.args(&argv[1..]);
    let remembered = if args.remember {
        ensure!(!cli.no_store, "--remember requires storage");
        let record = storage::Remembered {
            argv: argv
                .into_iter()
                .map(|a| {
                    a.into_string()
                        .map_err(|_| anyhow::anyhow!("--remember requires Unicode arguments"))
                })
                .collect::<Result<_>>()?,
            cwd: std::env::current_dir()?,
            timeout: args.timeout,
        };
        ensure!(
            serde_json::to_vec(&record)?.len() <= 3500,
            "command too long for --remember"
        );
        Some(record)
    } else {
        None
    };
    capture_command(session, command, args.timeout, cli, kind, remembered)
}

pub fn rerun(id: &str, cli: &Cli) -> Result<Report> {
    let log = storage::open(id)?.log;
    ensure!(log.code == 0, "rerun requires a successful command");
    let record = log.command.context("command was not remembered")?;
    ensure!(!record.argv.is_empty(), "invalid empty command");
    ensure!(
        std::env::current_dir()?.canonicalize()? == record.cwd.canonicalize()?,
        "rerun from {}",
        record.cwd.display()
    );
    let mut command = Command::new(&record.argv[0]);
    command.args(&record.argv[1..]);
    capture_command(
        Session::new()?.as_ref(),
        command,
        record.timeout,
        cli,
        &log.kind,
        None,
    )
}

fn capture_command(
    session: &Session,
    mut command: Command,
    timeout: Option<u64>,
    cli: &Cli,
    kind: &str,
    remembered: Option<storage::Remembered>,
) -> Result<Report> {
    if cli.no_store && std::env::var_os("YE_NO_STORE").as_deref() != Some(std::ffi::OsStr::new("1"))
    {
        command.env("YE_NO_STORE", "1");
    }
    if crate::tools::in_session()
        || matches!(
            &cli.action,
            Action::Verify(crate::cli::Verify {
                jobs: Some(2..),
                ..
            }) | Action::Creation(crate::creation::Creation::Build {
                jobs: Some(2..),
                ..
            })
        )
    {
        command.stdin(Stdio::null());
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let cancel = &session.cancelled;
    if cancel.load(Ordering::Acquire) {
        return Ok(Report {
            code: 130,
            cancelled: true,
            capture: CaptureInfo {
                state: "cancelled",
                ..Default::default()
            },
            ..Report::ok("cancelled")
        });
    }
    let clock = Instant::now();
    let complete = |code, state: &'static str, a: Capture, b: Capture| {
        let log = Log {
            command: remembered,
            kind: kind.to_owned(),
            code,
            elapsed: clock.elapsed().as_millis(),
            state: state.into(),
            incomplete: a.failed || b.failed,
            stderr_len: Some(b.buf.len() as u64),
            out: a.buf,
            err: b.buf,
        };
        finish(log, a.size + b.size, state, cli)
    };
    #[cfg(windows)]
    if timeout.is_none()
        && cli.no_store
        && !cli.raw
        && matches!(kind, "uv" | "py")
        && crate::tools::in_session()
        && let Some(captured) = native::launcher(session, &command)
    {
        let (code, a, b) = captured?;
        if cancel.load(Ordering::Acquire) {
            return complete(130, "cancelled", a, b);
        }
        return complete(code, if code == 0 { "ok" } else { "failed" }, a, b);
    }
    let mut cmd = CommandWrap::from(command);
    #[cfg(windows)]
    cmd.wrap(JobObject);
    #[cfg(unix)]
    cmd.wrap(ProcessGroup::leader());
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            return Ok(Report {
                capture: CaptureInfo {
                    state: "launch failed",
                    ..Default::default()
                },
                code: if e.kind() == io::ErrorKind::NotFound {
                    127
                } else {
                    126
                },
                ..Report::ok(format!(
                    "launch failed · {} · {e}",
                    cmd.command_mut().get_program().to_string_lossy()
                ))
            });
        }
    };
    let stdout = child.stdout().take().unwrap();
    let stderr = child.stderr().take().unwrap();
    let raw = cli.raw;
    let retain = !raw || cli.save_runs();
    #[cfg(windows)]
    let (out_open, pipes) = std::sync::mpsc::channel::<()>();
    #[cfg(windows)]
    let err_open = out_open.clone();
    #[cfg(windows)]
    let _active = session.register(child.as_mut())?;
    let read_out = move || {
        #[cfg(windows)]
        let _open = out_open;
        drain(stdout, raw.then(io::stdout), retain)
    };
    let b = thread::spawn(move || {
        #[cfg(windows)]
        let _open = err_open;
        drain(stderr, raw.then(io::stderr), retain)
    });
    enum Stdout {
        Ready(Capture),
        Reading(thread::JoinHandle<Capture>),
    }
    let captured = if cfg!(windows) && timeout.is_none() {
        Stdout::Ready(read_out())
    } else {
        Stdout::Reading(thread::spawn(read_out))
    };
    let (code, state) = loop {
        let interrupted = cancel.load(Ordering::Acquire);
        if interrupted || timeout.is_some_and(|t| clock.elapsed() >= Duration::from_secs(t)) {
            let _ = child.kill();
            child.wait()?;
            break if interrupted {
                (130, "cancelled")
            } else {
                (124, "timeout")
            };
        }
        #[cfg(windows)]
        let status = {
            let wait = timeout.map_or(Duration::from_secs(1), |seconds| {
                Duration::from_secs(seconds).saturating_sub(clock.elapsed())
            });
            if pipes.recv_timeout(wait.min(Duration::from_secs(1)))
                != Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
            {
                continue;
            }
            if timeout.is_none() {
                Some(child.inner_mut().wait()?)
            } else {
                child.inner_mut().try_wait()?
            }
        };
        #[cfg(unix)]
        let status = child.try_wait()?;
        if let Some(s) = status {
            if cancel.load(Ordering::Acquire) {
                break (130, "cancelled");
            }
            #[cfg(unix)]
            let code = {
                use std::os::unix::process::ExitStatusExt;
                s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
            };
            #[cfg(windows)]
            let code = s.code().unwrap_or(1);
            break (code, if s.success() { "ok" } else { "failed" });
        }
        thread::sleep(Duration::from_millis(4));
    };
    #[cfg(windows)]
    drop(_active);
    let a = match captured {
        Stdout::Ready(data) => data,
        Stdout::Reading(worker) => worker.join().unwrap(),
    };
    let b = b.join().unwrap();
    complete(code, state, a, b)
}

pub(crate) fn finish(log: Log, captured: u64, state: &'static str, cli: &Cli) -> Result<Report> {
    let code = log.code;
    let raw = cli.raw;
    let kind = log.kind.clone();
    let kind = kind.as_str();
    let mut store_error = None;
    let id = if !cli.save_runs() {
        None
    } else {
        storage::save(&log)
            .map_err(|e| store_error = Some(e.to_string()))
            .ok()
    };
    let mut text = String::new();
    let mut truncated = log.incomplete;
    let capture = CaptureInfo {
        state,
        incomplete: log.incomplete,
        save_failed: store_error.is_some(),
    };
    let filter_started = Instant::now();
    if !raw {
        text = heading(&log, id.as_deref(), cli.compact());
        if let Some(e) = store_error {
            text += &format!(" · unable to save: {e}");
        }
        let bytes = combined(log);
        if cli.compact()
            && code == 0
            && matches!(kind, "python" | "py" | "uv" | "ffmpeg")
            && !truncated
            && !capture.save_failed
            && bytes.len() <= cli.output_limit(false)
            && let Ok(body) = std::str::from_utf8(&bytes)
            && !body.contains('\0')
        {
            return Ok(Report {
                code,
                text: body
                    .strip_suffix("\r\n")
                    .or_else(|| body.strip_suffix('\n'))
                    .unwrap_or(body)
                    .to_owned(),
                passthrough: body.is_empty(),
                run: id,
                captured,
                filter_started: Some(filter_started),
                capture,
                ..Default::default()
            });
        }
        let report = if kind == "ye" && bytes.len() <= 8192 {
            diagnostics::Summary {
                text: crate::clean(&bytes),
                partial: false,
            }
        } else if cli.compact()
            && let Some(summary) = crate::ops::summary(kind, code, &bytes)
        {
            summary
        } else if cli.compact() && code == 0 && matches!(kind, "build" | "lint") {
            diagnostics::successful_check(&bytes)
        } else {
            diagnostics::summarize(
                &bytes,
                code != 0,
                matches!(kind, "test" | "check"),
                cli.compact(),
                None,
            )
        };
        truncated |= report.partial;
        if !report.text.is_empty() {
            text.push('\n');
            text += &report.text;
        }
    }
    Ok(Report {
        code,
        text,
        run: id,
        captured,
        filter_started: Some(filter_started),
        passthrough: raw,
        truncated,
        cancelled: state == "cancelled",
        capture,
        ..Default::default()
    })
}
