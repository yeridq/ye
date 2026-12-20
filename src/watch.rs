use crate::{
    Report,
    cli::Cli,
    logs::{self, Cursor, Record},
};
use anyhow::{Context, Result, ensure};
use clap::Args;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

#[derive(Args)]
pub struct Watch {
    #[arg(
        required_unless_present = "pid",
        help = "Log files to follow, returning on the first match, including files created later"
    )]
    pub file: Vec<PathBuf>,
    #[arg(long,conflicts_with_all=["file","until","fail","exists","change","from_end"],help="Wait for a process to exit")]
    pub pid: Vec<u32>,
    #[arg(long,short='e',value_name="REGEX",conflicts_with_all=["exists","change"],help="Return on a matching line instead of automatic job completion")]
    until: Option<String>,
    #[arg(long,value_name="REGEX",conflicts_with_all=["exists","change"],help="Return exit 1 on this match")]
    fail: Option<String>,
    #[arg(long, short = 'F', help = "Treat patterns as literal text")]
    fixed_strings: bool,
    #[arg(long, short = 'i')]
    ignore_case: bool,
    #[arg(long,conflicts_with_all=["change","from_end"],help="Return when the path exists")]
    exists: bool,
    #[arg(
        long,
        conflicts_with = "from_end",
        help = "Return on the next filesystem change"
    )]
    change: bool,
    #[arg(
        long,
        alias = "new",
        help = "Ignore content written before this invocation"
    )]
    from_end: bool,
    #[arg(long,short='t',value_name="SECONDS",value_parser=clap::value_parser!(u32).range(1..),help="Return exit 124 if no match arrives in time")]
    timeout: Option<u32>,
}

pub struct Events {
    watcher: RecommendedWatcher,
    receiver: Receiver<notify::Result<Event>>,
}

impl Events {
    pub fn new() -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let watcher = notify::recommended_watcher(move |result| {
            let _ = tx.send(result);
        })?;
        Ok(Self {
            watcher,
            receiver: rx,
        })
    }

    pub fn add(&mut self, path: &Path, recursive: bool) -> Result<()> {
        self.watcher
            .watch(
                path,
                if recursive {
                    RecursiveMode::Recursive
                } else {
                    RecursiveMode::NonRecursive
                },
            )
            .with_context(|| format!("watch {}", path.display()))?;
        Ok(())
    }

    pub fn wait(
        &self,
        deadline: Option<Instant>,
        interesting: impl Fn(&Event) -> bool,
    ) -> Result<Option<Event>> {
        loop {
            let event = match deadline {
                None => self.receiver.recv().context("watcher disconnected")??,
                Some(deadline) => {
                    let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                        return Ok(None);
                    };
                    match self.receiver.recv_timeout(left) {
                        Ok(event) => event?,
                        Err(RecvTimeoutError::Timeout) => return Ok(None),
                        Err(e) => return Err(e.into()),
                    }
                }
            };
            if !matches!(event.kind, EventKind::Access(_))
                && (event.need_rescan() || interesting(&event))
            {
                return Ok(Some(event));
            }
        }
    }
}

fn timed_out() -> Report {
    Report {
        code: 124,
        ..Report::ok("timeout · no matching event")
    }
}

#[cfg(windows)]
fn processes(pids: &[u32], timeout: Option<Duration>) -> Result<Report> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{
            GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, WaitForMultipleObjects,
        },
    };
    let ms = timeout
        .map(|t| u32::try_from(t.as_millis()))
        .transpose()?
        .unwrap_or(INFINITE);
    let mut owned = Vec::with_capacity(pids.len());
    for &pid in pids {
        let handle = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error()).context("open watched process");
        }
        owned.push(unsafe { OwnedHandle::from_raw_handle(handle) });
    }
    let handles: Vec<_> = owned.iter().map(AsRawHandle::as_raw_handle).collect();
    let result = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, ms) };
    if result == WAIT_TIMEOUT {
        return Ok(timed_out());
    }
    let index = result.wrapping_sub(WAIT_OBJECT_0) as usize;
    let Some(&pid) = pids.get(index) else {
        return Err(io::Error::last_os_error().into());
    };
    let mut code = 0;
    if unsafe { GetExitCodeProcess(handles[index], &mut code) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(Report {
        code: code as i32,
        ..Report::ok(format!("pid {pid} exited · code {code}"))
    })
}

#[cfg(target_os = "linux")]
fn processes(pids: &[u32], timeout: Option<Duration>) -> Result<Report> {
    use rustix::{
        event::{PollFd, PollFlags, poll},
        process::{Pid, PidfdFlags, pidfd_open},
    };
    let fds = pids
        .iter()
        .map(|&pid| -> Result<_> {
            Ok(pidfd_open(
                Pid::from_raw(i32::try_from(pid)?).context("invalid pid")?,
                PidfdFlags::empty(),
            )?)
        })
        .collect::<Result<Vec<_>>>()?;
    let mut waits: Vec<_> = fds
        .iter()
        .map(|fd| PollFd::new(fd, PollFlags::IN))
        .collect();
    let ts = timeout.map(rustix::time::Timespec::try_from).transpose()?;
    let count = poll(&mut waits, ts.as_ref())?;
    Ok(if count == 0 {
        timed_out()
    } else {
        let index = waits
            .iter()
            .position(|fd| !fd.revents().is_empty())
            .context("missing process event")?;
        Report::ok(format!("pid {} exited", pids[index]))
    })
}

