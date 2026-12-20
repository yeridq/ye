use super::*;
use crate::route;
use std::{collections::HashMap, path::Path};

#[cfg(windows)]
mod parallel;

#[cfg(windows)]
pub(super) fn launcher(
    session: &Session,
    command: &Command,
) -> Option<io::Result<(i32, Capture, Capture)>> {
    let child = parallel::launcher(command)?;
    let _active = child.register(session);
    let read = |pipe| drain(pipe, None::<io::Sink>, true);
    Some(child.read_with(read, read))
}

fn drain_to(mut pipe: impl Read, mut output: impl Write) -> io::Result<()> {
    let result = io::copy(&mut pipe, &mut output).and_then(|_| output.flush());
    if result.is_err() {
        let _ = io::copy(&mut pipe, &mut io::sink());
    }
    result
}

fn forward(
    child: &mut dyn ChildWrapper,
    session: &Session,
    input: &[u8],
    dest: &mut (dyn Write + Send),
    errors: &mut (dyn Write + Send),
) -> Result<i32> {
    let stdout = child.stdout().take().context("missing stdout pipe")?;
    let stderr = child.stderr().take().context("missing stderr pipe")?;
    let status = thread::scope(|scope| -> Result<_> {
        let feed = child
            .stdin()
            .take()
            .map(|mut pipe| scope.spawn(move || pipe.write_all(input)));
        let err = scope.spawn(move || drain_to(stderr, errors));
        #[cfg(windows)]
        let out = drain_to(stdout, dest);
        #[cfg(not(windows))]
        let out = scope.spawn(move || drain_to(stdout, dest));
        #[cfg(windows)]
        let status = child.inner_mut().wait()?;
        #[cfg(not(windows))]
        let status = loop {
            if session.cancelled.load(Ordering::Acquire) {
                let _ = child.kill();
                break child.wait()?;
            }
            if let Some(status) = child.try_wait()? {
                break status;
            }
            thread::sleep(Duration::from_millis(1));
        };
        #[cfg(windows)]
        out?;
        #[cfg(not(windows))]
        out.join().unwrap()?;
        err.join().unwrap()?;
        if let Some(feed) = feed
            && let Err(error) = feed.join().unwrap()
            && error.kind() != io::ErrorKind::BrokenPipe
        {
            return Err(error.into());
        }
        Ok(status)
    })?;
    Ok(if session.cancelled.load(Ordering::Acquire) {
        130
    } else {
        route::exit_code(status)
    })
}

#[derive(Clone, Copy)]
struct Group {
    jobs: u8,
    #[cfg(windows)]
    optimized: bool,
}

impl Group {
    fn new(jobs: Option<u8>, independent: bool) -> Self {
        let optimized = crate::optimized::enabled();
        Self {
            jobs: jobs.unwrap_or(if independent && optimized { 4 } else { 1 }),
            #[cfg(windows)]
            optimized,
        }
    }
}

