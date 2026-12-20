use super::{CHANNEL, VERSION, channel, installation, source, version};
use crate::{Action, Cli, storage};
use anyhow::Result;
use std::{
    env, fs,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, SystemTime},
};
use url::Url;

const DAY: Duration = Duration::from_secs(86400);

fn cache_path(feed: &Url) -> Result<PathBuf> {
    let key = storage::fingerprint(feed.as_str().as_bytes());
    Ok(storage::base_dir()?
        .join("updates")
        .join(format!("{key}.json")))
}

pub(super) fn remember(feed: &Url, latest: &str) -> Result<()> {
    storage::put_json(&cache_path(feed)?, &latest, true)
}

fn read(path: &Path) -> Option<String> {
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > 64 || info.modified().ok()?.elapsed().ok()? >= DAY {
        return None;
    }
    let latest: String = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (version(&latest).ok()? > version(VERSION).ok()?).then_some(latest)
}

pub(super) fn cached() -> Option<String> {
    let settings = channel(&installation().ok()?).ok()?;
    let feed = source(None, settings.feed.as_deref()).ok()?;
    read(&cache_path(&feed).ok()?)
}

fn claim(path: &Path) -> Result<bool> {
    if let Ok(info) = fs::symlink_metadata(path)
        && !info.is_file()
    {
        return Ok(false);
    }
    let marker = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    marker.try_lock()?;
    let info = marker.metadata()?;
    if info.len() != 0 && info.modified()?.elapsed().is_ok_and(|age| age < DAY) {
        return Ok(false);
    }
    marker.set_len(1)?;
    marker.set_modified(SystemTime::now())?;
    Ok(true)
}

#[derive(Default)]
pub(crate) struct Notice {
    pub(crate) latest: Option<String>,
    pub(crate) installed: bool,
    pub(crate) failed: bool,
    worker: Option<(Child, bool)>,
}

impl Notice {
    fn background(install: bool) -> Result<Self> {
        let mut cmd = Command::new(env::current_exe()?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.arg("update");
        cmd.env("YE_BACKGROUND_UPDATE", "1");
        if !install {
            cmd.arg("--check");
        }
        let worker = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            worker: Some((worker, install)),
            ..Self::default()
        })
    }

    fn start(menu: bool) -> Result<Self> {
        if !cfg!(all(windows, target_arch = "x86_64"))
            || env::var_os("CI").is_some()
            || env::var_os("YE_NO_STORE").is_some_and(|v| v == "1")
        {
            return Ok(Self::default());
        }
        let dir = installation()?;
        if !dir.join("ye.install.json").is_file() {
            return Ok(Self::default());
        }
        let settings = channel(&dir)?;
        if settings.automatic {
            if menu {
                let file = fs::OpenOptions::new().write(true).open(dir.join(CHANNEL))?;
                file.try_lock()?;
                if file
                    .metadata()?
                    .modified()?
                    .elapsed()
                    .is_ok_and(|age| age >= DAY)
                {
                    file.set_modified(SystemTime::now())?;
                    drop(file);
                    return Self::background(true);
                }
            }
            return Ok(Self::default());
        }
        if env::var_os("YE_NO_UPDATE_NOTICES").is_some_and(|v| v == "1") {
            return Ok(Self::default());
        }
        let path = cache_path(&source(None, settings.feed.as_deref())?)?;
        let mut notice = Self::default();
        if fs::metadata(&path)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < DAY))
        {
            if let Some(latest) = read(&path)
                && (menu || claim(&path.with_extension("shown"))?)
            {
                notice.latest = Some(latest);
            }
        } else {
            storage::create(path.parent().unwrap())?;
            if claim(&path.with_extension("attempt"))? {
                return Self::background(false);
            }
        }
        Ok(notice)
    }

    pub(crate) fn menu() -> Self {
        Self::start(true).unwrap_or_default()
    }

    pub(crate) fn pending(&self) -> bool {
        self.worker.is_some()
    }

    pub(crate) fn poll(&mut self) {
        if let Some((worker, install)) = self.worker.as_mut() {
            match worker.try_wait() {
                Ok(None) => return,
                Ok(Some(status)) if status.success() => {
                    self.installed = *install;
                    self.latest = cached();
                }
                _ => self.failed = *install,
            }
            self.worker = None;
        }
    }
}

pub(crate) fn after_command(cli: &Cli) {
    if cli.json
        || cli.raw
        || cli.no_store
        || cli.inside_task
        || matches!(
            cli.action,
            Action::Update(_)
                | Action::Install { .. }
                | Action::Uninstall { .. }
                | Action::Mcp { .. }
                | Action::Doctor { .. }
                | Action::Detach { .. }
                | Action::Cleanup
                | Action::Purge { .. }
        )
        || !io::stdout().is_terminal()
        || !io::stderr().is_terminal()
        || !io::stdin().is_terminal()
        || [
            "CODEX_THREAD_ID",
            "CODEX_SESSION_ID",
            "CODEX_TOOL_CALL_ID",
            "CLAUDECODE",
            "CLAUDE_CODE_ENTRYPOINT",
            "CLAUDE_CODE_SESSION_ID",
            storage::MENU_STATS,
        ]
        .iter()
        .any(|key| env::var_os(key).is_some())
    {
        return;
    }
    if let Ok(Notice {
        latest: Some(latest),
        ..
    }) = Notice::start(false)
    {
        eprintln!("Ye {latest} available · run ye update");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_expires_and_rejects_invalid_or_old_versions() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("cache");
        for raw in [VERSION, "0.0.1", "v99.2.0", "99.1.0\n", "999.1.0-beta"] {
            storage::put_json(&path, &raw, true).unwrap();
            assert!(read(&path).is_none());
        }
        storage::put_json(&path, &"99.1.0", true).unwrap();
        assert_eq!(read(&path).as_deref(), Some("99.1.0"));
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - DAY)
            .unwrap();
        assert!(read(&path).is_none());
    }

    #[test]
    fn one_check_per_day_even_after_network_failure() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("attempt");
        assert!(claim(&path).unwrap());
        assert!(!claim(&path).unwrap());
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - DAY)
            .unwrap();
        assert!(claim(&path).unwrap());
    }
}
