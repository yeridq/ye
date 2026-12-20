use sad_chrono::{DateTime, Local};
use serde_json::Value;
use std::{
    env, fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

const LIMIT: u64 = 256 * 1024;
const AGE_MS: u64 = 300_000;

fn rollout(thread: &str) -> Option<fs::File> {
    if thread.len() != 36
        || thread.as_bytes()[14] != b'7'
        || !thread.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
    {
        return None;
    }
    let ms = i64::from_str_radix(&thread[..13].replace('-', ""), 16).ok()?;
    let date = DateTime::from_timestamp_millis(ms)?.with_timezone(&Local);
    let home = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|p| p.join(".codex")))?;
    if !home.is_absolute() {
        return None;
    }
    let dir = home
        .join("sessions")
        .join(date.format("%Y/%m/%d").to_string());
    for path in dir.ancestors().take(4) {
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_dir() || !super::regular(&meta) {
            return None;
        }
    }
    let suffix = format!("-{thread}.jsonl");
    let entry = fs::read_dir(dir).ok()?.flatten().find(|e| {
        e.file_name().to_str().is_some_and(|s| {
            s.len() == 27 + suffix.len() && s.starts_with("rollout-") && s.ends_with(&suffix)
        })
    })?;
    let meta = entry.path().symlink_metadata().ok()?;
    if !meta.is_file() || !super::regular(&meta) {
        return None;
    }
    fs::File::open(entry.path()).ok()
}

fn visible(text: &str) -> String {
    if text.starts_with('{')
        && text.contains("\"chunk_id\"")
        && let Ok(obj) = serde_json::from_str::<Value>(text)
        && obj["exit_code"] == 0
        && let Some(out) = obj["output"].as_str()
    {
        return out.to_owned();
    }
    text.to_owned()
}

fn displayed<'a>(out: &'a str, shown: &[String]) -> &'a str {
    let mut longest = 0;
    for text in shown {
        let mut lines = text.lines();
        if text.starts_with("Warning: truncated output") {
            lines.next();
            if lines
                .clone()
                .next()
                .is_some_and(|s| s.starts_with("Total output lines:"))
            {
                lines.next();
            }
            if lines.clone().next() == Some("") {
                lines.next();
            }
        }
        let mut len = 0;
        for (line, actual) in out.split_inclusive('\n').zip(lines) {
            if line.trim_end_matches(['\r', '\n']) != actual {
                break;
            }
            len += line.len();
        }
        longest = longest.max(len);
    }
    &out[..longest]
}

pub(crate) fn visit(mut accept: impl FnMut(&str, &str, bool)) -> Option<()> {
    let thread = env::var("CODEX_THREAD_ID")
        .or_else(|_| env::var("CODEX_SESSION_ID"))
        .ok()?;
    let call = env::var("CODEX_TOOL_CALL_ID").ok()?;
    if call.is_empty() {
        return None;
    }
    let mut file = rollout(&thread)?;
    let size = file.metadata().ok()?.len();
    let start = size.saturating_sub(LIMIT);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::with_capacity((size - start) as usize);
    file.take(size - start).read_to_end(&mut bytes).ok()?;
    if !bytes.ends_with(b"\n") {
        return None;
    }
    let cwd = env::current_dir().ok()?;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    let mut turn = None;
    let mut visible_text = Vec::new();
    let mut previous = u64::MAX;
    let skip = if start == 0 {
        0
    } else {
        bytes.iter().position(|&b| b == b'\n')? + 1
    };
    for line in bytes[skip..].rsplit(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let row = serde_json::from_slice::<Value>(line).ok()?;
        let p = &row["payload"];
        let kind = p["type"].as_str().unwrap_or_default();
        match (row["type"].as_str()?, kind) {
            ("compacted", _)
            | (
                "event_msg",
                "context_compacted" | "task_started" | "task_complete" | "thread_rolled_back"
                | "turn_aborted" | "user_message",
            ) => break,
            ("response_item", "message") if p["role"] == "user" => break,
            ("token_usage_record", _) => {
                let id = p["turn_id"].as_str()?;
                let input = p["usage"]["input_tokens"].as_u64()?;
                if p["thread_id"] != thread
                    || input > previous
                    || input == 0
                    || id.is_empty()
                    || turn.as_deref().is_some_and(|t| t != id)
                {
                    break;
                }
                previous = input;
                turn.get_or_insert_with(|| id.to_owned());
                visible_text.clear();
            }
            ("response_item", "custom_tool_call_output" | "function_call_output")
                if turn.is_some() =>
            {
                visible_text.clear();
                if let Some(text) = p["output"].as_str() {
                    visible_text.push(visible(text));
                } else if let Some(parts) = p["output"].as_array() {
                    visible_text.extend(
                        parts
                            .iter()
                            .filter(|v| v["type"] == "input_text")
                            .filter_map(|v| v["text"].as_str())
                            .map(visible),
                    );
                }
            }
            ("event_msg", "item_completed") if !visible_text.is_empty() => {
                let item = &p["item"];
                if item["type"] != "CommandExecution" || item["id"] == call {
                    continue;
                }
                let time = p["completed_at_ms"].as_u64()?;
                if now.checked_sub(time)? > AGE_MS
                    || p["thread_id"] != thread
                    || p["turn_id"].as_str() != turn.as_deref()
                {
                    break;
                }
                let dir = item["cwd"].as_str()?;
                if item["status"] != "completed"
                    || item["exit_code"] != 0
                    || !(Path::new(dir) == cwd
                        || url::Url::parse(dir)
                            .ok()
                            .and_then(|v| v.to_file_path().ok())
                            .as_ref()
                            == Some(&cwd))
                {
                    continue;
                }
                let script = item["command"].as_array()?.last()?.as_str()?;
                let out = item["aggregated_output"].as_str()?;
                if !script.contains("--no-store") {
                    let prefix = displayed(out, &visible_text);
                    accept(script, prefix, prefix.len() == out.len());
                }
            }
            _ => {}
        }
    }
    Some(())
}
