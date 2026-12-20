use crate::{Report, storage};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use url::Url;

pub(crate) mod manage;
pub(crate) mod notice;
#[cfg(test)]
mod release_tests;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHANNEL: &str = "ye.updates.json";
const PREVIOUS_FEED: &str =
    "https://github.com/yeridq/ye-releases/releases/latest/download/latest.json";
const OFFICIAL_FEED: &str = "https://github.com/yeridq/ye/releases/latest/download/latest.json";
const OFFICIAL_RELEASE: &str = "https://api.github.com/repos/yeridq/ye/releases/latest";
const DOWNLOAD_PAGE: &str = "https://github.com/yeridq/ye/releases";
const MAX_BINARY: u64 = 256 * 1024 * 1024;
const MAX_MANIFEST: u64 = 64 * 1024;

#[derive(clap::Args)]
pub struct Options {
    #[arg(long, conflicts_with_all = ["rollback", "auto"], help = "Preview release notes without installing an update")]
    pub(crate) changelog: bool,
    #[arg(long, conflicts_with_all = ["rollback", "auto"], help = "Only check the release feed")]
    check: bool,
    #[arg(long, conflicts_with_all = ["feed", "auto"], help = "Restore the previous managed binary and pause automatic updates")]
    rollback: bool,
    #[arg(long, value_parser = ["on", "off"], help = "Opt in or out of daily updates when opening the menu")]
    auto: Option<String>,
    #[arg(long, help = "HTTPS URL for latest.json, overriding YE_UPDATE_FEED")]
    feed: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Receipt {
    #[serde(rename = "active_sha256", alias = "active")]
    active: String,
    #[serde(rename = "previous_sha256", alias = "previous")]
    previous: String,
}

#[derive(Deserialize, Serialize, Default)]
struct Channel {
    automatic: bool,
    feed: Option<String>,
}

#[derive(Deserialize)]
struct Release {
    version: String,
    sha256: String,
    changelog: Option<String>,
}

pub(crate) fn version(value: &str) -> Result<[u32; 3]> {
    let mut parts = value.split('.');
    let mut result = [0; 3];
    for part in &mut result {
        let s = parts.next().context("Expected x.y.z")?;
        *part = s.parse::<u32>().context("Invalid release version")?;
        ensure!(part.to_string() == s, "Invalid version component");
    }
    ensure!(parts.next().is_none(), "Expected x.y.z");
    Ok(result)
}

fn source(explicit: Option<&str>, saved: Option<&str>) -> Result<Url> {
    let saved = saved.map(|url| {
        if url == PREVIOUS_FEED {
            OFFICIAL_FEED
        } else {
            url
        }
    });
    let configured = env::var("YE_UPDATE_FEED").ok();
    let url = Url::parse(
        explicit
            .or(saved)
            .or(configured.as_deref())
            .or(option_env!("YE_RELEASE_FEED"))
            .unwrap_or(OFFICIAL_FEED),
    )?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Use an HTTPS release feed without credentials, query or fragment"
    );
    Ok(url)
}

fn github_release(url: &Url) -> bool {
    url.host_str() == Some("github.com")
        && url.port().is_none()
        && matches!(
            url.path_segments()
                .map(|s| s.collect::<Vec<_>>())
                .as_deref(),
            Some(
                [_, _, "releases", "latest", "download", _] | [_, _, "releases", "download", _, _]
            )
        )
}

fn asset(feed: &Url, latest: &str) -> Result<Url> {
    if feed.as_str() == OFFICIAL_FEED {
        return Ok(feed.join(&format!("../../download/v{latest}/Ye-Setup.exe"))?);
    }
    let name = format!("ye-{latest}-windows-x64.exe");
    if github_release(feed)
        && feed
            .path()
            .ends_with("/releases/latest/download/latest.json")
    {
        return Ok(feed.join(&format!("../../download/v{latest}/{name}"))?);
    }
    Ok(feed.join(&name)?)
}

