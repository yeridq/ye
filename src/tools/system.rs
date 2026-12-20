use super::Output;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    process::{Command, Stdio},
    time::Duration,
};
use sysinfo::{Disks, Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub fn duration(value: &str) -> Result<Duration> {
    let (number, scale) = match value.as_bytes().last() {
        Some(b's') => (&value[..value.len() - 1], 1.0),
        Some(b'm') => (&value[..value.len() - 1], 60.0),
        Some(b'h') => (&value[..value.len() - 1], 3600.0),
        Some(b'd') => (&value[..value.len() - 1], 86400.0),
        _ => (value, 1.0),
    };
    Ok(Duration::try_from_secs_f64(number.parse::<f64>()? * scale)?)
}

fn snapshot(full: bool, ids: Option<&[Pid]>) -> System {
    let mut kind = ProcessRefreshKind::nothing().with_memory().with_cpu();
    if full {
        kind = kind
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always);
    }
    let mut system = System::new();
    system.refresh_processes_specifics(
        ids.map_or(ProcessesToUpdate::All, ProcessesToUpdate::Some),
        false,
        kind,
    );
    system
}

pub fn processes(pid: Option<u32>, name: Option<&str>, full: bool) -> Result<Vec<Value>> {
    let pid = pid.map(Pid::from_u32);
    let system = snapshot(full, pid.as_ref().map(std::slice::from_ref));
    let pattern = name
        .map(|n| {
            globset::GlobBuilder::new(n)
                .case_insensitive(true)
                .build()
                .map(|g| g.compile_matcher())
        })
        .transpose()?;
    let mut values = Vec::new();
    for (id, p) in system.processes() {
        let label = p.name().to_string_lossy();
        let stem = label.strip_suffix(".exe").unwrap_or(&label);
        if pid.is_some_and(|i| *id != i)
            || pattern
                .as_ref()
                .is_some_and(|pat| !pat.is_match(stem) && !pat.is_match(label.as_ref()))
        {
            continue;
        }
        let mut row = json!({"Id":id.as_u32(),"Name":stem,"ProcessName":stem,"ParentId":p.parent().map(|x|x.as_u32()),"WorkingSet64":p.memory(),"CPU":p.accumulated_cpu_time() as f64/1000.});
        if full {
            row["Path"] = json!(p.exe());
            row["CommandLine"] = json!(
                p.cmd()
                    .iter()
                    .map(|s| s.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        values.push(row);
    }
    values.sort_unstable_by_key(|v| v["Id"].as_u64());
    Ok(values)
}

pub fn disks() -> Vec<Value> {
    Disks::new_with_refreshed_list().iter().map(|d|{
        let path=d.mount_point().display().to_string();
        json!({"Name":path.trim_end_matches([':', '\\', '/']),"Root":path,"Free":d.available_space(),"Used":d.total_space().saturating_sub(d.available_space()),"Total":d.total_space()})
    }).collect()
}

pub fn start(
    program: &str,
    args: &[String],
    wait: bool,
    directory: Option<&str>,
    out: Option<&str>,
    err: Option<&str>,
    append: bool,
) -> Result<Value> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    if let Some(path) = directory {
        command.current_dir(path);
    }
    let stream = |file: Option<&str>| -> Result<Stdio> {
        match file {
            Some(path) => Ok(OpenOptions::new()
                .create(true)
                .append(append)
                .write(true)
                .truncate(!append)
                .open(path)?
                .into()),
            None => Ok(Stdio::null()),
        }
    };
    command.stdout(stream(out)?).stderr(stream(err)?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("start {program}"))?;
    let mut row = json!({"Id":child.id(),"Name":program});
    if wait {
        row["ExitCode"] = json!(child.wait()?.code());
    }
    Ok(row)
}

#[cfg(windows)]
enum ProcessLookup {
    Live(std::os::windows::io::OwnedHandle),
    Absent,
    Unknown,
}

#[cfg(windows)]
fn process_handle(pid: u32) -> ProcessLookup {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_INVALID_PARAMETER, GetLastError, WAIT_TIMEOUT},
        System::Threading::{
            GetProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    };
    if pid <= 4 {
        return ProcessLookup::Unknown;
    }
    let handle = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            ProcessLookup::Absent
        } else {
            ProcessLookup::Unknown
        };
    }
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let handle = process.as_raw_handle();
    let actual = unsafe { GetProcessId(handle) };
    if actual == 0 || unsafe { WaitForSingleObject(handle, 0) } != WAIT_TIMEOUT {
        return ProcessLookup::Unknown;
    }
    if actual != pid {
        return ProcessLookup::Absent;
    }
    ProcessLookup::Live(process)
}

