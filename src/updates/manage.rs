use super::{CHANNEL, Receipt, VERSION, digest, installation, receipt};
use crate::{Report, storage, workflow};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use sysinfo::{ProcessRefreshKind, RefreshKind, System, UpdateKind};

const RECORD: &str = "ye.install.json";
const PATH_RECORD: &str = "ye.path.json";
const LOCK: &str = "ye.update.lock";

fn default_dir() -> Result<PathBuf> {
    let base = env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is missing")?;
    let dir = PathBuf::from(base).join("ye").join("bin");
    ensure!(dir.is_absolute(), "Expected an absolute LOCALAPPDATA path");
    Ok(dir)
}

pub(crate) fn setup_requested() -> bool {
    cfg!(windows)
        && env::args_os().len() == 1
        && env::current_exe().is_ok_and(|p| {
            p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("ye-setup.exe"))
        })
        && io::stdin().is_terminal()
}

pub(crate) fn setup() -> Result<()> {
    let dir = default_dir()?;
    println!(
        "Ye {VERSION}  ·  Windows setup\n\nInstall for this account in {}\n\nEnter   Install and add Ye to your user PATH\nI       Install without changing PATH\nQ       Cancel\n",
        dir.display()
    );
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer)? == 0 {
        return Ok(());
    }
    let add_path = match answer.trim().to_ascii_lowercase().as_str() {
        "" => true,
        "i" => false,
        _ => return Ok(()),
    };
    let result = install(Some(&dir), add_path)?;
    println!("{}", result.text);
    if !crate::menu::requested() {
        return Ok(());
    }
    let mut cmd = Command::new(dir.join("ye.exe"));
    if add_path {
        let path = env::var_os("PATH").unwrap_or_default();
        cmd.env(
            "PATH",
            env::join_paths(std::iter::once(dir).chain(env::split_paths(&path)))?,
        );
    }
    ensure!(cmd.status()?.success(), "Installed Ye exited with an error");
    Ok(())
}

fn regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_file(),
                "Expected a regular file at {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn lock(dir: &Path) -> Result<fs::File> {
    let path = dir.join(LOCK);
    regular(&path)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    lock.try_lock()
        .context("Another Ye installation or update is running")?;
    Ok(lock)
}

pub(super) fn powershell() -> Result<Command> {
    let windows = env::var_os("SystemRoot").context("Windows directory missing")?;
    let mut cmd =
        Command::new(PathBuf::from(windows).join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    cmd.args(["-NoProfile", "-NonInteractive", "-Command"])
        .env_remove("PSModulePath")
        .stdin(Stdio::null());
    Ok(cmd)
}

fn user_path(dir: &Path, add: bool) -> Result<bool> {
    path_action(dir, if add { "add" } else { "remove" })
}

fn path_action(dir: &Path, action: &str) -> Result<bool> {
    ensure!(
        !dir.as_os_str().to_string_lossy().contains(';'),
        "A PATH entry cannot contain a semicolon"
    );
    let result = powershell()?
        .arg(concat!(
            include_str!("user-path.ps1"),
            "\nUpdate-YeUserPath"
        ))
        .env("YE_PATH_FOLDER", dir)
        .env("YE_PATH_ACTION", action)
        .output()?;
    ensure!(
        result.status.success(),
        "User PATH change failed · {}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    let changed = result.stdout.starts_with(b"changed");
    #[cfg(windows)]
    if changed && action != "preview" {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
        };
        let topic: Vec<u16> = "Environment\0".encode_utf16().collect();
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                topic.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1000,
                std::ptr::null_mut(),
            );
        }
    }
    Ok(changed)
}

pub(crate) fn prepare_repair(
    plan: bool,
    edits: &mut Vec<workflow::Edit>,
    notes: &mut Vec<String>,
) -> Result<Option<fs::File>> {
    let dir = installation()?;
    let path = dir.join(RECORD);
    if !regular(&path)? {
        ensure!(!regular(&dir.join(PATH_RECORD))?, "Missing {RECORD}");
        return Ok(None);
    }
    ensure!(
        env::current_exe()? == dir.join("ye.exe"),
        "Run the installed ye.exe"
    );
    let guard = if plan { None } else { Some(lock(&dir)?) };
    if regular(&dir.join("ye.previous.exe"))? {
        receipt(&dir)?;
    } else {
        let before = fs::read_to_string(&path)?;
        let mut record = super::active_receipt(&dir)?;
        if !record.previous.is_empty() {
            ensure!(
                record.previous.len() == 64
                    && record.previous.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid previous SHA-256 in {RECORD}"
            );
            record.previous.clear();
            edits.push(workflow::Edit {
                path,
                before: Some(before),
                after: serde_json::to_string(&record)?,
            });
            notes.push("Clear stale rollback record · ye.previous.exe is missing".into());
        }
    }
    Ok(guard)
}