fn download(url: &Url, limit: u64, writer: &mut dyn io::Write) -> Result<()> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(if limit > MAX_MANIFEST {
            180
        } else {
            12
        })))
        .https_only(true)
        .max_redirects(if github_release(url) { 4 } else { 0 })
        .build();
    let response = ureq::Agent::new_with_config(config)
        .get(url.as_str())
        .call()
        .with_context(|| {
            format!("Cannot download {url}. Check that the release is publicly accessible")
        })?;
    ensure!(
        response.status().as_u16() == 200,
        "Expected HTTP 200 from release host"
    );
    let mut stream = response.into_body().into_reader().take(limit + 1);
    let size = io::copy(&mut stream, writer)?;
    ensure!(
        (1..=limit).contains(&size),
        "Empty or oversized release response"
    );
    Ok(())
}

fn read_manifest(url: &Url) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    download(url, MAX_MANIFEST, &mut bytes)?;
    Ok(bytes)
}

fn fetch(url: &Url, mut read: impl FnMut(&Url) -> Result<Vec<u8>>) -> Result<Option<Release>> {
    if url.as_str() == OFFICIAL_FEED {
        let bytes = read(&Url::parse(OFFICIAL_RELEASE)?)?;
        return Ok(Some(github_installer(&bytes)?.0));
    }
    let error = match read(url) {
        Ok(bytes) => return parse_release(&bytes).map(Some),
        Err(error) => error,
    };
    if matches!(
        error.downcast_ref::<ureq::Error>(),
        Some(ureq::Error::StatusCode(404))
    ) && github_release(url)
        && let Some(repo) = url
            .path()
            .strip_suffix("/releases/latest/download/latest.json")
        && repo.split('/').skip(1).all(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
    {
        let index = Url::parse(&format!(
            "https://api.github.com/repos{repo}/releases?per_page=1"
        ))?;
        let releases: Vec<serde::de::IgnoredAny> = serde_json::from_slice(&read(&index)?)?;
        if releases.is_empty() {
            return Ok(None);
        }
    }
    Err(error)
}

fn parse_release(bytes: &[u8]) -> Result<Release> {
    let release: Release = serde_json::from_slice(bytes)?;
    version(&release.version)?;
    ensure!(
        release.sha256.len() == 64 && release.sha256.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid release SHA-256"
    );
    Ok(release)
}

fn installation() -> Result<PathBuf> {
    let exe = env::current_exe()?;
    Ok(exe
        .parent()
        .context("Missing executable directory")?
        .to_path_buf())
}

fn channel(dir: &Path) -> Result<Channel> {
    let path = dir.join(CHANNEL);
    if !path.try_exists()? {
        return Ok(Channel::default());
    }
    ensure!(
        fs::symlink_metadata(&path)?.is_file(),
        "Invalid update settings"
    );
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn digest(path: &Path) -> Result<String> {
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "Expected a regular file"
    );
    crate::ops::files::digest(fs::File::open(path)?, false)
}

pub(crate) fn managed_executable(dir: &Path) -> Result<PathBuf> {
    ensure!(dir.is_absolute(), "Expected an absolute managed directory");
    receipt(dir)?;
    Ok(dir.join("ye.exe"))
}

fn active_receipt(dir: &Path) -> Result<Receipt> {
    let path = dir.join("ye.install.json");
    ensure!(
        fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()),
        "No managed installation in {}. Run ye install from the downloaded copy first",
        dir.display()
    );
    let record: Receipt =
        serde_json::from_slice(&fs::read(path)?).context("Cannot read ye.install.json")?;
    ensure!(
        record
            .active
            .eq_ignore_ascii_case(&digest(&dir.join("ye.exe")).context("Cannot verify ye.exe")?),
        "Managed files changed. Restore ye.exe from the matching verified package"
    );
    Ok(record)
}

fn receipt(dir: &Path) -> Result<Receipt> {
    let record = active_receipt(dir)?;
    let previous = dir.join("ye.previous.exe");
    ensure!(
        if record.previous.is_empty() {
            !previous.try_exists()?
        } else {
            record
                .previous
                .eq_ignore_ascii_case(&digest(&previous).context("Cannot verify ye.previous.exe")?)
        },
        "Managed files changed. Inspect ye.previous.exe and restore the matching verified backup"
    );
    Ok(record)
}