#[cfg(windows)]
fn process_fields(pid: u32, columns: &str) -> Option<Vec<Value>> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW};
    let (mut name, mut id) = (false, false);
    for field in columns.split(',').map(str::trim) {
        if field.eq_ignore_ascii_case("Name") && !name {
            name = true;
        } else if field.eq_ignore_ascii_case("ProcessId") && !id {
            id = true;
        } else {
            return None;
        }
    }
    let process = match process_handle(pid) {
        ProcessLookup::Unknown => return None,
        ProcessLookup::Absent => return Some(Vec::new()),
        ProcessLookup::Live(process) => process,
    };
    let mut row = json!({});
    if name {
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        if unsafe {
            QueryFullProcessImageNameW(
                process.as_raw_handle(),
                PROCESS_NAME_WIN32,
                path.as_mut_ptr(),
                &mut length,
            )
        } == 0
        {
            return None;
        }
        let path = String::from_utf16(&path[..length as usize]).ok()?;
        row["Name"] = json!(path.rsplit('\\').next()?);
    }
    if id {
        row["ProcessId"] = json!(pid);
    }
    Some(vec![row])
}

pub fn stop(ids: &[u32], pretend: bool, check: bool) -> Result<Output> {
    ensure!(!ids.is_empty(), "no matching process");
    for id in ids {
        ensure!(
            *id > 1 && *id != std::process::id(),
            "invalid target PID {id}"
        );
    }
    #[cfg(windows)]
    if (pretend || check)
        && ids
            .iter()
            .all(|&id| matches!(process_handle(id), ProcessLookup::Live(_)))
    {
        return Ok(if pretend {
            Output::line(format!("What if: stop {ids:?}"))
        } else {
            Output::default()
        });
    }
    let selection = ids.iter().copied().map(Pid::from_u32).collect::<Vec<_>>();
    let system = snapshot(false, Some(&selection));
    let processes = ids
        .iter()
        .map(|&id| {
            system
                .process(Pid::from_u32(id))
                .with_context(|| format!("no process {id}"))
        })
        .collect::<Result<Vec<_>>>()?;
    if pretend {
        return Ok(Output::line(format!("What if: stop {ids:?}")));
    }
    for process in processes {
        if !check {
            ensure!(process.kill(), "could not stop {}", process.pid());
        }
    }
    Ok(Output::default())
}

#[cfg(windows)]
thread_local! {
    static CONNECTION: std::cell::RefCell<Option<wmi::WMIConnection>> = const { std::cell::RefCell::new(None) };
}

#[cfg(windows)]
pub(super) fn end_session() {
    drop(CONNECTION.take());
}