fn plan(file: &Path, frame: Option<&[u8]>, jobs: Option<u8>) -> Result<(Vec<Command>, Group)> {
    let reader: Box<dyn Read + '_> = if file == Path::new("-") {
        match frame {
            Some(bytes) => Box::new(bytes),
            None => Box::new(io::stdin().lock()),
        }
    } else {
        ensure!(
            frame.is_none_or(<[u8]>::is_empty),
            "batch file does not accept stdin"
        );
        Box::new(fs::File::open(file).with_context(|| file.display().to_string())?)
    };
    const LIMIT: usize = 1024 * 1024;
    let mut input = Vec::new();
    reader.take(LIMIT as u64 + 1).read_to_end(&mut input)?;
    ensure!(input.len() <= LIMIT, "native batch exceeds 1 MiB");
    #[derive(serde::Deserialize)]
    #[serde(untagged, deny_unknown_fields)]
    enum Plan {
        Ordered(Vec<Vec<String>>),
        Parallel { independent: Vec<Vec<String>> },
    }
    let (steps, jobs) =
        match serde_json::from_slice(input.strip_prefix(&[239, 187, 191]).unwrap_or(&input))
            .context("expected a JSON array of program arguments or an independent group")?
        {
            Plan::Ordered(steps) => (steps, Group::new(jobs, false)),
            Plan::Parallel { independent } => (independent, Group::new(jobs, true)),
        };
    ensure!(!steps.is_empty(), "empty native batch");
    let mut programs = HashMap::new();
    let mut commands = Vec::new();
    for (i, args) in steps.into_iter().enumerate() {
        let step = i + 1;
        ensure!(
            args.first().is_some_and(|arg| !arg.is_empty())
                && !args.iter().any(|s| s.contains('\0')),
            "invalid command in step {step}"
        );
        let mut args = args.into_iter();
        let name = args.next().unwrap();
        let program = match programs.entry(name) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let path = route::original_program(entry.key().as_ref())
                    .with_context(|| format!("step {step}"))?
                    .with_context(|| format!("step {step}: {} not found on PATH", entry.key()))?;
                entry.insert(path)
            }
        };
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        commands.push(command);
    }
    Ok((commands, jobs))
}

enum Child {
    Managed(Box<dyn ChildWrapper>),
    #[cfg(windows)]
    Parallel(parallel::Process),
}

impl Child {
    #[cfg(windows)]
    fn register<'a>(&mut self, session: &'a Session) -> Result<ActiveJob<'a>> {
        match self {
            Self::Managed(child) => session.register(child.as_mut()),
            Self::Parallel(child) => Ok(child.register(session)),
        }
    }

    fn copy(
        self,
        session: &Session,
        input: &[u8],
        out: &mut (dyn Write + Send),
        err: &mut (dyn Write + Send),
    ) -> Result<i32> {
        match self {
            Self::Managed(mut child) => {
                let result = forward(child.as_mut(), session, input, out, err);
                if result.is_err() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                result
            }
            #[cfg(windows)]
            Self::Parallel(child) => Ok(child.forward(out, err)?),
        }
    }
}

fn launch(command: Command) -> io::Result<Child> {
    let mut wrap = CommandWrap::from(command);
    #[cfg(windows)]
    wrap.wrap(JobObject);
    #[cfg(unix)]
    wrap.wrap(ProcessGroup::leader());
    wrap.spawn().map(Child::Managed)
}

fn together<T: Send>(
    mut commands: Vec<(usize, Command)>,
    run: impl Fn(Command) -> T + Sync,
) -> Vec<(usize, T)> {
    if commands.len() == 1 {
        let (index, cmd) = commands.pop().unwrap();
        return vec![(index + 1, run(cmd))];
    }
    thread::scope(|scope| {
        let mut pending = commands.into_iter();
        let (first, command) = pending.next().unwrap();
        let mut handles = Vec::new();
        let run = &run;
        for (index, command) in pending {
            handles.push((index + 1, scope.spawn(move || run(command))));
        }
        let mut group = vec![(first + 1, run(command))];
        group.extend(
            handles
                .into_iter()
                .map(|(step, handle)| (step, handle.join().unwrap())),
        );
        group
    })
}

fn launch_group(
    steps: &mut impl Iterator<Item = (usize, Command)>,
    group: Group,
) -> Vec<(usize, io::Result<Child>)> {
    let commands = steps.take(usize::from(group.jobs)).collect::<Vec<_>>();
    #[cfg(windows)]
    if group.optimized && commands.iter().all(|(_, cmd)| parallel::eligible(cmd)) {
        return together(commands, |command| {
            let process = parallel::start(&command);
            (command, process)
        })
        .into_iter()
        .map(|(step, (cmd, child))| {
            let value = match child {
                Some(process) => Ok(Child::Parallel(process)),
                None => launch(cmd),
            };
            (step, value)
        })
        .collect();
    }
    together(commands, launch)
}

