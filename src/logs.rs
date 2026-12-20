use crate::{
    Report,
    cli::{Cli, Stream},
    diagnostics, replay, storage,
};
use anyhow::{Context, Result, ensure};
use clap::Args;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Args)]
pub struct Logs {
    #[arg(
        long,
        conflicts_with = "limit",
        help = "Count a JSON field, event, state or error message"
    )]
    group_by: Option<String>,
    #[arg(long,requires="group_by",value_parser=clap::value_parser!(u32).range(1..))]
    top: Option<u32>,
    #[arg(
        default_value = "-",
        help = "Text or JSONL file, saved run ID or stdin"
    )]
    pub input: String,
    #[arg(
        long,
        conflicts_with = "input",
        help = "Inspect the latest captured run"
    )]
    pub last: bool,
    #[arg(
        long,
        visible_alias = "match",
        short = 'e',
        value_name = "REGEX",
        help = "Filter original lines before formatting"
    )]
    pattern: Option<String>,
    #[arg(long, short = 'i')]
    ignore_case: bool,
    #[arg(long, value_delimiter = ',', help = "Match one or more event names")]
    event: Vec<String>,
    #[arg(long, help = "Only failures and error messages")]
    errors: bool,
    #[arg(long, help = "Show state transitions and failures")]
    changes: bool,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Select JSON keys, including dotted paths"
    )]
    fields: Vec<String>,
    #[arg(long, visible_alias="tail",short='n',value_name="N",value_parser=clap::value_parser!(u32).range(1..=100000))]
    limit: Option<u32>,
    #[arg(
        long = "new",
        visible_alias = "since-last",
        conflicts_with = "last",
        help = "Read only complete lines added since the previous --new call"
    )]
    pub fresh: bool,
}

pub fn pattern(text: &str, ignore_case: bool, literal: bool) -> Result<Regex> {
    let source = if literal {
        regex::escape(text)
    } else {
        text.to_owned()
    };
    Ok(RegexBuilder::new(&source)
        .case_insensitive(ignore_case)
        .build()?)
}

pub fn reader(input: &str) -> Result<Box<dyn Read>> {
    if storage::is_id(input) {
        return Ok(replay::select(storage::open(input)?, Stream::Both)?.1);
    }
    if input == "-" {
        return Ok(Box::new(io::stdin()));
    }
    Ok(Box::new(
        File::open(input).with_context(|| input.to_owned())?,
    ))
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.').try_fold(value, |v, k| v.get(k))
}

fn string(value: &Value) -> String {
    if let Some(s) = value.as_str() {
        s.to_owned()
    } else {
        value.to_string()
    }
}

fn first<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| field(value, k).and_then(Value::as_str))
}

static COMPLETION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:\[[^]]+\]\s*)*(?:job[ :_-]+|run[ :_-]+|task[ :_-]+|build[ :_-]+)?(done|completed|finished|passed|succeeded|success|failed|fatal|cancelled|canceled|end|exited)\b").unwrap()
});
static EXIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bexit(?:ed)?(?:\s+with)?(?:[\s_-]*code)?[ =:]+(-?\d+)\b").unwrap()
});
static CLEAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:(?:0|no)\s+(?:errors?|failures?|failed)|(?:errors?|failures?|failed)\s*[:=]\s*(?:0|false))\b").unwrap()
});
static STATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:state|status|phase|stage)\s*[:=]\s*([\w.-]+)").unwrap());

#[derive(Default)]
pub struct Record {
    pub event: String,
    pub state: String,
    pub failed: bool,
    pub terminal: Option<i32>,
    pub start: bool,
    pub text: String,
    pub important: bool,
}

fn terminal(token: &str) -> Option<i32> {
    match token {
        "run_end" | "job_end" | "task_end" | "build_end" | "run_complete" | "job_complete"
        | "done" | "completed" | "finished" | "passed" | "succeeded" | "success" | "exited"
        | "end" => Some(0),
        "run_failed" | "job_failed" | "failed" | "failure" | "fatal" | "cancelled" | "canceled" => {
            Some(1)
        }
        _ => None,
    }
}