pub fn cim(class: &str, columns: &str, filter: Option<&str>) -> Result<Vec<Value>> {
    ensure!(
        class
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Win32_"))
            || class
                .get(..4)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("CIM_")),
        "expected Win32_ or CIM_ class"
    );
    ensure!(
        class
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && columns
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_ ,*".contains(&b)),
        "invalid query"
    );
    let mut sql = format!("SELECT {columns} FROM {class}");
    if let Some(filter) = filter {
        sql.push_str(" WHERE ");
        sql.push_str(filter);
    }
    #[cfg(windows)]
    {
        if class.eq_ignore_ascii_case("Win32_Process")
            && let Some((key, value)) = filter.and_then(|s| s.split_once('='))
            && key.trim().eq_ignore_ascii_case("ProcessId")
            && value.trim().bytes().all(|b| b.is_ascii_digit())
            && let Ok(pid) = value.trim().parse::<u32>()
            && let Some(rows) = process_fields(pid, columns)
        {
            return Ok(rows);
        }
        let connection = match CONNECTION.take() {
            Some(connection) => connection,
            None => wmi::WMIConnection::new()?,
        };
        let rows: Vec<std::collections::BTreeMap<String, wmi::Variant>> =
            connection.raw_query(sql)?;
        if super::session::active() {
            CONNECTION.set(Some(connection));
        }
        rows.into_iter()
            .map(|r| Ok(serde_json::to_value(r)?))
            .collect()
    }
    #[cfg(not(windows))]
    bail!("CIM queries need Windows")
}