pub(crate) fn repair_path(plan: bool) -> Result<bool> {
    let dir = installation()?;
    let path = dir.join(PATH_RECORD);
    if !regular(&path)? {
        return Ok(false);
    }
    ensure!(
        serde_json::from_slice::<PathBuf>(&fs::read(path)?)? == dir,
        "PATH ownership record does not match this installation"
    );
    path_action(&dir, if plan { "preview" } else { "repair" })
}

fn add_user_path(dir: &Path) -> Result<()> {
    let path = dir.join(PATH_RECORD);
    let existing = regular(&path)?;
    if existing {
        ensure!(
            serde_json::from_slice::<PathBuf>(&fs::read(&path)?)? == dir,
            "PATH ownership record does not match this installation"
        );
    } else {
        storage::put_json(&path, &dir, false)?;
    }
    let result = user_path(dir, true);
    if !existing && !matches!(result, Ok(true)) {
        fs::remove_file(path)?;
    }
    result.map(|_| ())
}

pub(super) fn has_receipt(dir: &Path) -> Result<bool> {
    if regular(&dir.join(RECORD))? {
        return Ok(true);
    }
    ensure!(
        !dir.join("ye.previous.exe").try_exists()? && !dir.join(CHANNEL).try_exists()?,
        "Missing ye.install.json in {}",
        dir.display()
    );
    Ok(false)
}

pub(crate) fn default_updates() -> Result<Option<(PathBuf, bool)>> {
    let dir = default_dir()?;
    if !has_receipt(&dir)? {
        return Ok(None);
    }
    receipt(&dir)?;
    let enabled = super::channel(&dir)?.automatic;
    Ok(Some((dir, enabled)))
}

pub(crate) fn install_with_updates() -> Result<PathBuf> {
    let dir = default_dir()?;
    install(Some(&dir), true)?;
    super::set_automatic_in(&dir, true, None)
        .context("Ye installed. Open a new terminal to retry auto-update")?;
    Ok(dir)
}

pub(crate) fn install(directory: Option<&Path>, add_path: bool) -> Result<Report> {
    ensure!(
        cfg!(all(windows, target_arch = "x86_64")),
        "Managed installation requires Windows x64"
    );
    let source = env::current_exe()?;
    let dir = match directory {
        Some(p) => std::path::absolute(p)?,
        None if source.with_file_name(RECORD).is_file() => installation()?,
        None => default_dir()?,
    };
    let active = dir.join("ye.exe");
    let record = dir.join(RECORD);
    fs::create_dir_all(&dir)?;
    ensure!(
        fs::symlink_metadata(&dir)?.is_dir(),
        "Choose a regular installation directory"
    );
    let _lock = lock(&dir)?;
    let managed = regular(&record)?;
    if !managed {
        for file in ["ye.exe", "ye.previous.exe", CHANNEL, PATH_RECORD] {
            ensure!(
                !regular(&dir.join(file))?,
                "Unmanaged files found. Use --directory with an empty folder"
            );
        }
    }
    let hash = digest(&source)?;
    let mut upgraded = false;
    if managed {
        let old = receipt(&dir)?;
        if !old.active.eq_ignore_ascii_case(&hash) {
            let stage = stage_copy(&dir, &source, &hash)?.into_temp_path();
            super::verify_publisher(&active, &stage)?;
            let output = Command::new(&active).arg("--version").output()?;
            ensure!(
                output.status.success(),
                "Cannot determine the installed Ye version"
            );
            let installed = std::str::from_utf8(&output.stdout)?
                .trim()
                .strip_prefix("ye ")
                .context("Invalid installed Ye version")?;
            ensure!(
                super::version(installed)? <= super::version(VERSION)?,
                "Refusing to downgrade Ye {installed} to {VERSION}. Use ye update --rollback"
            );
            ensure!(
                digest(&stage)? == hash && digest(&active)?.eq_ignore_ascii_case(&old.active),
                "Installation changed during upgrade"
            );
            super::activate(&dir, Some(&stage), &old, hash)?;
            upgraded = true;
        }
    } else {
        stage_copy(&dir, &source, &hash)?.persist_noclobber(&active)?;
        let manifest = Receipt {
            active: hash,
            previous: String::new(),
        };
        if let Err(err) = storage::put_json(&record, &manifest, false) {
            fs::remove_file(&active)?;
            return Err(err);
        }
    }
    let path_note = if add_path {
        add_user_path(&dir)
            .context("Ye is installed. Retry ye install --add-path to finish PATH setup")?;
        "User PATH configured. Open a new terminal and run ye --version."
    } else {
        "Run this executable directly or use ye install --add-path to enable the ye command."
    };
    let status = if upgraded {
        "upgraded · ye update --rollback to restore the previous build"
    } else {
        "installed"
    };
    Ok(Report::ok(format!(
        "Ye {VERSION} {status} · {}\n{path_note}\nRemove with ye uninstall.",
        active.display()
    )))
}

