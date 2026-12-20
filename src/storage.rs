pub(crate) mod private;
mod protection;
pub(crate) mod recent;
mod reuse;
use crate::{Report, cli::Mode, privacy::sensitive};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, hash_map::DefaultHasher},
    env, fs,
    hash::{Hash, Hasher},
    io::{BufRead, BufReader, BufWriter, Cursor, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

pub const STREAM_LIMIT: usize = 16 * 1024 * 1024;
const MAX_BYTES: u64 = 128 * 1024 * 1024;
const EXPIRY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Serialize, Deserialize)]
pub struct Remembered {
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub timeout: Option<u64>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Log {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Remembered>,
    #[serde(default)]
    pub kind: String,
    pub code: i32,
    pub elapsed: u128,
    pub state: String,
    pub incomplete: bool,
    pub stderr_len: Option<u64>,
    #[serde(skip)]
    pub out: Vec<u8>,
    #[serde(skip)]
    pub err: Vec<u8>,
}

pub fn project() -> Result<PathBuf> {
    // A single invocation never changes directories, including parallel batch operations.
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    if let Some(root) = ROOT.get() {
        return Ok(root.clone());
    }
    let cwd = env::current_dir()?.canonicalize()?;
    let root = cwd
        .ancestors()
        .find(|p| p.join(".git").exists())
        .unwrap_or(&cwd)
        .to_owned();
    let _ = ROOT.set(root.clone());
    Ok(root)
}
pub(crate) fn project_label(root: &Path) -> String {
    let path = root.to_string_lossy().replace(char::is_control, " ");
    if let Some(network) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{network}")
    } else if cfg!(windows) {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
    } else {
        path
    }
}

pub(crate) fn dir() -> Result<PathBuf> {
    workspace_dir(&replay_root()?)
}

