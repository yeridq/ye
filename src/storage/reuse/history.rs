use super::Change;
use crate::storage::{BYTES_PER_TOKEN, Projection, workspace_key};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::Metadata,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Default)]
struct Workspace {
    older: Change,
    start: u128,
    end: u128,
    calls: u64,
    repeats: u64,
    pending: u64,
    active: u64,
}

#[derive(Default)]
pub(in crate::storage) struct History {
    workspaces: HashMap<String, Workspace>,
    last_dir: Option<(String, PathBuf)>,
}

fn millis(time: SystemTime) -> Option<u128> {
    Some(
        time.duration_since(SystemTime::UNIX_EPOCH)
            .ok()?
            .as_millis(),
    )
}

impl History {
    pub(in crate::storage) fn include(&mut self, file: &Path, meta: &Metadata, older: Change) {
        if older.captures == 0 || !file.ends_with("metrics.jsonl") {
            return;
        }
        let Some(key) = file
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
        else {
            return;
        };
        let Some(end) = meta.modified().ok().and_then(millis) else {
            return;
        };
        self.workspaces.insert(
            key.to_owned(),
            Workspace {
                older,
                start: meta.created().ok().and_then(millis).unwrap_or_default(),
                end,
                ..Workspace::default()
            },
        );
    }

    pub(super) fn enabled(&self) -> bool {
        !self.workspaces.is_empty()
    }

    pub(super) fn overlaps(&self, meta: &Metadata) -> bool {
        let Some(end) = meta.modified().ok().and_then(millis) else {
            return false;
        };
        self.workspaces.values().any(|w| w.start <= end)
    }

    pub(super) fn command(&mut self, line: &[u8]) {
        let Ok(Execution { payload }) = serde_json::from_slice(line) else {
            return;
        };
        if !uses_ye(&payload.item.command) {
            return;
        }
        let cwd = payload.item.cwd;
        let dir = match &self.last_dir {
            Some((previous, path)) if previous == &cwd => path,
            _ => {
                let Some(path) = working_dir(&cwd) else {
                    return;
                };
                &self.last_dir.insert((cwd, path)).1
            }
        };
        for key in dir.ancestors().map(workspace_key) {
            if let Some(w) = self.workspaces.get_mut(&key) {
                if payload.completed_at_ms >= w.start && payload.started_at_ms <= w.end {
                    w.pending += 1;
                }
                break;
            }
        }
    }

    pub(super) fn request(&mut self) {
        for w in self.workspaces.values_mut() {
            w.repeats += w.active;
            w.calls += w.pending;
            w.active += std::mem::take(&mut w.pending);
        }
    }

    pub(super) fn reset(&mut self) {
        for w in self.workspaces.values_mut() {
            w.pending = 0;
            w.active = 0;
        }
    }

    pub(in crate::storage) fn summary(&self, measured: i128) -> Projection {
        let (mut projected, mut calls, mut workspaces, mut changes) = (0, 0, 0, 0);
        for w in self
            .workspaces
            .values()
            .filter(|w| w.calls >= crate::impact::MIN_RUNS)
        {
            projected += w.older.bytes * i128::from(w.repeats) / i128::from(w.calls);
            calls += w.calls;
            workspaces += 1;
            changes += w.older.captures;
        }
        let unit = i128::from(BYTES_PER_TOKEN);
        Projection {
            total: (measured + projected) / unit,
            extra: projected / unit,
            changes,
            calls,
            workspaces,
        }
    }
}

#[derive(Deserialize)]
struct Execution {
    payload: Completion,
}

#[derive(Deserialize)]
struct Completion {
    started_at_ms: u128,
    completed_at_ms: u128,
    item: Command,
}

#[derive(Deserialize)]
struct Command {
    command: Vec<String>,
    cwd: String,
}

fn working_dir(value: &str) -> Option<PathBuf> {
    let path = if value.starts_with("file:") {
        url::Url::parse(value).ok()?.to_file_path().ok()?
    } else {
        PathBuf::from(value)
    };
    if !path.is_absolute() {
        return None;
    }
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next() {
        use std::path::Prefix;
        if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
            if let Ok(resolved) = path.canonicalize() {
                return Some(resolved);
            }
            if matches!(prefix.kind(), Prefix::Disk(_)) {
                return Some(PathBuf::from(format!(r"\\?\{}", path.display())));
            }
        }
    }
    Some(path)
}

fn uses_ye(command: &[String]) -> bool {
    let Some(first) = command.first() else {
        return false;
    };
    if Path::new(first)
        .file_stem()
        .is_some_and(|s| s.eq_ignore_ascii_case("ye"))
    {
        return !command.iter().any(|arg| arg == "--no-store");
    }
    command.last().is_some_and(|script| {
        script.split([';', '|', '&', '\n']).any(|part| {
            let mut words = part.split_whitespace();
            matches!(words.next(), Some("ye" | "ye.exe"))
                && !words
                    .any(|word| matches!(word, "--no-store" | "stats" | "settings" | "switches"))
        })
    })
}