enum Publisher {
    Trusted,
    Unsigned,
}

fn verify_publisher(current: &Path, candidate: &Path) -> Result<Publisher> {
    ensure!(cfg!(windows), "Updates require Windows");
    let result = manage::powershell()?
        .arg(
            r#"
$ErrorActionPreference = 'Stop'
$a = Get-AuthenticodeSignature -LiteralPath $env:YE_CURRENT_FILE
$b = Get-AuthenticodeSignature -LiteralPath $env:YE_NEW_FILE
if ($a.Status -eq 'NotSigned' -and $b.Status -eq 'NotSigned' -and !$a.SignerCertificate -and !$b.SignerCertificate) {
    Write-Output 'unsigned'
    exit 0
}
if ($a.Status -ne 'Valid' -or $b.Status -ne 'Valid' -or !$b.TimeStamperCertificate -or
    $a.SignerCertificate.Thumbprint -ne $b.SignerCertificate.Thumbprint -or
    $b.SignerCertificate.Issuer -eq $b.SignerCertificate.Subject) { exit 1 }
Write-Output 'trusted'
"#,
        )
        .env("YE_CURRENT_FILE", current)
        .env("YE_NEW_FILE", candidate)
        .output()?;
    if !result.status.success() && !result.stderr.is_empty() {
        anyhow::bail!(
            "Windows signature check failed · {}",
            String::from_utf8_lossy(&result.stderr).trim()
        );
    }
    ensure!(
        result.status.success(),
        "Update rejected. Signed builds need the same trusted publisher and a timestamp. Unsigned builds can only use official unsigned releases."
    );
    match String::from_utf8(result.stdout)?.trim() {
        "trusted" => Ok(Publisher::Trusted),
        "unsigned" => Ok(Publisher::Unsigned),
        _ => anyhow::bail!("Unable to determine the update publisher"),
    }
}

fn verify_github_asset(
    feed: &Url,
    release: &Release,
    size: u64,
    read: impl FnOnce(&Url) -> Result<Vec<u8>>,
) -> Result<()> {
    ensure!(
        feed.as_str() == OFFICIAL_FEED,
        "Custom update feeds require a trusted publisher. Unsigned updates are restricted to {OFFICIAL_FEED}"
    );
    let bytes = read(&Url::parse(OFFICIAL_RELEASE)?)
        .context("Cannot verify the official GitHub release")?;
    let (current, expected_size) = github_installer(&bytes)?;
    ensure!(
        current.version == release.version
            && current.sha256.eq_ignore_ascii_case(&release.sha256)
            && expected_size == size,
        "GitHub installer version, SHA-256 or size changed"
    );
    Ok(())
}

fn github_installer(bytes: &[u8]) -> Result<(Release, u64)> {
    #[derive(Deserialize)]
    struct Metadata {
        tag_name: String,
        body: Option<String>,
        draft: bool,
        prerelease: bool,
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        state: String,
        size: u64,
        digest: Option<String>,
        browser_download_url: String,
    }
    let metadata: Metadata = serde_json::from_slice(bytes)?;
    ensure!(
        !metadata.draft && !metadata.prerelease,
        "Expected a stable GitHub release"
    );
    let latest = metadata
        .tag_name
        .strip_prefix('v')
        .context("Invalid GitHub release tag")?;
    version(latest)?;
    let mut matches = metadata.assets.iter().filter(|a| a.name == "Ye-Setup.exe");
    let file = matches.next().context("Missing Ye installer")?;
    ensure!(
        matches.next().is_none()
            && file.state == "uploaded"
            && (1..=MAX_BINARY).contains(&file.size)
            && file.browser_download_url == asset(&Url::parse(OFFICIAL_FEED)?, latest)?.as_str(),
        "Unexpected Windows installer in GitHub release"
    );
    let hash = file
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .context("Missing or invalid GitHub installer SHA-256")?;
    Ok((
        Release {
            version: latest.to_owned(),
            sha256: hash.to_owned(),
            changelog: metadata.body,
        },
        file.size,
    ))
}