#[cfg(not(any(windows, target_os = "linux")))]
fn processes(_: &[u32], _: Option<Duration>) -> Result<Report> {
    anyhow::bail!("process notifications require Windows or Linux")
}

pub fn run(opts: &Watch, cli: &Cli) -> Result<Report> {
    let timeout = opts.timeout.map(|s| Duration::from_secs(s.into()));
    if !opts.pid.is_empty() {
        ensure!(
            opts.pid.len() <= 64
                && opts
                    .pid
                    .iter()
                    .all(|&pid| pid != 0 && pid != std::process::id()),
            "invalid pid or too many processes"
        );
        return processes(&opts.pid, timeout);
    }
    let paths = opts
        .file
        .iter()
        .map(std::path::absolute)
        .collect::<io::Result<Vec<_>>>()?;
    ensure!(!paths.is_empty(), "missing file");
    let pattern = |s: &str| logs::pattern(s, opts.ignore_case, opts.fixed_strings);
    let until = opts.until.as_deref().map(pattern).transpose()?;
    let fail = opts.fail.as_deref().map(pattern).transpose()?;
    let subscribe = || -> Result<Events> {
        let mut events = Events::new()?;
        let mut parents = std::collections::HashSet::new();
        for path in &paths {
            let folder = path.parent().context("expected file path")?;
            if parents.insert(folder) {
                events.add(folder, false)?;
            }
        }
        Ok(events)
    };
    let mut events = (opts.change || opts.from_end).then(subscribe).transpose()?;
    let deadline = timeout.map(|t| Instant::now() + t);
    let mut cursors = paths.iter().map(|_| Cursor::default()).collect::<Vec<_>>();
    let mut first = true;
    loop {
        for ((path, cursor), original) in paths.iter().zip(&mut cursors).zip(&opts.file) {
            if opts.exists {
                if path.try_exists()? {
                    return Ok(Report::ok(format!("ready · {}", path.display())));
                }
            } else if !opts.change {
                match File::open(path) {
                    Ok(mut file) => {
                        ensure!(file.metadata()?.is_file(), "expected a regular log file");
                        cursor.resume(path, &mut file)?;
                        if opts.from_end && first {
                            cursor.offset = file.seek(SeekFrom::End(0))?;
                        } else {
                            let mut reader = BufReader::new(&mut file);
                            let mut line = Vec::new();
                            let mut hit = None;
                            loop {
                                line.clear();
                                let n = reader.read_until(b'\n', &mut line)?;
                                if n == 0 {
                                    break;
                                }
                                let text = crate::clean(&line);
                                let body = text.trim_end_matches(['\r', '\n']);
                                let complete = line.ends_with(b"\n");
                                if !complete
                                    && let Some(at) = body.find('{').filter(|&p| p < 128)
                                    && serde_json::from_str::<serde_json::Value>(&body[at..])
                                        .is_err()
                                {
                                    break;
                                }
                                let failed = fail.as_ref().is_some_and(|re| re.is_match(body));
                                if !failed && until.as_ref().is_some_and(|re| !re.is_match(body)) {
                                    if !complete {
                                        break;
                                    }
                                    cursor.offset += n as u64;
                                    cursor.line += 1;
                                    continue;
                                }
                                let record = Record::parse(body, &[]);
                                if record.start && until.is_none() {
                                    hit = None;
                                }
                                let code = if failed {
                                    Some(1)
                                } else if until.is_some() {
                                    Some(record.terminal.unwrap_or(0))
                                } else {
                                    record.terminal
                                };
                                if let Some(code) = code {
                                    let label = if cli.raw || cli.detail {
                                        body.to_owned()
                                    } else {
                                        record.text
                                    };
                                    hit = Some(Report {
                                        code,
                                        ..Report::ok(if cli.raw {
                                            label
                                        } else {
                                            format!("{} · {label}", cursor.line + 1)
                                        })
                                    });
                                    if until.is_some() || fail.is_some() && code != 0 {
                                        break;
                                    }
                                }
                                if !complete {
                                    break;
                                }
                                cursor.offset += n as u64;
                                cursor.line += 1;
                            }
                            if let Some(mut report) = hit {
                                if paths.len() > 1 && !cli.raw {
                                    report.text = format!("{}:{}", original.display(), report.text);
                                }
                                return Ok(report);
                            }
                        }
                        cursor.mark(&mut file)?;
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => *cursor = Cursor::default(),
                    Err(e) => return Err(e.into()),
                }
            }
        }
        first = false;
        let Some(events) = events.as_mut() else {
            events = Some(subscribe()?);
            continue;
        };
        let relevant = |p: &Path| {
            paths.iter().any(|path| {
                path == p || cfg!(windows) && path.as_os_str().eq_ignore_ascii_case(p.as_os_str())
            })
        };
        let Some(changed) =
            events.wait(deadline, |event| event.paths.iter().any(|p| relevant(p)))?
        else {
            return Ok(timed_out());
        };
        if opts.change {
            let path = changed
                .paths
                .iter()
                .find(|p| relevant(p))
                .context("missing change path")?;
            return Ok(Report::ok(format!("changed · {}", path.display())));
        }
    }
}