pub(crate) fn replay_root() -> Result<PathBuf> {
    if let Some(dir) = env::var_os("YE_SESSION_HOME") {
        let dir = PathBuf::from(dir);
        ensure!(dir.is_absolute(), "YE_SESSION_HOME must be absolute");
        return Ok(dir);
    }
    base_dir()
}
pub(crate) fn base_dir() -> Result<PathBuf> {
    let base = env::var_os("YE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("LOCALAPPDATA").map(|x| PathBuf::from(x).join("ye")))
        .or_else(|| env::var_os("HOME").map(|x| PathBuf::from(x).join(".local/state/ye")))
        .context("set YE_HOME to a private directory outside the repository")?;
    ensure!(base.is_absolute(), "YE_HOME must be absolute");
    Ok(base)
}
pub(crate) fn workspace_dir(base: &Path) -> Result<PathBuf> {
    Ok(base.join(workspace_key(&project()?)))
}

fn workspace_key(path: &Path) -> String {
    let mut hash = DefaultHasher::new();
    path.hash(&mut hash);
    format!("{:016x}", hash.finish())
}
pub(crate) fn create(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(path)?;
    Ok(())
}
pub(crate) fn put_json(path: &Path, value: &impl Serialize, replace: bool) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    create(parent)?;
    let mut file = tempfile::Builder::new()
        .prefix(".ye-")
        .tempfile_in(parent)?;
    {
        let mut buffered = BufWriter::new(&mut file);
        serde_json::to_writer_pretty(&mut buffered, value)?;
        writeln!(buffered)?;
        buffered.flush()?;
    }
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

pub(crate) fn fingerprint(bytes: &[u8]) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

pub(crate) fn cache_path(category: &str, key: &[u8]) -> Result<PathBuf> {
    Ok(dir()?
        .join(category)
        .join(format!("{}.json", fingerprint(key))))
}

pub fn is_id(name: &str) -> bool {
    name.len() == 14
        && name.starts_with("y-")
        && name[2..].bytes().all(|c| c.is_ascii_alphanumeric())
}
fn regular(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.is_symlink()
}

pub(crate) fn check_folder(path: &Path) -> Result<()> {
    for folder in path.ancestors().take(3) {
        match folder.symlink_metadata() {
            Ok(m) => ensure!(m.is_dir() && regular(&m), "unsafe storage directory"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn saved(path: &Path) -> Result<Vec<(SystemTime, u64, PathBuf)>> {
    check_folder(path)?;
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).context("cannot list saved runs"),
    };
    let mut logs = vec![];
    for f in entries {
        let f = f?;
        if !is_id(&f.file_name().to_string_lossy()) {
            continue;
        }
        let m = match f.metadata() {
            Ok(m) if m.is_file() && regular(&m) => m,
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        logs.push((m.modified()?, m.len(), f.path()));
    }
    logs.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(&b.2)));
    Ok(logs)
}

pub fn check_dir() -> Result<()> {
    let path = dir()?.join("runs");
    check_folder(&path)?;
    create(&path)?;
    tempfile::tempfile_in(path)?;
    Ok(())
}

struct Record {
    time: SystemTime,
    id: String,
    log: Log,
}
struct History {
    records: Vec<Record>,
    unreadable: usize,
    count: usize,
}

fn history(failed: bool, limit: usize) -> Result<History> {
    let path = dir()?.join("runs");
    let files = retained(&path, false)?.0;
    let mut history = History {
        records: vec![],
        unreadable: 0,
        count: files.len(),
    };
    for (time, len, path) in files {
        let Ok(saved) = read_header(&path, len) else {
            history.unreadable += 1;
            continue;
        };
        if failed && saved.log.code == 0 {
            continue;
        }
        history.records.push(Record {
            id: path.file_name().unwrap().to_string_lossy().into_owned(),
            time,
            log: saved.log,
        });
        if history.records.len() == limit {
            break;
        }
    }
    Ok(history)
}

pub fn commands(term: Option<&str>, success: bool, limit: u32) -> Result<String> {
    let needle = term.unwrap_or_default().to_lowercase();
    let mut lines = Vec::new();
    for record in history(false, usize::MAX)?.records {
        let Some(cmd) = record.log.command else {
            continue;
        };
        if success && record.log.code != 0 {
            continue;
        }
        let label = format!(
            "{} {} {}",
            record.id,
            record.log.code,
            serde_json::to_string(&cmd.argv)?
        );
        if label.to_lowercase().contains(&needle)
            || cmd.argv.join(" ").to_lowercase().contains(&needle)
        {
            lines.push(label);
            if lines.len() == limit as usize {
                break;
            }
        }
    }
    Ok(if lines.is_empty() {
        "No matches".into()
    } else {
        lines.join("\n")
    })
}

pub fn latest(failed: bool) -> Result<(String, usize)> {
    let history = history(failed, 1)?;
    let Some(record) = history.records.into_iter().next() else {
        if history.unreadable > 0 {
            bail!(
                "No matching saved runs · {} unreadable headers",
                history.unreadable
            )
        }
        bail!("No matching saved runs")
    };
    Ok((record.id, history.unreadable))
}

pub fn runs(failed: bool, limit: u32) -> Result<String> {
    let mut rows = Vec::new();
    let folder = dir()?.join("runs");
    let cwd = env::current_dir()?;
    let origin = folder
        .strip_prefix(&cwd)
        .map(crate::query::name)
        .unwrap_or_else(|_| "workspace run headers".into());
    let History {
        records,
        unreadable,
        count,
    } = history(failed, limit as usize)?;
    for Record { id, time, log } in records {
        let age = time.elapsed().unwrap_or_default();
        let modified = time
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        let mut row = format!(
            "ye errors {id} · {}s ago · {}{} · exit {} · {}ms{} · mtime {}",
            age.as_secs(),
            if log.kind.is_empty() {
                String::new()
            } else {
                format!("{} ", log.kind)
            },
            log.state,
            log.code,
            log.elapsed,
            if log.incomplete {
                " · INCOMPLETE CAPTURE"
            } else {
                ""
            },
            modified.as_millis()
        );
        if rows.is_empty() {
            let filter = if failed { "failures" } else { "runs" };
            row.push_str(&format!(
                " · newest {filter} first by file mtime (Unix ms) · {origin} · {count} files"
            ));
        }
        rows.push(row);
    }
    if rows.is_empty() {
        rows.push("No matching saved runs".into());
    }
    if unreadable > 0 {
        rows.push(format!("Skipped {unreadable} unreadable headers"));
    }
    Ok(rows.join("\n"))
}

type Runs = Vec<(SystemTime, u64, PathBuf)>;

fn retained(path: &Path, all: bool) -> Result<(Runs, usize)> {
    let mut kept = Vec::new();
    let mut bytes = 0;
    let mut removed = 0;
    for (t, n, p) in saved(path)? {
        if all || t.elapsed().unwrap_or_default() >= EXPIRY || n > MAX_BYTES - bytes {
            if let Err(e) = fs::remove_file(&p)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(e.into());
            }
            removed += 1
        } else {
            bytes += n;
            kept.push((t, n, p));
        }
    }
    Ok((kept, removed))
}

fn prune(path: &Path, all: bool) -> Result<usize> {
    Ok(retained(path, all)?.1)
}

pub(crate) fn workspaces(base: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    if !base.try_exists()? || !regular(&base.symlink_metadata()?) {
        return Ok(dirs);
    }
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.as_encoded_bytes();
        if name.len() != 16
            || !name.iter().all(u8::is_ascii_hexdigit)
            || !entry.file_type()?.is_dir()
            || !regular(&entry.metadata()?)
        {
            continue;
        }
        dirs.push(entry.path());
    }
    Ok(dirs)
}