fn activate(dir: &Path, incoming: Option<&Path>, old: &Receipt, hash: String) -> Result<()> {
    let active = dir.join("ye.exe");
    let previous = dir.join("ye.previous.exe");
    let backup = tempfile::tempdir_in(dir)?;
    let saved = backup.path().join("saved.exe");
    let new = incoming.unwrap_or(&saved);
    let had_previous = !old.previous.is_empty();
    if had_previous {
        fs::rename(&previous, &saved)?;
    }
    let mut moved = false;
    let mut installed = false;
    let result = (|| -> Result<()> {
        fs::rename(&active, &previous)?;
        moved = true;
        fs::rename(new, &active)?;
        installed = true;
        storage::put_json(
            &dir.join("ye.install.json"),
            &Receipt {
                active: hash,
                previous: old.active.clone(),
            },
            true,
        )
    })();
    if let Err(error) = result {
        let restore = (|| -> io::Result<()> {
            if installed {
                fs::rename(&active, new)?;
            }
            if moved {
                fs::rename(&previous, &active)?;
            }
            if had_previous {
                fs::rename(&saved, &previous)?;
            }
            Ok(())
        })();
        if let Err(failure) = restore {
            anyhow::bail!(
                "Update failed: {error}. Restore failed: {failure}. Backup at {}",
                backup.keep().display()
            );
        }
        return Err(error);
    }
    Ok(())
}

fn message(latest: &str) -> Result<String> {
    Ok(if version(latest)? > version(VERSION)? {
        format!("Update available · {VERSION} → {latest} · run ye update")
    } else {
        format!("Up to date · {VERSION}")
    })
}

pub(crate) fn integrity() -> Result<Option<String>> {
    let dir = installation()?;
    if !manage::has_receipt(&dir)? {
        return Ok(None);
    }
    receipt(&dir)?;
    let settings = channel(&dir)?;
    if settings.automatic {
        source(None, settings.feed.as_deref())?;
    }
    Ok(Some(format!(
        "Managed files verified · automatic updates {}",
        if settings.automatic { "on" } else { "off" }
    )))
}

pub(crate) fn diagnosis(online: bool, no_store: bool) -> Result<String> {
    if online {
        return check(None, no_store).map(|(_, _, note)| note);
    }
    if let Some(latest) = notice::cached() {
        return Ok(format!("{} (cached)", message(&latest)?));
    }
    Ok("Version check · ye doctor --online".into())
}

fn latest_tag(list: &str) -> Option<&str> {
    list.lines()
        .filter_map(|line| {
            let (oid, tag) = line.split_once("\trefs/tags/v")?;
            if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            Some((version(tag).ok()?, tag))
        })
        .max_by_key(|(number, _)| *number)
        .map(|(_, tag)| tag)
}