fn stage_copy(dir: &Path, source: &Path, hash: &str) -> Result<tempfile::NamedTempFile> {
    let mut stage = tempfile::Builder::new().suffix(".exe").tempfile_in(dir)?;
    io::copy(&mut fs::File::open(source)?, &mut stage)?;
    stage.as_file_mut().sync_all()?;
    ensure!(digest(stage.path())? == hash, "Installation copy changed");
    Ok(stage)
}

fn ensure_idle(dir: &Path) -> Result<()> {
    let files = ["ye.exe", "ye.previous.exe"].map(|n| fs::canonicalize(dir.join(n)).ok());
    let system = System::new_with_specifics(
        RefreshKind::nothing()
            .with_processes(ProcessRefreshKind::nothing().with_exe(UpdateKind::Always)),
    );
    for (pid, process) in system.processes() {
        if pid.as_u32() != std::process::id()
            && let Some(exe) = process.exe()
            && files.iter().flatten().any(|file| {
                file.file_name() == exe.file_name()
                    && fs::canonicalize(exe).is_ok_and(|p| p == *file)
            })
        {
            anyhow::bail!(
                "Close Ye and its MCP sessions before uninstalling (PID {pid}). No connections were changed."
            );
        }
    }
    Ok(())
}

#[cfg(windows)]
fn remove_running_copy(staged: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    powershell()?
        .arg(
            r#"$ErrorActionPreference='Stop'
Wait-Process -Id ([int]$env:YE_REMOVING_PID) -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $env:YE_REMOVING_FILE -Force
[IO.Directory]::Delete([IO.Path]::GetDirectoryName($env:YE_REMOVING_FILE))"#,
        )
        .env("YE_REMOVING_PID", std::process::id().to_string())
        .env("YE_REMOVING_FILE", staged)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn()?;
    Ok(())
}

pub(crate) fn uninstall(directory: Option<&Path>) -> Result<Report> {
    ensure!(cfg!(windows), "Managed uninstall requires Windows");
    let dir = match directory {
        Some(p) => std::path::absolute(p)?,
        None => installation()?,
    };
    ensure!(
        fs::symlink_metadata(&dir)?.is_dir(),
        "Choose a regular installation directory"
    );
    ensure!(
        regular(&dir.join(RECORD))?,
        "No managed installation here. For a portable copy run ye detach, then delete that copy."
    );
    let lock = lock(&dir)?;
    receipt(&dir)?;
    ensure_idle(&dir)?;
    let owned = regular(&dir.join(PATH_RECORD))?;
    if owned {
        ensure!(
            serde_json::from_slice::<PathBuf>(&fs::read(dir.join(PATH_RECORD))?)? == dir,
            "PATH ownership record does not match this installation"
        );
    }
    let parent = dir.parent().context("Cannot uninstall from a drive root")?;
    let stage = tempfile::Builder::new()
        .prefix(".ye-uninstall-")
        .tempdir_in(parent)?;
    let mut moved = Vec::new();
    let mut removed_path = false;
    let result = (|| -> Result<Report> {
        for file in [
            "ye.exe",
            "ye.previous.exe",
            CHANNEL,
            PATH_RECORD,
            RECORD,
            LOCK,
        ] {
            let source = dir.join(file);
            if regular(&source)? {
                fs::rename(&source, stage.path().join(file))
                    .with_context(|| format!("Close Ye and retry. Cannot move {file}"))?;
                moved.push(file);
            }
        }
        removed_path = owned && user_path(&dir, false)?;
        workflow::disconnect(dir.join("ye.exe"))
    })();
    drop(lock);
    let report = match result {
        Ok(report) => report,
        Err(error) => {
            for file in moved.iter().rev() {
                if let Err(restore) = fs::rename(stage.path().join(file), dir.join(file)) {
                    anyhow::bail!(
                        "Uninstall failed ({error:#}). Restore failed ({restore}). Backup at {}",
                        stage.keep().display()
                    );
                }
            }
            if removed_path {
                user_path(&dir, true).context("Could not restore the user PATH")?;
            }
            return Err(error);
        }
    };
    let temp = stage.keep();
    for file in moved {
        let item = temp.join(file);
        if let Err(err) = fs::remove_file(&item) {
            #[cfg(windows)]
            if matches!(file, "ye.exe" | "ye.previous.exe")
                && err.kind() == io::ErrorKind::PermissionDenied
            {
                remove_running_copy(&item)?;
                continue;
            }
            return Err(err).with_context(|| {
                format!(
                    "Ye is disconnected. Remove the remaining file at {}",
                    item.display()
                )
            });
        }
    }
    let _ = fs::remove_dir(&temp);
    Ok(Report::ok(format!(
        "Removed {}. {}\nKept projects, preferences, optional skills and saved runs.",
        dir.join("ye.exe").display(),
        report.text
    )))
}