impl Record {
    pub fn parse(line: &str, fields: &[String]) -> Self {
        LogParser::default().parse_line(line, Some(fields))
    }
}

#[derive(Default)]
pub(crate) struct LogParser {
    state: Option<regex::CaptureLocations>,
    exit: Option<regex::CaptureLocations>,
    completion: Option<regex::CaptureLocations>,
}

fn capture<'a>(
    pattern: &Regex,
    locations: &mut Option<regex::CaptureLocations>,
    line: &'a str,
) -> Option<&'a str> {
    let slots = locations.get_or_insert_with(|| pattern.capture_locations());
    pattern.captures_read(slots, line)?;
    let (start, end) = slots.get(1)?;
    Some(&line[start..end])
}

impl LogParser {
    pub(crate) fn classify(&mut self, line: &str) -> (bool, bool) {
        let record = self.parse_line(line, None);
        (record.failed, record.important)
    }

    fn parse_line(&mut self, line: &str, fields: Option<&[String]>) -> Record {
        let clean = line.trim().trim_start_matches('\u{feff}');
        let json = clean.find('{').filter(|&pos| pos < 128).and_then(|pos| {
            serde_json::from_str::<Value>(&clean[pos..])
                .ok()
                .map(|v| (v, clean[..pos].trim()))
        });
        if let Some((v, prefix)) = json {
            let event = first(&v, &["event", "type", "kind", "name"]).unwrap_or(prefix);
            let state = first(
                &v,
                &[
                    "status",
                    "state",
                    "phase",
                    "stage",
                    "result.status",
                    "result.state",
                ],
            )
            .unwrap_or("");
            let level = first(&v, &["level", "severity"]).unwrap_or_default();
            let message = first(
                &v,
                &[
                    "error.message",
                    "error",
                    "reason",
                    "message",
                    "msg",
                    "detail",
                    "result.reason",
                ],
            )
            .unwrap_or("");
            let tag = event.to_ascii_lowercase();
            let state_key = state.to_ascii_lowercase();
            let mut done = if matches!(state_key.as_str(), "error" | "timeout" | "timed_out") {
                Some(1)
            } else {
                terminal(&state_key).or_else(|| terminal(&tag))
            };
            let code = ["exitCode", "exit_code", "result.exitCode", "code"]
                .iter()
                .find_map(|key| {
                    if *key == "code" && done.is_none() {
                        return None;
                    }
                    let n = field(&v, key)?;
                    n.as_i64()
                        .and_then(|v| i32::try_from(v).ok())
                        .or_else(|| n.as_str()?.parse().ok())
                });
            let failed = code.is_some_and(|n| n != 0)
                || done == Some(1)
                || matches!(
                    level.to_ascii_lowercase().as_str(),
                    "fatal" | "error" | "critical"
                )
                || matches!(tag.as_str(), "error" | "panic" | "exception")
                || ["ok", "success", "result.ok", "result.success"]
                    .iter()
                    .any(|k| field(&v, k).and_then(Value::as_bool) == Some(false))
                || v.get("error")
                    .is_some_and(|e| !e.is_null() && e != false && e != "" && e != 0);
            if let Some(code) = code {
                done = Some(code);
            }
            if failed && done == Some(0) {
                done = Some(1);
            }
            let important = failed
                || !state.is_empty()
                || done.is_some()
                || (!event.is_empty()
                    && !matches!(
                        tag.as_str(),
                        "tick" | "heartbeat" | "debug" | "progress" | "trace" | "metric" | "sample"
                    ))
                || level.eq_ignore_ascii_case("warn");
            let Some(fields) = fields else {
                return Record {
                    failed,
                    important,
                    ..Default::default()
                };
            };
            let mut pieces = Vec::new();
            if fields.is_empty() {
                for s in [event, level, state, message] {
                    if !s.is_empty() && !pieces.iter().any(|p| p == s) {
                        pieces.push(s.to_string());
                    }
                }
                for key in [
                    "id",
                    "runId",
                    "task",
                    "step",
                    "ok",
                    "success",
                    "exitCode",
                    "exit_code",
                    "code",
                    "durationMs",
                    "elapsedMs",
                    "result",
                ] {
                    if let Some(val) = v
                        .get(key)
                        .filter(|v| !v.is_null() && !v.is_object() && !v.is_array())
                    {
                        pieces.push(format!("{key}={}", string(val)));
                    }
                }
            } else {
                for key in fields {
                    if let Some(val) = field(&v, key) {
                        pieces.push(format!("{key}={}", string(val)));
                    }
                }
            }
            let text = if pieces.is_empty() && fields.is_empty() {
                clean.to_owned()
            } else {
                pieces.join(" ")
            };
            return Record {
                event: event.into(),
                state: state.into(),
                failed,
                terminal: done,
                start: matches!(
                    tag.as_str(),
                    "run_start" | "job_start" | "task_start" | "build_start"
                ) || matches!(state_key.as_str(), "running" | "started" | "pending"),
                text,
                important,
            };
        }
        let state = memchr::memchr2(b':', b'=', clean.as_bytes())
            .filter(|_| {
                !clean.is_ascii()
                    || clean
                        .as_bytes()
                        .windows(3)
                        .any(|w| w.eq_ignore_ascii_case(b"sta") || w.eq_ignore_ascii_case(b"pha"))
            })
            .and_then(|_| capture(&STATE, &mut self.state, clean))
            .unwrap_or_default();
        let event = clean
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches(['[', ']', ':']);
        let mut done = memchr::memchr2(b'x', b'X', clean.as_bytes())
            .and_then(|_| capture(&EXIT, &mut self.exit, clean))
            .and_then(|code| code.parse().ok())
            .or_else(|| terminal(&state.to_ascii_lowercase()))
            .or_else(|| {
                if clean.is_ascii()
                    && !clean.starts_with('[')
                    && ![
                        "job",
                        "run",
                        "task",
                        "build",
                        "done",
                        "completed",
                        "finished",
                        "passed",
                        "succeeded",
                        "success",
                        "failed",
                        "fatal",
                        "cancelled",
                        "canceled",
                        "end",
                        "exited",
                    ]
                    .iter()
                    .any(|key| {
                        clean
                            .get(..key.len())
                            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(key))
                    })
                {
                    return None;
                }
                capture(&COMPLETION, &mut self.completion, clean)
                    .and_then(|token| terminal(&token.to_ascii_lowercase()))
            });
        let failed = done.is_some_and(|n| n != 0)
            || (diagnostics::signal(clean)
                && (clean.is_ascii()
                    && !clean.contains('0')
                    && !clean
                        .as_bytes()
                        .windows(2)
                        .any(|w| w.eq_ignore_ascii_case(b"no"))
                    && !clean
                        .as_bytes()
                        .windows(5)
                        .any(|w| w.eq_ignore_ascii_case(b"false"))
                    || diagnostics::signal(&CLEAN.replace_all(clean, ""))));
        if failed && done == Some(0) {
            done = Some(1);
        }
        let start = ["run_start", "task_start", "job_start", "build_start"]
            .iter()
            .any(|s| event.eq_ignore_ascii_case(s))
            || state.eq_ignore_ascii_case("running");
        let important =
            failed || done.is_some() || start || !state.is_empty() || clean.starts_with("WARN");
        let Some(fields) = fields else {
            return Record {
                failed,
                important,
                ..Default::default()
            };
        };
        Record {
            event: event.to_owned(),
            state: state.to_owned(),
            failed,
            terminal: done,
            start,
            text: if fields.is_empty() {
                clean.to_owned()
            } else {
                String::new()
            },
            important,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Cursor {
    pub offset: u64,
    pub line: u64,
    pub state: String,
    identity: String,
    edge: String,
}

fn edge(file: &mut File, offset: u64) -> Result<String> {
    let mut bytes = vec![0; offset.min(256) as usize];
    file.seek(SeekFrom::Start(offset - bytes.len() as u64))?;
    file.read_exact(&mut bytes)?;
    Ok(storage::fingerprint(&bytes))
}

impl Cursor {
    pub fn resume(&mut self, path: &Path, file: &mut File) -> Result<bool> {
        let identity = format!("{:?}", file_id::get_file_id(path)?);
        let reset = self.identity != identity
            || file.metadata()?.len() < self.offset
            || self.edge != edge(file, self.offset)?;
        if reset {
            *self = Self {
                identity,
                ..Default::default()
            };
        }
        file.seek(SeekFrom::Start(self.offset))?;
        Ok(reset)
    }

    pub fn mark(&mut self, file: &mut File) -> Result<()> {
        self.edge = edge(file, self.offset)?;
        Ok(())
    }
}

#[derive(Clone)]
struct Entry {
    number: u64,
    text: String,
    count: u64,
}
struct Recent {
    entries: VecDeque<Entry>,
    limit: usize,
    dropped: bool,
}

impl Recent {
    fn new(limit: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            limit,
            dropped: false,
        }
    }
    fn push(&mut self, entry: Entry) {
        if let Some(last) = self.entries.back_mut()
            && last.text == entry.text
            && last.number + last.count == entry.number
        {
            last.count += 1;
            return;
        }
        if self.entries.len() >= self.limit {
            self.entries.pop_front();
            self.dropped = true;
        }
        self.entries.push_back(entry);
    }
}

pub fn run(opts: &Logs, cli: &Cli) -> Result<Report> {
    let id = if opts.last {
        storage::latest(false)?.0
    } else {
        opts.input.clone()
    };
    let matcher = opts
        .pattern
        .as_deref()
        .map(|p| pattern(p, opts.ignore_case, false))
        .transpose()?;
    let mut groups = std::collections::BTreeMap::<String, u64>::new();
    let filtered = opts.group_by.is_some()
        || matcher.is_some()
        || !opts.event.is_empty()
        || opts.errors
        || opts.changes
        || !opts.fields.is_empty();
    ensure!(
        !opts.fresh || (!cli.no_store && id != "-" && !storage::is_id(&id)),
        "--new needs a local file and storage"
    );
    let mut cursor = Cursor::default();
    let mut save = None;
    let input: Box<dyn Read> = if opts.fresh {
        let path = PathBuf::from(&id).canonicalize()?;
        let checkpoint = storage::cache_path("cursors", path.as_os_str().as_encoded_bytes())?;
        if let Ok(b) = fs::read(&checkpoint) {
            cursor = serde_json::from_slice(&b).unwrap_or_default();
        }
        let mut f = File::open(&path)?;
        cursor.resume(&path, &mut f)?;
        save = Some((checkpoint, f.try_clone()?));
        Box::new(f)
    } else {
        reader(&id)?
    };
    let mut input = BufReader::new(input);
    let mut parser = LogParser::default();
    if cli.raw && !filtered && !opts.fresh && opts.limit.is_none() {
        io::copy(&mut input, &mut io::stdout().lock())?;
        return Ok(Report {
            passthrough: true,
            ..Default::default()
        });
    }
    let limit = opts
        .limit
        .map(|v| v as usize)
        .unwrap_or(if cli.raw { usize::MAX } else { 12 });
    let mut recent = Recent::new(limit);
    let mut fallback = Recent::new(limit.min(5));
    let mut first_failure = None;
    let (mut total, mut failures, mut changes) = (0u64, 0u64, 0u64);
    let mut line = Vec::new();
    let mut raw = VecDeque::new();
    loop {
        line.clear();
        let len = input.read_until(b'\n', &mut line)?;
        if len == 0 || (opts.fresh && !line.ends_with(b"\n")) {
            break;
        }
        total += 1;
        cursor.line += 1;
        cursor.offset += len as u64;
        let body = crate::clean(&line);
        let rec = parser.parse_line(&body, Some(&opts.fields));
        let transition = !rec.state.is_empty() && cursor.state != rec.state;
        if transition {
            cursor.state.clone_from(&rec.state);
            changes += 1;
        }
        if rec.failed {
            failures += 1;
        }
        if matcher
            .as_ref()
            .is_some_and(|m| !m.is_match(body.trim_end_matches(['\r', '\n'])))
            || (!opts.event.is_empty()
                && !opts
                    .event
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(&rec.event)))
            || (opts.errors && !rec.failed)
            || (opts.changes && !transition && !rec.failed)
        {
            continue;
        }
        if let Some(key) = &opts.group_by {
            let json = serde_json::from_str::<Value>(&body).ok();
            let label = match json.as_ref().and_then(|v| field(v, key)) {
                Some(v) if !v.is_null() => string(v),
                _ => match key.as_str() {
                    "error" if rec.failed => rec.text.clone(),
                    "error" => continue,
                    "event" => rec.event.clone(),
                    "state" => rec.state.clone(),
                    _ => String::new(),
                },
            };
            *groups
                .entry(if label.is_empty() {
                    "(missing)".into()
                } else {
                    label
                })
                .or_default() += 1;
            continue;
        }
        if cli.raw {
            if opts.limit.is_none() {
                io::stdout().lock().write_all(&line)?;
            } else {
                if raw.len() >= limit {
                    raw.pop_front();
                }
                raw.push_back(line.clone());
            }
            continue;
        }
        if rec.text.is_empty() {
            continue;
        }
        let entry = Entry {
            number: cursor.line,
            text: if cli.detail && opts.fields.is_empty() {
                body.trim_end().to_owned()
            } else {
                rec.text
            },
            count: 1,
        };
        if rec.failed && first_failure.is_none() {
            first_failure = Some(entry.clone());
        }
        if filtered
            || opts.limit.is_some()
            || rec.failed
            || transition
            || rec.important && (rec.state.is_empty() || rec.terminal.is_some())
        {
            recent.push(entry);
        } else {
            fallback.push(entry);
        }
    }
    if let Some((checkpoint, mut file)) = save {
        cursor.mark(&mut file)?;
        storage::put_json(&checkpoint, &cursor, true)?;
    }
    if opts.group_by.is_some() {
        let mut rows = groups.into_iter().collect::<Vec<_>>();
        rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let top = opts.top.map_or(usize::MAX, |v| v as usize);
        return Ok(Report::ok(
            rows.into_iter()
                .take(top)
                .map(|(k, n)| format!("{n} {k}"))
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    if cli.raw {
        for bytes in raw {
            io::stdout().lock().write_all(&bytes)?;
        }
        return Ok(Report {
            passthrough: true,
            ..Default::default()
        });
    }
    if recent.entries.is_empty() && !filtered {
        recent = fallback;
    }
    if opts.limit.is_none()
        && let Some(first) = first_failure
        && recent
            .entries
            .front()
            .is_some_and(|entry| entry.number > first.number)
    {
        recent.entries.push_front(first);
    }
    let error_label = if failures == 1 { "error" } else { "errors" };
    let change_label = if changes == 1 { "change" } else { "changes" };
    let mut text = if cli.compact()
        && opts.errors
        && !opts.changes
        && !opts.fresh
        && !recent.dropped
        && !recent.entries.is_empty()
        && changes == 0
        && recent.entries.iter().map(|e| e.count).sum::<u64>() == failures
    {
        String::new()
    } else {
        format!("{total} lines · {failures} {error_label} · {changes} state {change_label}")
    };
    if recent.entries.is_empty() {
        text += if total == 0 {
            " · no new lines"
        } else {
            " · no matches"
        };
    }
    for entry in recent.entries {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!("{} {}", entry.number, entry.text));
        if entry.count > 1 {
            text.push_str(&format!(" ×{}", entry.count));
        }
    }
    if recent.dropped {
        text += "\n… earlier entries omitted";
    }
    Ok(Report {
        truncated: recent.dropped,
        ..Report::ok(text)
    })
}