fn manual_update() -> Result<String> {
    let help = format!(
        "Release metadata unavailable. Sign in to GitHub and check {DOWNLOAD_PAGE} for Ye-Setup.exe"
    );
    ensure!(env::var_os("YE_BACKGROUND_UPDATE").is_none(), "{help}");
    let git = env::var_os("ProgramFiles")
        .map(|p| PathBuf::from(p).join("Git/cmd/git.exe"))
        .filter(|path| path.is_absolute() && path.is_file())
        .context(help.clone())?;
    let dir = tempfile::tempdir()?;
    let result = Command::new(git)
        .current_dir(dir.path())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env(
            "GIT_CEILING_DIRECTORIES",
            dir.path().parent().unwrap_or(dir.path()),
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .args([
            "-c",
            "http.lowSpeedLimit=1",
            "-c",
            "http.lowSpeedTime=12",
            "ls-remote",
            "--refs",
            "--tags",
            "https://github.com/yeridq/ye.git",
            "refs/tags/v*",
        ])
        .output()
        .context(help.clone())?;
    ensure!(result.status.success(), "{help}");
    let tags = String::from_utf8(result.stdout)?;
    let tag = latest_tag(&tags).context(help)?;
    let action = if version(tag)? > version(VERSION)? {
        "Newer tag available · sign in and run Ye-Setup.exe"
    } else {
        "No newer stable tag"
    };
    Ok(format!(
        "Installed {VERSION} · latest Git tag v{tag} · {action}\nManual updates only · {DOWNLOAD_PAGE}"
    ))
}

fn check(feed: Option<&str>, no_store: bool) -> Result<(Url, Option<Release>, String)> {
    let saved = channel(&installation()?)?;
    let url = source(feed, saved.feed.as_deref())?;
    let release = match fetch(&url, read_manifest) {
        Ok(Some(release)) => release,
        Ok(None) => return Ok((url, None, format!("No public releases yet · Ye {VERSION}"))),
        Err(e)
            if url.as_str() == OFFICIAL_FEED
                && matches!(
                    e.downcast_ref::<ureq::Error>(),
                    Some(ureq::Error::StatusCode(404))
                ) =>
        {
            return Ok((url, None, manual_update()?));
        }
        Err(e) => return Err(e),
    };
    let note = message(&release.version)?;
    if !no_store {
        let _ = notice::remember(&url, &release.version);
    }
    Ok((url, Some(release), note))
}

pub(crate) fn notes_fit_manifest(version: &str, notes: &str) -> bool {
    if notes.len() as u64 > MAX_MANIFEST {
        return false;
    }
    let notes = notes.trim_start_matches('\u{feff}').trim();
    if notes.is_empty() {
        return false;
    }
    let manifest = serde_json::json!({
        "version": version, "sha256": "0".repeat(64), "commit": "0".repeat(40),
        "archive": "0".repeat(64), "feed": OFFICIAL_FEED, "changelog": notes, "unsigned": true
    });
    serde_json::to_vec_pretty(&manifest).is_ok_and(|data| data.len() as u64 <= MAX_MANIFEST)
}

fn release_notes(release: Option<&Release>, note: &str) -> String {
    let latest = release.map_or(VERSION, |r| r.version.as_str());
    let mut plain = release
        .and_then(|r| r.changelog.as_deref())
        .map(|notes| crate::clean(notes.as_bytes()))
        .unwrap_or_default();
    plain.retain(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'));
    let (label, notes) = match plain.trim() {
        "" if latest == VERSION => (
            "bundled release notes",
            include_str!("../docs/RELEASE_NOTES.md").trim(),
        ),
        "" => (
            "release notes",
            "No release notes supplied for this version.",
        ),
        text => ("release notes", text),
    };
    format!("{note}\nYe {latest} · {label}\n{notes}")
}

fn current_installation() -> Result<Option<PathBuf>> {
    ensure!(
        cfg!(windows) && cfg!(target_arch = "x86_64"),
        "Managed updates require Windows x64"
    );
    let dir = installation()?;
    if !manage::has_receipt(&dir)? {
        return Ok(None);
    }
    ensure!(
        env::current_exe()? == dir.join("ye.exe"),
        "Run the installed ye.exe"
    );
    Ok(Some(dir))
}

fn managed_dir() -> Result<PathBuf> {
    current_installation()?
        .context("This copy is unmanaged. Run ye install --add-path and open a new terminal")
}

pub(crate) fn menu_automatic() -> Result<Option<bool>> {
    current_installation()?
        .map(|dir| Ok(channel(&dir)?.automatic))
        .transpose()
}

pub(crate) fn automatic() -> Result<bool> {
    Ok(channel(&managed_dir()?)?.automatic)
}

pub(crate) fn set_automatic(enabled: bool, feed: Option<&str>) -> Result<()> {
    set_automatic_in(&managed_dir()?, enabled, feed)
}

pub(crate) fn set_automatic_in(dir: &Path, enabled: bool, feed: Option<&str>) -> Result<()> {
    let _lock = manage::lock(dir)?;
    receipt(dir)?;
    let mut settings = channel(dir)?;
    settings.automatic = enabled;
    if enabled {
        settings.feed = Some(source(feed, settings.feed.as_deref())?.to_string());
    }
    storage::put_json(&dir.join(CHANNEL), &settings, true)
}

pub(crate) fn run(options: &Options, no_store: bool) -> Result<Report> {
    if options.changelog {
        let (_, release, note) = check(options.feed.as_deref(), true)?;
        return Ok(Report::ok(release_notes(release.as_ref(), &note)));
    }
    if options.check {
        return Ok(Report::ok(check(options.feed.as_deref(), no_store)?.2));
    }
    if let Some(auto) = &options.auto {
        set_automatic(auto == "on", options.feed.as_deref())?;
        return Ok(Report::ok(format!("Daily updates on menu launch · {auto}")));
    }
    let dir = managed_dir()?;
    let _lock = manage::lock(&dir)?;
    let old = receipt(&dir)?;
    let mut settings = channel(&dir)?;
    if options.rollback {
        ensure!(!old.previous.is_empty(), "No previous version available");
        let was_automatic = settings.automatic;
        if settings.automatic {
            settings.automatic = false;
            storage::put_json(&dir.join(CHANNEL), &settings, true)?;
        }
        if let Err(error) = activate(&dir, None, &old, old.previous.clone()) {
            if was_automatic {
                settings.automatic = true;
                storage::put_json(&dir.join(CHANNEL), &settings, true).with_context(|| {
                    format!("Rollback failed ({error}). Cannot restore update preferences")
                })?;
            }
            return Err(error);
        }
        return Ok(Report::ok(
            "Previous version restored. Automatic updates paused.",
        ));
    }
    let (url, release, note) = check(options.feed.as_deref(), no_store)?;
    let Some(release) = release else {
        return Ok(Report::ok(note));
    };
    if !apply_newer(&dir, &old, &url, &release, download, read_manifest)? {
        return Ok(Report::ok(note));
    }
    Ok(Report::ok(format!(
        "Updated to {} · ye update --rollback to restore {VERSION}",
        release.version
    )))
}

fn apply_newer(
    dir: &Path,
    old: &Receipt,
    feed: &Url,
    release: &Release,
    transfer: impl FnOnce(&Url, u64, &mut dyn io::Write) -> Result<()>,
    metadata: impl FnOnce(&Url) -> Result<Vec<u8>>,
) -> Result<bool> {
    if version(&release.version)? <= version(VERSION)? {
        return Ok(false);
    }
    let url = asset(feed, &release.version)?;
    let mut temp = tempfile::Builder::new().suffix(".exe").tempfile_in(dir)?;
    transfer(&url, MAX_BINARY, temp.as_file_mut())?;
    temp.as_file_mut().sync_all()?;
    let temp = temp.into_temp_path();
    verify_candidate(&dir.join("ye.exe"), &temp, release, feed, metadata)?;
    activate(dir, Some(&temp), old, release.sha256.clone())?;
    Ok(true)
}

fn verify_candidate(
    current: &Path,
    candidate: &Path,
    release: &Release,
    feed: &Url,
    metadata: impl FnOnce(&Url) -> Result<Vec<u8>>,
) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    let guard = options.open(candidate)?;
    ensure!(
        digest(candidate)?.eq_ignore_ascii_case(&release.sha256),
        "Download SHA-256 mismatch"
    );
    if let Publisher::Unsigned = verify_publisher(current, candidate)? {
        verify_github_asset(feed, release, guard.metadata()?.len(), metadata)?;
    }
    let response = Command::new(candidate).arg("--version").output()?;
    ensure!(
        response.status.success()
            && String::from_utf8(response.stdout)?.trim() == format!("ye {}", release.version),
        "Downloaded version mismatch"
    );
    ensure!(
        digest(candidate)?.eq_ignore_ascii_case(&release.sha256),
        "Staged update changed"
    );
    Ok(())
}