fn wmic(args: &[String]) -> Result<Output> {
    let args = if args.first().is_some_and(|s| s.eq_ignore_ascii_case("path")) {
        &args[1..]
    } else {
        args
    };
    let (class, rest) = args.split_first().context("expected a WMI class")?;
    let class = match class.to_ascii_lowercase().as_str() {
        "process" => "Win32_Process",
        "cpu" => "Win32_Processor",
        "os" => "Win32_OperatingSystem",
        "service" => "Win32_Service",
        "computersystem" => "Win32_ComputerSystem",
        "bios" => "Win32_BIOS",
        "diskdrive" => "Win32_DiskDrive",
        "logicaldisk" => "Win32_LogicalDisk",
        "memorychip" => "Win32_PhysicalMemory",
        "baseboard" => "Win32_BaseBoard",
        "nic" => "Win32_NetworkAdapter",
        _ => class.as_str(),
    };
    let pos = rest
        .iter()
        .position(|a| a.eq_ignore_ascii_case("get") || a.eq_ignore_ascii_case("list"))
        .unwrap_or(rest.len());
    let filter = if pos > 0 {
        ensure!(
            rest[0].eq_ignore_ascii_case("where") && pos > 1,
            "expected where FILTER get NAME"
        );
        Some(rest[1..pos].join(" "))
    } else {
        None
    };
    let fields = rest
        .get(pos + 1..)
        .unwrap_or_default()
        .iter()
        .take_while(|s| !s.starts_with('/'))
        .flat_map(|s| s.split(|c: char| c == ',' || c.is_ascii_whitespace()))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    let rows = cim(
        class,
        if fields.is_empty() { "*" } else { &fields },
        filter.as_deref(),
    )?;
    let mut lines = Vec::new();
    let csv = rest.iter().any(|s| s.eq_ignore_ascii_case("/format:csv"));
    for row in rows {
        if let Some(obj) = row.as_object() {
            if csv {
                if lines.is_empty() {
                    lines.push(obj.keys().cloned().collect::<Vec<_>>().join(","));
                }
                lines.push(
                    obj.values()
                        .map(|v| {
                            format!("\"{}\"", super::powershell::display(v).replace('"', "\"\""))
                        })
                        .collect::<Vec<_>>()
                        .join(","),
                );
            } else {
                lines.push(
                    obj.iter()
                        .map(|(k, v)| format!("{k}={}", super::powershell::display(v)))
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
        }
    }
    Ok(Output::bytes(
        lines.into_iter().map(|s| s + "\n").collect::<String>(),
    ))
}

pub fn run(name: &str, args: &[String]) -> Result<Output> {
    let mut out = String::new();
    match name {
        "wmic" => return wmic(args),
        "sleep" => {
            ensure!(!args.is_empty(), "sleep needs a duration");
            for arg in args {
                std::thread::sleep(duration(arg)?);
            }
        }
        "nohup" => {
            let (program, args) = args.split_first().context("nohup PROGRAM ...")?;
            let p = start(
                program,
                args,
                false,
                None,
                Some("nohup.out"),
                Some("nohup.out"),
                true,
            )?;
            return Ok(Output::line(p["Id"].to_string()));
        }
        "df" => {
            out.push_str("Filesystem Used Free\n");
            let disks = disks();
            let mut selected = Vec::new();
            for arg in args.iter().filter(|arg| !arg.starts_with('-')) {
                let path = std::fs::canonicalize(arg).with_context(|| arg.to_owned())?;
                let disk = disks
                    .iter()
                    .filter_map(|d| {
                        let root = std::fs::canonicalize(d["Root"].as_str()?).ok()?;
                        path.starts_with(&root)
                            .then_some((root.components().count(), d))
                    })
                    .max_by_key(|(depth, _)| *depth)
                    .with_context(|| format!("no filesystem for {arg}"))?;
                if !selected.contains(&disk.1) {
                    selected.push(disk.1);
                }
            }
            if selected.is_empty() {
                selected.extend(&disks);
            }
            for row in selected {
                out.push_str(&format!(
                    "{} {} {}\n",
                    row["Root"].as_str().unwrap_or_default(),
                    row["Used"],
                    row["Free"]
                ));
            }
        }
        "ps" | "tasklist" => {
            let mut pid = None;
            let mut filter = None;
            for pair in args.windows(2) {
                if pair[0] == "-p" {
                    pid = Some(pair[1].parse()?);
                }
                if pair[0].eq_ignore_ascii_case("/fi") {
                    let parts = pair[1].split_whitespace().collect::<Vec<_>>();
                    ensure!(
                        parts.len() == 3 && parts[1].eq_ignore_ascii_case("eq"),
                        "use PID eq ID or IMAGENAME eq NAME"
                    );
                    if parts[0].eq_ignore_ascii_case("pid") {
                        pid = Some(parts[2].parse()?);
                    } else {
                        filter = Some(parts[2]);
                    }
                }
            }
            let full = name == "ps"
                && args
                    .iter()
                    .any(|s| s == "aux" || s.starts_with('-') && s.contains('f'));
            out.push_str("PID PPID MB COMMAND\n");
            for v in processes(pid, filter, full)? {
                let label = v["CommandLine"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(v["Name"].as_str().unwrap_or_default());
                out.push_str(&format!(
                    "{} {} {} {label}\n",
                    v["Id"],
                    v["ParentId"],
                    v["WorkingSet64"].as_u64().unwrap_or_default() >> 20
                ));
            }
        }
        "kill" | "pkill" => {
            if args == ["-l"] {
                return Ok(Output::line("0 CHECK 9 KILL 15 TERM"));
            }
            let mut operands = Vec::new();
            let (mut check, mut exact, mut full) = (false, false, false);
            for a in args {
                match a.as_str() {
                    "-0" => check = true,
                    "-9" | "-KILL" | "-TERM" | "-15" => {}
                    "-f" if name == "pkill" => full = true,
                    "-x" if name == "pkill" => exact = true,
                    _ if a.starts_with('-') => bail!("unsupported {name} option {a}"),
                    _ => operands.push(a),
                }
            }
            let ids = if name == "kill" {
                operands
                    .iter()
                    .map(|x| x.parse::<u32>())
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                ensure!(
                    operands.len() == 1 && !operands[0].is_empty(),
                    "expected one process pattern"
                );
                let pattern = regex::Regex::new(&if exact {
                    format!("^(?:{})$", operands[0])
                } else {
                    operands[0].to_string()
                })?;
                let ids: Vec<u32> = processes(None, None, full)?
                    .into_iter()
                    .filter_map(|v| {
                        let id = v["Id"].as_u64()? as u32;
                        let val = v[if full { "CommandLine" } else { "Name" }].as_str()?;
                        (id > 1 && id != std::process::id() && pattern.is_match(val)).then_some(id)
                    })
                    .collect();
                if ids.is_empty() {
                    return Ok(Output {
                        code: 1,
                        ..Default::default()
                    });
                }
                ids
            };
            return stop(&ids, false, check);
        }
        _ => bail!("unknown system action"),
    }
    Ok(Output::bytes(out))
}
