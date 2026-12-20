use super::{ActiveJob, Session, drain_to};
use std::{
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    process::Command,
    sync::Arc,
    thread,
};
use windows::Win32::{
    Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0},
    System::{
        JobObjects::{CreateJobObjectW, TerminateJobObject},
        Threading::*,
    },
};
use windows::core::{PCWSTR, PWSTR};

struct Attributes(Vec<usize>);

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(LPPROC_THREAD_ATTRIBUTE_LIST(self.0.as_mut_ptr().cast()))
        }
    }
}

pub(super) struct Process {
    id: u32,
    handle: OwnedHandle,
    job: Arc<OwnedHandle>,
    out: io::PipeReader,
    err: io::PipeReader,
}

pub(super) fn eligible(cmd: &Command) -> bool {
    let program = Path::new(cmd.get_program());
    program.is_absolute()
        && program
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        && !program.as_os_str().as_encoded_bytes().contains(&b'"')
        && simple(cmd)
}

fn simple(cmd: &Command) -> bool {
    cmd.get_envs().len() == 0
        && cmd.get_current_dir().is_none()
        && cmd.get_args().all(|arg| {
            !arg.is_empty()
                && arg
                    .as_encoded_bytes()
                    .iter()
                    .all(|b| !b.is_ascii_whitespace() && *b != b'"' && *b != 0)
        })
}

pub(super) fn start(cmd: &Command) -> Option<Process> {
    start_at(cmd, Path::new(cmd.get_program()))
}

pub(super) fn launcher(cmd: &Command) -> Option<Process> {
    if !simple(cmd) || !crate::optimized::enabled() {
        return None;
    }
    let path = crate::route::lookup::launcher(cmd.get_program())?;
    start_at(cmd, &path)
}

fn start_at(cmd: &Command, path: &Path) -> Option<Process> {
    let program: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut line = vec![34u16];
    line.extend(cmd.get_program().encode_wide());
    line.push(34);
    for arg in cmd.get_args() {
        line.push(32);
        line.extend(arg.encode_wide());
    }
    line.push(0);
    let input = File::open("NUL").ok()?;
    let (out, stdout) = io::pipe().ok()?;
    let (err, stderr) = io::pipe().ok()?;
    let streams = [
        HANDLE(input.as_raw_handle()),
        HANDLE(stdout.as_raw_handle()),
        HANDLE(stderr.as_raw_handle()),
    ];
    let handle = unsafe { CreateJobObjectW(None, None) }.ok()?;
    let job = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    let jobs = [handle];
    let mut bytes = 0;
    let _ = unsafe { InitializeProcThreadAttributeList(None, 2, None, &mut bytes) };
    if bytes == 0 {
        return None;
    }
    let mut list = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let attrs = LPPROC_THREAD_ATTRIBUTE_LIST(list.as_mut_ptr().cast());
    unsafe { InitializeProcThreadAttributeList(Some(attrs), 2, None, &mut bytes) }.ok()?;
    let _list = Attributes(list);
    for handle in streams {
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }.ok()?;
    }
    for (key, handles) in [
        (PROC_THREAD_ATTRIBUTE_HANDLE_LIST, streams.as_slice()),
        (PROC_THREAD_ATTRIBUTE_JOB_LIST, jobs.as_slice()),
    ] {
        unsafe {
            UpdateProcThreadAttribute(
                attrs,
                0,
                key as usize,
                Some(handles.as_ptr().cast()),
                std::mem::size_of_val(handles),
                None,
                None,
            )
        }
        .ok()?;
    }
    let info = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: streams[0],
            hStdOutput: streams[1],
            hStdError: streams[2],
            ..Default::default()
        },
        lpAttributeList: attrs,
    };
    let mut child = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR(program.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            None,
            None,
            &info.StartupInfo,
            &mut child,
        )
    }
    .ok()?;
    drop(unsafe { OwnedHandle::from_raw_handle(child.hThread.0) });
    Some(Process {
        id: child.dwProcessId,
        handle: unsafe { OwnedHandle::from_raw_handle(child.hProcess.0) },
        job: Arc::new(job),
        out,
        err,
    })
}

impl Process {
    pub(super) fn register<'a>(&self, session: &'a Session) -> ActiveJob<'a> {
        let job = self.job.clone();
        session.attach(self.id, move || {
            let _ = unsafe { TerminateJobObject(HANDLE(job.as_raw_handle()), 130) };
        })
    }

    pub(super) fn forward(
        self,
        out: &mut (dyn io::Write + Send),
        err: &mut (dyn io::Write + Send),
    ) -> io::Result<i32> {
        let (code, output, errors) = self.read_with(|p| drain_to(p, out), |p| drain_to(p, err))?;
        output?;
        errors?;
        Ok(code)
    }

    pub(super) fn read_with<T, U: Send>(
        self,
        stdout: impl FnOnce(io::PipeReader) -> T,
        stderr: impl FnOnce(io::PipeReader) -> U + Send,
    ) -> io::Result<(i32, T, U)> {
        thread::scope(|scope| {
            let errors = scope.spawn(move || stderr(self.err));
            let output = stdout(self.out);
            let errors = errors.join().unwrap();
            let mut code = 0;
            let handle = HANDLE(self.handle.as_raw_handle());
            if unsafe { WaitForSingleObject(handle, INFINITE) } != WAIT_OBJECT_0 {
                return Err(io::Error::last_os_error());
            }
            unsafe { GetExitCodeProcess(handle, &mut code) }.map_err(io::Error::other)?;
            Ok((code as i32, output, errors))
        })
    }
}

#[test]
fn fast_children_match_native_streams_and_reject_ambiguous_arguments() {
    let shell = std::env::var_os("ComSpec").unwrap();
    for args in [
        vec!["/d", "/c", "echo", "first"],
        vec!["/d", "/c", "echo", "second", "1>&2"],
        vec!["/d", "/c", "exit", "/b", "13"],
    ] {
        let mut cmd = Command::new(&shell);
        cmd.args(args);
        assert!(eligible(&cmd));
        let expected = cmd.output().unwrap();
        let child = start(&cmd).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(
            child.forward(&mut out, &mut err).unwrap(),
            expected.status.code().unwrap()
        );
        assert_eq!(out, expected.stdout);
        assert_eq!(err, expected.stderr);
    }
    for ambiguous in ["", "a b", "\"", "a\tb", "test\nvalue"] {
        assert!(!eligible(Command::new(&shell).arg(ambiguous)));
    }
    assert!(!eligible(Command::new(&shell).env("DUMMY", "1")));
    assert!(!eligible(&Command::new("run.cmd")));
}