pub(crate) fn cleanup() -> Result<String> {
    let mut removed = 0;
    for workspace in workspaces(&replay_root()?)? {
        let folder = workspace.join("runs");
        if !folder.is_dir() || !regular(&folder.symlink_metadata()?) {
            continue;
        }
        for (time, _, file) in saved(&folder)? {
            if time.elapsed().unwrap_or_default() < EXPIRY {
                continue;
            }
            match fs::remove_file(file) {
                Ok(()) => removed += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(format!("Removed {removed} expired replays"))
}

pub(crate) fn maintain() -> Result<()> {
    let base = replay_root()?;
    let persistent = env::var_os("YE_SESSION_HOME").is_none();
    for workspace in workspaces(&base)? {
        if persistent && workspace.join("memory.json").is_file() {
            crate::memory::migrate(&workspace)?;
        }
        let folder = workspace.join("runs");
        if !folder.is_dir() || !regular(&folder.symlink_metadata()?) {
            continue;
        }
        let (runs, _) = retained(&folder, false)?;
        let marker = folder.join(".protected-v1");
        let since = || {
            marker
                .symlink_metadata()
                .ok()
                .filter(|m| regular(m) && m.is_file())
                .and_then(|m| m.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH)
        };
        if runs.first().is_none_or(|(t, _, _)| *t < since()) {
            continue;
        }
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(folder.join(".migration.lock"))?;
        lock.lock()?;
        let cutoff = since();
        let stamp = tempfile::NamedTempFile::new_in(&folder)?;
        for (time, len, file) in saved(&folder)? {
            if time < cutoff {
                break;
            }
            if len <= MAX_BYTES && time.elapsed().unwrap_or_default() < EXPIRY {
                migrate(&file, len, time)?;
            }
        }
        stamp.persist(marker)?;
    }
    if persistent && base.join("kits").is_dir() {
        crate::creation::migrate_kits()?;
    }
    Ok(())
}

pub fn purge(memory: bool, kits: bool) -> Result<String> {
    check_folder(&dir()?)?;
    for name in ["checks", "cursors"] {
        let path = dir()?.join(name);
        if path.is_dir() && regular(&path.symlink_metadata()?) {
            for entry in fs::read_dir(&path)? {
                let file = entry?;
                if file.file_type()?.is_file()
                    && file.path().extension().is_some_and(|s| s == "json")
                {
                    fs::remove_file(file.path())?;
                }
            }
        }
    }
    match fs::remove_file(dir()?.join("structure.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut status = format!("Removed {} saved runs", prune(&dir()?.join("runs"), true)?);
    if memory {
        status += &format!(
            " · {} workspace memory files",
            usize::from(crate::memory::purge()?)
        );
    }
    if kits {
        status += &format!(" · {} saved kits", crate::creation::purge_kits()?);
    }
    Ok(status)
}
pub fn save(log: &Log) -> Result<String> {
    ensure!(
        !sensitive(&log.out)
            && !sensitive(&log.err)
            && !log
                .command
                .as_ref()
                .is_some_and(|c| sensitive(c.argv.join(" "))),
        "possible credential detected, replay skipped"
    );
    let path = dir()?.join("runs");
    check_folder(&path)?;
    create(&path)?;
    let mut f = tempfile::Builder::new()
        .prefix("tmp-")
        .rand_bytes(12)
        .tempfile_in(&path)?;
    let id = f
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .replace("tmp-", "y-");
    ensure!(is_id(&id), "invalid generated ID");
    let file = path.join(&id);
    let mut data = serde_json::to_vec(&(log, log.out.len()))?;
    data.push(b'\n');
    data.extend_from_slice(&log.out);
    data.extend_from_slice(&log.err);
    write_protected(f.as_file_mut(), &file, &data, SystemTime::now())?;
    f.persist_noclobber(file)?;
    prune(&path, false)?;
    Ok(id)
}
pub struct Saved {
    pub log: Log,
    pub reader: Cursor<Vec<u8>>,
    pub recorded: SystemTime,
    pub stdout: u64,
    pub stderr: u64,
}

fn write_protected(out: &mut fs::File, file: &Path, data: &[u8], time: SystemTime) -> Result<()> {
    let timestamp = time
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_secs()
        .to_le_bytes();
    let sealed = protection::transform(file, &[&timestamp[..], data].concat(), true)?;
    out.write_all(protection::MAGIC)?;
    out.write_all(&u32::try_from(sealed.len())?.to_le_bytes())?;
    out.write_all(&sealed)?;
    out.set_modified(time)?;
    Ok(())
}

fn migrate(file: &Path, len: u64, time: SystemTime) -> Result<()> {
    let mut input = fs::File::open(file)?;
    let mut prefix = [0; 2];
    if input.read(&mut prefix)? != 2 || &prefix != b"[{" {
        return Ok(());
    }
    let mut data = prefix.to_vec();
    input.take(len).read_to_end(&mut data)?;
    if data.len() as u64 != len || header(&data).is_err() {
        return Ok(());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(file.parent().context("missing run directory")?)?;
    write_protected(tmp.as_file_mut(), file, &data, time)?;
    let meta = file.symlink_metadata()?;
    ensure!(
        meta.is_file() && regular(&meta) && meta.len() == len && meta.modified()? == time,
        "run changed during migration"
    );
    tmp.persist(file)?;
    Ok(())
}

fn header(data: &[u8]) -> Result<(Log, usize, u64, u64)> {
    let end = data
        .iter()
        .take(4096)
        .position(|&b| b == b'\n')
        .context("missing run header")?;
    let (log, stdout): (Log, u64) = serde_json::from_slice(&data[..end])?;
    let stderr = (data.len() as u64)
        .checked_sub((end + 1) as u64)
        .and_then(|n| n.checked_sub(stdout))
        .context("incomplete run file")?;
    ensure!(
        log.stderr_len.is_none_or(|expected| expected == stderr),
        "invalid run file length"
    );
    Ok((log, end + 1, stdout, stderr))
}

fn read_header(file: &Path, len: u64) -> Result<Saved> {
    ensure!(len <= MAX_BYTES, "oversized replay");
    let recorded = file.metadata()?.modified()?;
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(len + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == len, "run changed during read");
    let encoded = bytes
        .strip_prefix(protection::MAGIC)
        .context("unprotected replay")?;
    let (size, body) = encoded.split_at_checked(4).context("invalid replay size")?;
    ensure!(
        u32::from_le_bytes(size.try_into()?) as usize == body.len(),
        "invalid replay size"
    );
    let data = protection::transform(file, body, false)?;
    let (time, payload) = data.split_at_checked(8).context("invalid replay")?;
    let created = SystemTime::UNIX_EPOCH
        .checked_add(Duration::from_secs(u64::from_le_bytes(time.try_into()?)))
        .context("invalid run time")?;
    ensure!(
        created.elapsed().unwrap_or_default() < EXPIRY,
        "expired replay"
    );
    let (log, offset, stdout, stderr) = header(payload)?;
    let mut reader = Cursor::new(data);
    reader.set_position((offset + 8) as u64);
    Ok(Saved {
        log,
        reader,
        recorded,
        stdout,
        stderr,
    })
}

pub fn open(id: &str) -> Result<Saved> {
    ensure!(is_id(id), "expected a saved run ID");
    let path = dir()?.join("runs");
    prune(&path, false)?;
    let file = path.join(id);
    let m = fs::symlink_metadata(&file)
        .with_context(|| format!("{id} unavailable in this workspace (expired or unknown)"))?;
    ensure!(
        m.is_file() && regular(&m) && m.len() <= MAX_BYTES,
        "invalid log"
    );
    read_header(&file, m.len())
}

#[derive(Serialize, Deserialize)]
struct Event {
    op: String,
    ms: u128,
    code: i32,
    bytes: u64,
    returned: usize,
    truncated: bool,
    replay: bool,
    #[serde(default)]
    comparable: Option<bool>,
    #[serde(default)]
    filter_us: Option<u128>,
    #[serde(default, skip_serializing_if = "reuse::Source::unknown")]
    source: reuse::Source,
}
pub const MENU_STATS: &str = "YE_MENU_STATS";

fn session_metrics(dir: Option<&Path>) -> Option<PathBuf> {
    dir.filter(|dir| dir.is_absolute() && dir.is_dir())
        .and_then(|dir| workspace_dir(dir).ok())
        .map(|path| path.with_extension("jsonl"))
}

pub fn track(
    op: &str,
    report: &Report,
    returned: usize,
    elapsed: Duration,
    filter_us: Option<u128>,
) {
    let workspace = tracking_dir()
        .ok()
        .flatten()
        .filter(|path| path.is_dir() || create(path).is_ok())
        .map(|path| path.join("metrics.jsonl"));
    let session = session_metrics(env::var_os(MENU_STATS).as_deref().map(Path::new));
    if session.is_none() && workspace.is_none() {
        return;
    }
    let returned = if report.passthrough {
        report.captured as usize
    } else {
        returned
    };
    let comparable =
        !report.capture.incomplete && (report.captured != 0 || report.filter_started.is_some());
    let e = Event {
        op: op.into(),
        ms: elapsed.as_millis(),
        code: report.code,
        bytes: report.captured,
        returned,
        truncated: report.truncated,
        replay: matches!(op, "last" | "errors") && report.run.is_some(),
        comparable: Some(comparable),
        filter_us,
        source: if comparable && report.captured != returned as u64 {
            reuse::Source::current()
        } else {
            reuse::Source::default()
        },
    };
    let line = format!("{}\n", serde_json::to_string(&e).unwrap());
    for file in workspace.into_iter().chain(session) {
        if file.metadata().is_ok_and(|m| m.len() > 8 * 1024 * 1024) {
            continue;
        }
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(file) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

pub const BYTES_PER_TOKEN: u64 = 4;

#[derive(Default)]
pub struct Projection {
    pub total: i128,
    pub extra: i128,
    pub changes: usize,
    pub calls: u64,
    pub workspaces: usize,
}

#[derive(Default)]
pub struct Statistics {
    pub workspaces: Option<usize>,
    pub status: &'static str,
    pub personalization: &'static str,
    pub commands: usize,
    pub ms: u128,
    pub failures: usize,
    pub cuts: usize,
    pub replays: usize,
    pub bytes: u64,
    pub returned: usize,
    pub tokens_used: u64,
    pub tokens_saved: i128,
    pub tokens_reused: i128,
    pub changed: usize,
    pub matched: usize,
    pub projection: Option<Projection>,
    pub comparable: usize,
    pub expanded: usize,
    pub filter_us: u128,
    pub timed: usize,
    pub fallbacks: usize,
    pub counts: Vec<(String, usize)>,
    pub full: bool,
}

impl Statistics {
    pub fn cumulative(&self) -> Option<i128> {
        (self.matched > 0).then_some(self.tokens_saved + self.tokens_reused)
    }

    pub fn reuse_summary(&self) -> String {
        let coverage = format!(
            "Codex matched {}/{} changed captures",
            self.matched, self.changed
        );
        match self.cumulative() {
            Some(total) => format!(
                "~{total} cumulative tokens saved · ~{} from reuse including cached input · {coverage}",
                self.tokens_reused
            ),
            None => format!("Cumulative savings unavailable · {coverage}"),
        }
    }
}

pub fn global_stats(mode: Option<Mode>) -> Result<String> {
    let marker = base_dir()?.join("tracking-default");
    match mode {
        Some(Mode::On) => put_json(&marker, &true, true)?,
        Some(Mode::Off) if marker.try_exists()? => fs::remove_file(&marker)?,
        Some(Mode::Reset) => {
            anyhow::bail!("Use ye stats reset in the workspace to clear its totals")
        }
        _ => (),
    }
    let state = if marker.is_file() { "on" } else { "off" };
    Ok(format!(
        "Default tracking {state} · workspace settings take priority"
    ))
}

pub(crate) fn tracking_default() -> Result<bool> {
    Ok(base_dir()?.join("tracking-default").is_file())
}

fn tracking_dir() -> Result<Option<PathBuf>> {
    let base = base_dir()?;
    let path = workspace_dir(&base)?;
    let enabled = !path.join("tracking-disabled").try_exists()?
        && (path.join("enabled").is_file() || base.join("tracking-default").is_file());
    Ok(enabled.then_some(path))
}

pub(crate) fn tracking_enabled() -> Result<bool> {
    Ok(tracking_dir()?.is_some())
}

pub(crate) fn set_tracking(on: bool) -> Result<()> {
    let path = workspace_dir(&base_dir()?)?;
    let (marker, previous) = if on {
        ("enabled", "tracking-disabled")
    } else {
        ("tracking-disabled", "enabled")
    };
    create(&path)?;
    fs::write(path.join(marker), [])?;
    let previous = path.join(previous);
    if previous.try_exists()? {
        fs::remove_file(previous)?;
    }
    Ok(())
}

pub fn statistics(mode: Option<Mode>, session: Option<&Path>) -> Result<Statistics> {
    workspace_statistics(mode, session, false)
}

pub fn workspace_statistics(
    mode: Option<Mode>,
    session: Option<&Path>,
    estimate_history: bool,
) -> Result<Statistics> {
    if let Some(mode) = mode
        && !env::var_os("YE_NO_STORE").is_some_and(|v| v == "1")
    {
        crate::impact::control(mode)?;
    }
    let path = workspace_dir(&base_dir()?)?;
    let workspace = path.join("metrics.jsonl");
    let session = session_metrics(session);
    match mode {
        Some(Mode::On) => set_tracking(true)?,
        Some(Mode::Off) => set_tracking(false)?,
        Some(Mode::Reset) => {
            if (session.is_none() || tracking_enabled()?) && workspace.exists() {
                fs::remove_file(&workspace)?;
            }
            if let Some(file) = &session
                && file.exists()
            {
                fs::remove_file(file)?;
            }
        }
        None => (),
    }
    let (file, status) = match (tracking_enabled()?, session) {
        (true, Some(_)) => (workspace, "on · workspace"),
        (true, None) => (workspace, "on"),
        (false, Some(file)) => (file, "on · this session"),
        (false, None) => (workspace, "off · enable with ye stats on"),
    };
    collect_statistics(
        vec![file],
        estimate_history,
        Statistics {
            status,
            personalization: crate::impact::Profile::load().status(),
            ..Statistics::default()
        },
    )
}

pub fn all_statistics(estimate_history: bool) -> Result<Statistics> {
    let base = base_dir()?;
    let mut files = Vec::new();
    if base.try_exists()? {
        for entry in fs::read_dir(base)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.len() != 16
                || !name.bytes().all(|b| b.is_ascii_hexdigit())
                || !entry.file_type()?.is_dir()
            {
                continue;
            }
            let file = entry.path().join("metrics.jsonl");
            if file.try_exists()? && file.symlink_metadata()?.is_file() {
                files.push(file);
            }
        }
    }
    let workspaces = Some(files.len());
    collect_statistics(
        files,
        estimate_history,
        Statistics {
            workspaces,
            ..Statistics::default()
        },
    )
}

fn collect_statistics(
    files: Vec<PathBuf>,
    estimate_history: bool,
    mut stats: Statistics,
) -> Result<Statistics> {
    let mut counts = BTreeMap::<String, usize>::new();
    let mut saved = 0i128;
    let mut reuse = reuse::Tracker::default();
    for file in files {
        if !file.try_exists()? {
            continue;
        }
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "invalid stats path");
        stats.full |= metadata.len() > 8 * 1024 * 1024;
        let mut older = reuse::Change::default();
        for line in BufReader::new(fs::File::open(&file)?).lines() {
            let Ok(e) = serde_json::from_str::<Event>(&line?) else {
                continue;
            };
            stats.commands += 1;
            stats.ms += e.ms;
            stats.bytes += e.bytes;
            if e.comparable.unwrap_or(e.bytes != 0) {
                let delta = i128::from(e.bytes) - e.returned as i128;
                saved += delta;
                stats.comparable += 1;
                stats.expanded += usize::from(delta < 0);
                if delta != 0 {
                    stats.changed += 1;
                    reuse.add(e.source, delta, &mut older);
                }
            }
            if let Some(us) = e.filter_us {
                stats.filter_us += us;
                stats.timed += 1;
            }
            stats.returned += e.returned;
            stats.cuts += e.truncated as usize;
            stats.replays += e.replay as usize;
            stats.failures += (e.code != 0) as usize;
            *counts.entry(e.op).or_default() += 1;
        }
        if estimate_history {
            reuse.history.include(&file, &metadata, older);
        }
    }
    stats.tokens_used = stats.returned as u64 / BYTES_PER_TOKEN;
    stats.tokens_saved = saved / i128::from(BYTES_PER_TOKEN);
    let (matched, reused) = reuse.measure();
    stats.matched = matched;
    stats.tokens_reused = reused / i128::from(BYTES_PER_TOKEN);
    if estimate_history {
        stats.projection = Some(reuse.history.summary(saved + reused));
    }
    stats.fallbacks = counts.get("fallback").copied().unwrap_or_default();
    stats.counts = counts.into_iter().collect();
    stats.counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    Ok(stats)
}

pub fn stats(mode: Option<Mode>, estimate_history: bool) -> Result<String> {
    let s = workspace_statistics(
        mode,
        env::var_os(MENU_STATS).as_deref().map(Path::new),
        estimate_history,
    )?;
    Ok(format_stats(s))
}

pub fn format_stats(s: Statistics) -> String {
    let heading = match s.workspaces {
        Some(n) => format!("All workspaces · {n} with saved statistics"),
        None => format!("Tracking {}", s.status),
    };
    let mut text = format!(
        "{heading}\n{} commands · {} ms · {} nonzero · {} truncated · {} replays\n\
         {} captured bytes · {} rendered bytes · {} native fallbacks\n\
         Ye output · ~{} tokens used · ~{} tokens saved net ({BYTES_PER_TOKEN} bytes/token)\n\
         {}\n\
         {} comparable captures · {} expanded · {} µs filtering across {} timed commands",
        s.commands,
        s.ms,
        s.failures,
        s.cuts,
        s.replays,
        s.bytes,
        s.returned,
        s.fallbacks,
        s.tokens_used,
        s.tokens_saved,
        s.reuse_summary(),
        s.comparable,
        s.expanded,
        s.filter_us,
        s.timed
    );
    if let Some(p) = s.projection {
        if p.calls > 0 {
            text += &format!(
                "\n~{} projected total tokens saved · ~{} extra from older context reuse\n\
                 {} older changes estimated using average reuse from {} Ye calls in {} workspaces · includes cached input",
                p.total, p.extra, p.changes, p.calls, p.workspaces
            );
        } else {
            text += &format!(
                "\nHistory estimate unavailable · need older changes and {} Codex calls using Ye per workspace",
                crate::impact::MIN_RUNS
            );
        }
    }
    for (op, n) in s.counts {
        text += &format!("\n{op} {n}")
    }
    if s.full {
        text += if s.workspaces.is_some() {
            "\nSome workspace logs are full"
        } else {
            "\nMetrics full · ye stats reset"
        }
    }
    if s.workspaces.is_none() {
        text += &format!("\nSwitch estimates · {}", s.personalization);
    }
    text
}
