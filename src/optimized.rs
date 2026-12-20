use crate::{Report, storage, tools::Stamp};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output},
};

#[cfg(windows)]
mod python;

#[derive(Serialize, Deserialize)]
struct Version {
    binary: Stamp,
    text: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Profile {
    enabled: bool,
    #[cfg(windows)]
    python: Option<python::Selection>,
    uv: Option<Version>,
}

fn path() -> Result<PathBuf> {
    Ok(storage::base_dir()?.join("optimized.json"))
}

fn load() -> Result<Profile> {
    let file = match fs::File::open(path()?) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Profile::default()),
        Err(error) => return Err(error.into()),
    };
    let mut contents = Vec::new();
    file.take(65537).read_to_end(&mut contents)?;
    ensure!(contents.len() <= 65536, "Optimized settings exceed 64 KiB");
    serde_json::from_slice(&contents).context("Cannot read optimized settings")
}

fn active() -> Option<Profile> {
    if env::var_os("YE_OPTIMIZED").as_deref() == Some("0".as_ref()) {
        return None;
    }
    load().ok().filter(|p| p.enabled)
}

pub(crate) fn enabled() -> bool {
    active().is_some()
}

pub(crate) fn codex_display(cli: &crate::Cli, part: &str) -> bool {
    cli.compact()
        && !cli.inside_task
        && !cli.no_store
        && !cli.store
        && !cli.explicit_budget
        && !cli.plain_read
        && env::var_os("CODEX_TOOL_CALL_ID").is_some_and(|id| !id.is_empty())
        && enabled()
        && crate::workflow::State::load().is_ok_and(|s| s.enabled("codex") && s.enabled(part))
}

fn probe(path: &Path, args: &[&str]) -> Option<Output> {
    let work = tempfile::tempdir().ok()?;
    let out = Command::new(path)
        .args(args)
        .current_dir(work.path())
        .output()
        .ok()?;
    (out.status.success() && out.stderr.is_empty() && out.stdout.len() <= 4096).then_some(out)
}

fn valid_version(text: &str) -> bool {
    text.strip_prefix("uv ")
        .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()))
        && text.len() < 512
        && !text.contains(char::is_control)
}

fn uv_candidate() -> Option<Stamp> {
    let stamp = Stamp::current()?;
    if !stamp.path.is_absolute() || stamp.path.parent()? == env::current_dir().ok()? {
        return None;
    }
    Some(stamp)
}

fn prepare_uv() -> Option<Version> {
    let binary = uv_candidate()?;
    let out = probe(&binary.path, &["--version"])?;
    let line = String::from_utf8(out.stdout).ok()?;
    let text = line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))?
        .to_owned();
    (valid_version(&text) && uv_candidate()? == binary).then_some(Version { binary, text })
}

pub(crate) fn uv_version() -> Option<Report> {
    let v = active()?.uv?;
    (valid_version(&v.text) && uv_candidate()? == v.binary).then(|| Report::ok(v.text))
}

pub(crate) fn interpreter(args: &[std::ffi::OsString]) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        active()?.python?.select(args)
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        None
    }
}

pub(crate) fn configure(value: Option<bool>, apply: bool, no_store: bool) -> Result<Report> {
    ensure!(
        !apply || !no_store,
        "Preferences are read-only with --no-store"
    );
    let old = load()?;
    let on = value.unwrap_or(old.enabled);
    let label = if apply {
        "Saved"
    } else if value.is_some() {
        "Preview"
    } else {
        "Current"
    };
    let mut lines = vec![format!(
        "{label} · optimized calls {}",
        if on { "on" } else { "off" }
    )];
    let mut profile = if value.is_none() {
        old
    } else {
        Profile {
            enabled: on,
            ..Default::default()
        }
    };
    if on {
        if value.is_some() {
            #[cfg(windows)]
            {
                profile.python = python::Selection::detect();
            }
            if apply {
                profile.uv = prepare_uv();
            }
        }
        #[cfg(windows)]
        lines.push(match &profile.python {
            Some(p) => p.describe(),
            None => "py · original launcher".into(),
        });
        lines.push(if value.is_some() && !apply {
            uv_candidate().map_or_else(
                || "uv · live lookups".into(),
                |stamp| format!("uv · verify --version from {}", stamp.path.display()),
            )
        } else if let Some(uv) = &profile.uv {
            if uv_candidate().as_ref() == Some(&uv.binary) && valid_version(&uv.text) {
                format!("uv · verified {}", uv.text)
            } else {
                "uv · executable changed, using live lookups".into()
            }
        } else {
            "uv · live lookups".into()
        });
        lines.push("session · plain arrays and terminal output, JSON for piped objects".into());
        lines.push("native · parallel only for explicitly independent programs".into());
        lines.push(
            "Codex · compare recent visible results in this turn · --detail to repeat".into(),
        );
    }
    if apply {
        let file = path()?;
        ensure!(
            !file.try_exists()? || file.symlink_metadata()?.is_file(),
            "Expected regular optimized settings"
        );
        storage::put_json(&file, &profile, true)?;
        ensure!(load()?.enabled == on, "Optimized settings were not saved");
    }
    Ok(Report::ok(lines.join("\n")))
}
