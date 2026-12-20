use super::{Stamp, probe};
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::OsString,
    fs,
    io::Read,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Manager {
    launcher: PathBuf,
    modified: SystemTime,
    installs: Vec<(PathBuf, u64, SystemTime)>,
}

fn overridden() -> bool {
    env::vars_os().any(|(key, _)| {
        let key = key.to_string_lossy().to_ascii_uppercase();
        matches!(
            key.as_str(),
            "VIRTUAL_ENV" | "CONDA_PREFIX" | "PYTHONHOME" | "PYENV_VERSION" | "__PYVENV_LAUNCHER__"
        ) || key.starts_with("PYTHON_MANAGER_")
            || key.starts_with("PY_PYTHON")
            || key.starts_with("PYLAUNCHER_")
    })
}

impl Manager {
    fn current() -> Option<Self> {
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if overridden()
            || windows_registry::LOCAL_MACHINE
                .open(r"Software\Policies\Python\PyManager")
                .is_ok()
        {
            return None;
        }
        let local = PathBuf::from(env::var_os("LOCALAPPDATA")?);
        let roaming = PathBuf::from(env::var_os("APPDATA")?);
        let launcher = crate::route::executable("py").ok()?;
        if !local.is_absolute()
            || !roaming.is_absolute()
            || !launcher
                .as_os_str()
                .eq_ignore_ascii_case(local.join(r"Microsoft\WindowsApps\py.exe").as_os_str())
            || roaming.join(r"Python\pymanager.json").try_exists().ok()?
            || local.join("py.ini").try_exists().ok()?
        {
            return None;
        }
        let meta = fs::symlink_metadata(&launcher).ok()?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 || meta.len() != 0 {
            return None;
        }
        let mut installs = Vec::new();
        for entry in fs::read_dir(local.join("Python")).ok()? {
            let entry = entry.ok()?;
            if !entry.file_type().ok()?.is_dir() {
                continue;
            }
            let dir = entry.path();
            let manifest = dir.join("__install__.json");
            if manifest.try_exists().ok()? {
                let stat = fs::metadata(manifest).ok()?;
                installs.push((dir, stat.len(), stat.modified().ok()?));
            }
        }
        installs.sort_unstable();
        Some(Self {
            launcher,
            modified: meta.modified().ok()?,
            installs,
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Selection {
    manager: Manager,
    binary: Stamp,
}

impl Selection {
    pub(super) fn detect() -> Option<Self> {
        let manager = Manager::current()?;
        let output = probe(&manager.launcher, &["list", "--one", "--format=exe"])?;
        let path = PathBuf::from(std::str::from_utf8(&output.stdout).ok()?.trim());
        if !manager
            .installs
            .iter()
            .any(|(dir, _, _)| dir.join("python.exe") == path)
        {
            return None;
        }
        let binary = Stamp::read(path)?;
        (Manager::current()? == manager).then_some(Self { manager, binary })
    }

    fn valid(&self) -> bool {
        Manager::current().as_ref() == Some(&self.manager)
            && self
                .manager
                .installs
                .iter()
                .any(|(dir, _, _)| dir.join("python.exe") == self.binary.path)
            && Stamp::read(self.binary.path.clone()).as_ref() == Some(&self.binary)
    }

    pub(super) fn describe(&self) -> String {
        if self.valid() {
            format!("py · direct when eligible · {}", self.binary.path.display())
        } else {
            "py · environment changed, using original launcher".into()
        }
    }

    pub(super) fn select(self, args: &[OsString]) -> Option<PathBuf> {
        if !eligible(args) || !self.valid() {
            return None;
        }
        for dir in env::current_dir().ok()?.ancestors() {
            if dir.join(".python-version").try_exists().ok()?
                || dir.join(".venv").try_exists().ok()?
            {
                return None;
            }
        }
        Some(self.binary.path)
    }
}

fn eligible(args: &[OsString]) -> bool {
    let mut rest = args;
    while rest.first().is_some_and(|v| {
        matches!(
            v.to_str(),
            Some("-B" | "-I" | "-E" | "-u" | "-O" | "-OO" | "-s" | "-S" | "-q")
        )
    }) {
        rest = &rest[1..];
    }
    let Some(first) = rest.first() else {
        return false;
    };
    if first == "-c" || first == "-m" {
        return rest.len() > 1;
    }
    let path = Path::new(first);
    if first.as_encoded_bytes().starts_with(b"-")
        || !path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("py"))
        || !path.is_file()
    {
        return false;
    }
    let mut bytes = Vec::with_capacity(5);
    if fs::File::open(path)
        .and_then(|file| file.take(5).read_to_end(&mut bytes))
        .is_err()
    {
        return false;
    }
    !bytes
        .strip_prefix(&[239, 187, 191])
        .unwrap_or(&bytes)
        .starts_with(b"#!")
}