pub(crate) fn native_batch(file: &Path, jobs: Option<u8>, cli: &Cli) -> Result<Report> {
    ensure!(
        !cli.inside_task
            && !crate::tools::in_session()
            && !cli.explicit_budget
            && !cli.json
            && !cli.detail
            && !cli.store,
        "native batches need plain, standalone output"
    );
    let (commands, jobs) = plan(file, None, jobs)?;
    let (code, cancelled) = execute(commands, jobs, &[], &mut io::stdout(), &mut io::stderr())?;
    Ok(Report {
        code,
        passthrough: true,
        cancelled,
        route: Some("native"),
        ..Default::default()
    })
}

#[derive(Default)]
struct Buffer {
    bytes: Vec<u8>,
    truncated: bool,
}

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let consumed = bytes.len().min(STREAM_LIMIT - self.bytes.len());
        self.bytes.extend_from_slice(&bytes[..consumed]);
        self.truncated |= consumed != bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) struct NativeResponse {
    pub code: i32,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    pub truncated: bool,
}

pub(crate) fn native_request(
    argv: &[std::ffi::OsString],
    batch: Option<&Path>,
    jobs: Option<u8>,
    input: &[u8],
) -> Result<NativeResponse> {
    let (commands, jobs, stdin) = if let Some(file) = batch {
        let (commands, jobs) = plan(file, Some(input), jobs)?;
        (commands, jobs, &[][..])
    } else {
        let (program, args) = argv.split_first().context("expected a program after --")?;
        let Some(path) = route::original_program(program)? else {
            return Ok(NativeResponse {
                code: 127,
                out: Vec::new(),
                err: format!(
                    "{} not found on PATH, check ye route --audit\n",
                    program.to_string_lossy()
                )
                .into_bytes(),
                truncated: false,
            });
        };
        let mut command = Command::new(path);
        command
            .args(args)
            .stdin(if input.is_empty() {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let group = Group {
            jobs: 1,
            #[cfg(windows)]
            optimized: input.is_empty()
                && parallel::eligible(&command)
                && crate::optimized::enabled(),
        };
        (vec![command], group, input)
    };
    let (mut out, mut err) = (Buffer::default(), Buffer::default());
    let (code, _) = execute(commands, jobs, stdin, &mut out, &mut err)?;
    Ok(NativeResponse {
        code,
        out: out.bytes,
        err: err.bytes,
        truncated: out.truncated || err.truncated,
    })
}

fn execute(
    commands: Vec<Command>,
    jobs: Group,
    input: &[u8],
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> Result<(i32, bool)> {
    let mut steps = commands.into_iter().enumerate().peekable();
    let session = Session::new()?;
    let mut code = 0;
    while steps.peek().is_some() && !session.cancelled.load(Ordering::Acquire) {
        let mut group = launch_group(&mut steps, jobs);
        #[cfg(windows)]
        let _active = group
            .iter_mut()
            .filter_map(|(_, child)| child.as_mut().ok())
            .map(|child| child.register(&session))
            .collect::<Result<Vec<_>>>()?;
        let mut failure = None;
        for (step, child) in group.drain(..) {
            let status = match child {
                Ok(child) => match child.copy(&session, input, out, err) {
                    Ok(code) => code,
                    Err(error) => {
                        failure.get_or_insert(error.context(format!("step {step}")));
                        continue;
                    }
                },
                Err(error) => {
                    writeln!(err, "step {step}: {error}")?;
                    if error.kind() == io::ErrorKind::NotFound {
                        127
                    } else {
                        126
                    }
                }
            };
            if code == 0 {
                code = status;
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
    }
    let cancelled = session.cancelled.load(Ordering::Acquire);
    if cancelled {
        writeln!(err, "cancelled")?;
    }
    Ok((if cancelled { 130 } else { code }, cancelled))
}
