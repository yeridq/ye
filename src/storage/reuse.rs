mod history;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

fn fingerprint(value: &str) -> u64 {
    u64::from_le_bytes(Sha256::digest(value.as_bytes())[..8].try_into().unwrap())
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Source {
    #[default]
    Unknown,
    Local,
    Codex {
        thread: u64,
        call: u64,
    },
}

impl Source {
    pub(super) fn unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }

    pub(super) fn current() -> Self {
        let thread = env::var("CODEX_THREAD_ID")
            .or_else(|_| env::var("CODEX_SESSION_ID"))
            .unwrap_or_default();
        let call = env::var("CODEX_TOOL_CALL_ID").unwrap_or_default();
        if thread.is_empty() || call.is_empty() {
            Self::Local
        } else {
            Self::Codex {
                thread: fingerprint(&thread),
                call: fingerprint(&call),
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Change {
    bytes: i128,
    captures: usize,
}

type Calls = HashMap<u64, Change>;

#[derive(Default)]
pub(super) struct Tracker {
    threads: HashMap<u64, Calls>,
    pub(super) history: history::History,
}

impl Tracker {
    pub(super) fn add(&mut self, source: Source, bytes: i128, older: &mut Change) {
        let change = match source {
            Source::Codex { thread, call } => self
                .threads
                .entry(thread)
                .or_default()
                .entry(call)
                .or_default(),
            Source::Unknown => older,
            Source::Local => return,
        };
        change.bytes += bytes;
        change.captures += 1;
    }

    pub(super) fn measure(&mut self) -> (usize, i128) {
        let mut total = (0, 0);
        let project = self.history.enabled();
        if self.threads.is_empty() && !project {
            return total;
        }
        let Some(home) = env::var_os("CODEX_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| env::home_dir().map(|dir| dir.join(".codex")))
            .filter(|path| path.is_absolute())
        else {
            return total;
        };
        let mut visited = HashSet::new();
        for dir in ["sessions", "archived_sessions"] {
            let root = home.join(dir);
            if !root
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir() && super::regular(&m))
            {
                continue;
            }
            let files = ignore::WalkBuilder::new(root)
                .standard_filters(false)
                .max_depth(Some(4))
                .build();
            for entry in files.flatten() {
                let path = entry.path();
                let Some(thread) = rollout_thread(path) else {
                    continue;
                };
                let linked = self.threads.contains_key(&thread);
                if !linked && !project {
                    continue;
                }
                let Ok(meta) = path.symlink_metadata() else {
                    continue;
                };
                if !meta.is_file()
                    || !super::regular(&meta)
                    || (!linked && !self.history.overlaps(&meta))
                    || !visited.insert(thread)
                {
                    continue;
                }
                let Ok(file) = fs::File::open(path) else {
                    continue;
                };
                let calls = self.threads.remove(&thread).unwrap_or_default();
                let reader = BufReader::with_capacity(128 * 1024, file);
                if let Ok((matched, bytes)) = measure(reader, thread, calls, &mut self.history) {
                    total.0 += matched;
                    total.1 += bytes;
                }
                self.history.reset();
                if self.threads.is_empty() && !project {
                    return total;
                }
            }
        }
        total
    }
}

fn rollout_thread(path: &Path) -> Option<u64> {
    let name = path
        .file_name()?
        .to_str()?
        .strip_prefix("rollout-")?
        .strip_suffix(".jsonl")?;
    let (_, id) = name.split_at_checked(20)?;
    Some(fingerprint(id))
}

#[derive(Deserialize)]
struct Record<'a> {
    r#type: &'a str,
    #[serde(borrow)]
    payload: Payload<'a>,
}

#[derive(Deserialize)]
struct Payload<'a> {
    r#type: Option<&'a str>,
    thread_id: Option<&'a str>,
    response_id: Option<&'a str>,
    usage: Option<Usage>,
    call_id: Option<&'a str>,
    item: Option<Item<'a>>,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: u64,
}

#[derive(Deserialize)]
struct Item<'a> {
    r#type: &'a str,
    id: &'a str,
}

fn measure(
    mut reader: impl BufRead,
    thread: u64,
    mut calls: Calls,
    history: &mut history::History,
) -> io::Result<(usize, i128)> {
    let mut seen = HashSet::new();
    let mut pending = Change::default();
    let (mut previous, mut active, mut matched, mut reused) = (0, 0, 0, 0);
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader
            .by_ref()
            .take(2 * 1024 * 1024)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if !line.ends_with(b"\n") {
            reader.skip_until(b'\n')?;
            history.reset();
            active = 0;
            pending = Change::default();
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Record>(&line) else {
            continue;
        };
        let p = record.payload;
        if p.thread_id.is_some_and(|id| fingerprint(id) != thread) {
            continue;
        }
        let call = match (record.r#type, p.r#type) {
            ("compacted", _) | ("event_msg", Some("context_compacted" | "thread_rolled_back")) => {
                history.reset();
                active = 0;
                pending = Change::default();
                previous = 0;
                None
            }
            ("token_usage_record", _) => {
                let Some(usage) = p.usage else { continue };
                if usage.input_tokens == 0
                    || p.response_id
                        .is_some_and(|id| !seen.insert(("response", fingerprint(id))))
                {
                    continue;
                }
                if usage.input_tokens < previous {
                    history.reset();
                    active = 0;
                }
                history.request();
                previous = usage.input_tokens;
                reused += active;
                active += pending.bytes;
                matched += pending.captures;
                pending = Change::default();
                None
            }
            ("event_msg", Some("item_completed")) => p
                .item
                .filter(|item| item.r#type == "CommandExecution")
                .map(|item| {
                    if history.enabled() && seen.insert(("command", fingerprint(item.id))) {
                        history.command(&line);
                    }
                    item.id
                }),
            ("response_item", Some("function_call_output" | "custom_tool_call_output")) => {
                p.call_id
            }
            _ => None,
        };
        if let Some(change) = call.and_then(|id| calls.remove(&fingerprint(id))) {
            pending.bytes += change.bytes;
            pending.captures += change.captures;
        }
        if !history.enabled() && calls.is_empty() && pending.captures == 0 && active == 0 {
            break;
        }
    }
    Ok((matched, reused))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuse_keeps_signed_changes_and_stops_if_input_shrinks() {
        let mut tracker = Tracker::default();
        for bytes in [-120, 40] {
            tracker.add(
                Source::Codex {
                    thread: 7,
                    call: fingerprint("batch"),
                },
                bytes,
                &mut Change::default(),
            );
        }
        let rows = br#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"batch"}}
{"type":"token_usage_record","payload":{"usage":{"input_tokens":100}}}
{"type":"token_usage_record","payload":{"usage":{"input_tokens":200}}}
{"type":"token_usage_record","payload":{"usage":{"input_tokens":300}}}
{"type":"token_usage_record","payload":{"usage":{"input_tokens":50}}}
{"type":"token_usage_record","payload":{"usage":{"input_tokens":500}}}
"#;
        let calls = tracker.threads.remove(&7).unwrap();
        assert_eq!(
            measure(&rows[..], 7, calls, &mut tracker.history).unwrap(),
            (2, -160)
        );
    }
}
