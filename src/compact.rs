use crate::{
    Report,
    cli::{Action, Cli},
    logs::{self, Record},
    storage::{self, Log, STREAM_LIMIT},
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io::{self, Read},
};

pub fn enabled(action: &Action) -> bool {
    matches!(
        action,
        Action::Tool(_)
            | Action::Shortcut(_)
            | Action::Shell(_)
            | Action::Compact { .. }
            | Action::Task(_)
            | Action::Check(_)
            | Action::Logs(_)
            | Action::Watch(_)
            | Action::Filter(_)
            | Action::Run(_)
            | Action::Test(_)
            | Action::Last { .. }
            | Action::Errors { lines: None, .. }
    )
}

pub fn budget(cli: &Cli, code: i32, text: &str, preview: bool) -> usize {
    let limit = cli.output_limit(code != 0);
    if preview || limit == cli.budget as usize || text.len() <= limit {
        return limit;
    }
    let mut issues = 0;
    let mut previous = "";
    for line in text.lines().take(2048) {
        if line != previous && crate::diagnostics::signal(line) {
            previous = line;
            issues += 1;
            if issues == 8 {
                break;
            }
        }
    }
    (limit + 400 * (issues as usize).saturating_sub(1)).min(cli.budget as usize)
}

fn excerpt(line: &str, limit: usize, json: bool) -> String {
    if crate::size(line, json) <= limit {
        return line.to_owned();
    }
    let event = line.contains('{').then(|| Record::parse(line, &[]));
    let mut part = if let Some(event) = event
        && event.important
        && event.text.len() < line.len()
    {
        event.text
    } else if let Some(start) = crate::diagnostics::signal_at(line)
        && start > 0
        && crate::size(&line[..start], json) > limit / 2
    {
        let at = line[..start]
            .char_indices()
            .rev()
            .nth((limit / 5).min(38))
            .map_or(0, |(at, _)| at);
        format!("… {}", &line[at..])
    } else {
        line.to_owned()
    };
    crate::fit(&mut part, limit, "…", json);
    part
}

#[derive(Clone, Copy)]
struct Entry<'a> {
    start: usize,
    end: usize,
    line: &'a str,
    count: usize,
    failed: bool,
    details: [&'a str; 5],
}

fn omissions(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => " · 1 failure omitted".into(),
        _ => format!(" · {count} failures omitted"),
    }
}

struct Selection {
    lines: BTreeMap<usize, (usize, String)>,
    left: usize,
    omitted: usize,
    json: bool,
}

impl Selection {
    fn keep(&mut self, entry: &Entry, cap: usize) {
        if self.left < 16 || self.lines.contains_key(&entry.start) {
            return;
        }
        let remaining = self.omitted - if entry.failed { entry.count } else { 0 };
        let available = self
            .left
            .saturating_sub(4 + omissions(remaining).chars().count());
        if available < 12 {
            return;
        }
        let count = if entry.count > 1 {
            format!(" ×{}", entry.count)
        } else {
            String::new()
        };
        let quota = cap.min(available).saturating_sub(count.chars().count());
        let part = excerpt(entry.line, quota, self.json) + &count;
        self.left -= 4 + crate::size(&part, self.json);
        self.omitted = remaining;
        self.lines.insert(entry.start, (entry.end, part));
    }

    fn details(&mut self, entry: &Entry) {
        let Some((_, part)) = self.lines.get_mut(&entry.start) else {
            return;
        };
        let reserve = omissions(self.omitted).chars().count();
        let newline = 1 + usize::from(self.json);
        for detail in entry.details.iter().take_while(|s| !s.is_empty()) {
            let room = self.left.saturating_sub(reserve + newline);
            if room < 12 && crate::size(detail, self.json) > room {
                break;
            }
            let value = excerpt(detail, room, self.json);
            self.left -= newline + crate::size(&value, self.json);
            part.push('\n');
            *part += &value;
        }
    }
}

pub(crate) fn fold_runs(text: &str, limit: usize) -> Option<String> {
    fold_blocks::<4>(text, limit)
}

pub(crate) struct Block<'a, const WIDTH: usize> {
    pub start: usize,
    pub count: usize,
    width: usize,
    rows: [&'a str; WIDTH],
}

impl<'a, const WIDTH: usize> Block<'a, WIDTH> {
    pub fn lines(&self) -> &[&'a str] {
        &self.rows[..self.width]
    }
}

pub(crate) fn blocks<const WIDTH: usize>(text: &str) -> impl Iterator<Item = Block<'_, WIDTH>> {
    let mut lines = text.lines();
    let mut start = 1;
    std::iter::from_fn(move || {
        let first = lines.next()?;
        let mut block = [first; WIDTH];
        let mut probe = lines.clone();
        let mut width = 1;
        let mut count = 1;
        for n in 1..=block.len() {
            loop {
                let mut next = probe.clone();
                if !block[..n].iter().all(|&line| next.next() == Some(line)) {
                    break;
                }
                probe = next;
                count += 1;
            }
            if count > 1 {
                lines = probe;
                width = n;
                break;
            }
            if n == block.len() {
                break;
            }
            let Some(next) = probe.next() else { break };
            block[n] = next;
        }
        let group = Block {
            start,
            count,
            width,
            rows: block,
        };
        start += width * count;
        Some(group)
    })
}

fn fold_blocks<const WIDTH: usize>(text: &str, limit: usize) -> Option<String> {
    let mut folded = String::new();
    let mut changed = false;
    for block in blocks::<WIDTH>(text) {
        let width = block.width;
        let count = block.count;
        changed |= count > 1;
        if width > 1 {
            folded += &format!("[next {width} lines ×{count}]\n");
        }
        for line in block.lines() {
            if folded.len() + line.len() > limit.saturating_mul(4) {
                return None;
            }
            folded += line;
            if width == 1 && count > 1 {
                folded += &format!(" ×{count}");
            }
            folded.push('\n');
        }
    }
    folded.pop();
    (changed && folded.chars().count() <= limit).then_some(folded)
}

fn numbered_row(line: &str) -> Option<(&str, &str, &str, &str)> {
    let (left, value) = line.rsplit_once('=')?;
    let (left, key) = left.rsplit_once(' ')?;
    let (label, id) = left.rsplit_once(' ')?;
    if label.is_empty()
        || label.contains([',', '='])
        || key.is_empty()
        || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || [id, value]
            .iter()
            .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some((label, id, key, value))
}

fn numbered_table(text: &str, limit: usize) -> Option<String> {
    use std::fmt::Write;
    let mut lines = text.lines().peekable();
    let mut out = String::new();
    let mut header = None;
    let mut after = None;
    let mut rows = 0;
    while let Some(&line) = lines.peek() {
        if out.len() + line.len() > limit.saturating_mul(4) {
            return None;
        }
        let Some((label, id, key, value)) = numbered_row(line) else {
            if rows > 0 {
                break;
            }
            lines.next();
            writeln!(out, "{line}").ok()?;
            continue;
        };
        lines.next();
        if rows == 0 {
            header = Some((label, key));
            writeln!(out, "{label},{key}").ok()?;
        } else if header != Some((label, key)) {
            return None;
        }
        writeln!(out, "{id},{value}").ok()?;
        let mut gap = None;
        if let Some(&next) = lines.peek()
            && !next.trim().is_empty()
            && next.len() <= limit
            && numbered_row(next).is_none()
            && lines.clone().nth(1) == Some(next)
        {
            let mut count = 0;
            while lines.next_if_eq(&next).is_some() {
                count += 1;
            }
            gap = Some((next, count));
        }
        if rows == 0 {
            after = gap;
        } else if after != gap {
            return None;
        }
        rows += 1;
    }
    if rows < 3 {
        return None;
    }
    if let Some((line, count)) = after {
        writeln!(out, "after each row · {line} ×{count}").ok()?;
    }
    for line in lines {
        if out.len() + line.len() > limit.saturating_mul(4) {
            return None;
        }
        writeln!(out, "{line}").ok()?;
    }
    out.pop();
    Some(out)
}

pub fn adapt(
    text: &mut String,
    target: usize,
    limit: usize,
    note: &str,
    json: bool,
    log: bool,
) -> bool {
    let size = crate::size(text, json);
    let short = size <= target;
    if short && (!log || size < 128 || text.trim().is_empty()) {
        return false;
    }
    let folded_note = note.strip_suffix(" · use --raw").unwrap_or(note);
    let runs = if log {
        fold_blocks::<8>(text, limit)
    } else {
        fold_runs(text, limit)
    };
    if let Some(mut folded) = runs {
        let suffix = folded_note.replacen("… truncated", "… repeats counted", 1);
        let length = crate::size(&folded, json) + crate::size(&suffix, json);
        if length <= limit && (size > limit || (!short && length <= target) || length <= size / 2) {
            folded += &suffix;
            *text = folded;
            return true;
        }
    }
    if size <= limit {
        return false;
    }
    if let Some(mut table) = numbered_table(text, limit) {
        let suffix = folded_note.replacen("… truncated", "… table", 1);
        if crate::size(&table, json) + crate::size(&suffix, json) <= limit {
            table += &suffix;
            *text = table;
            return true;
        }
    }
    summarize(text, target, note, json)
}

pub fn reduce(text: &mut String, limit: usize, note: &str, json: bool) -> bool {
    adapt(text, limit, limit, note, json, false)
}

fn summarize(text: &mut String, limit: usize, note: &str, json: bool) -> bool {
    let mut head = Vec::new();
    let mut tail = VecDeque::new();
    let mut signal = Vec::new();
    let mut failed = Vec::<Entry>::new();
    let mut seen = HashMap::<_, usize>::new();
    let mut last_failure = None;
    let mut omitted = 0;
    let mut total = 0usize;
    let mut parser = logs::LogParser::default();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let i = total;
        total += 1;
        while lines.next_if_eq(&line).is_some() {
            total += 1;
        }
        if line.is_empty() {
            continue;
        }
        let mut entry = Entry {
            start: i,
            end: total,
            line,
            count: total - i,
            failed: false,
            details: [""; 5],
        };
        if signal.len() < 4
            || failed.len() < 4
            || crate::diagnostics::signal(line)
            || line.contains('{')
        {
            let (is_failure, important) = parser.classify(line);
            if is_failure {
                entry.failed = true;
                omitted += entry.count;
                for detail in &mut entry.details {
                    let Some(next) = lines.next_if(|s| crate::diagnostics::continuation(s.trim()))
                    else {
                        break;
                    };
                    *detail = next;
                    total += 1;
                }
                entry.end = total;
                let key = (line, entry.details);
                if let Some(&index) = seen.get(&key) {
                    failed[index].count += entry.count;
                    entry = failed[index];
                } else if failed.len() < 512 {
                    seen.insert(key, failed.len());
                    failed.push(entry);
                }
                last_failure = Some(entry);
                continue;
            } else if important && signal.len() < 4 {
                signal.push(entry);
            }
        }
        if head.len() < 4 && !head.iter().any(|e: &Entry| e.line == line) {
            head.push(entry);
        }
        if tail.len() == 3 {
            tail.pop_front();
        }
        tail.push_back(entry);
    }
    let label = if total > 1 {
        format!("\n… {total} lines")
    } else {
        String::new()
    };
    let room = limit.saturating_sub(crate::size(&label, json) + crate::size(note, json));
    let first = head
        .first()
        .into_iter()
        .chain(failed.first())
        .min_by_key(|e| e.start);
    let Some(first) = first.filter(|_| room >= 60) else {
        return crate::fit(text, limit, note, json);
    };
    if total == 1 {
        *text = excerpt(first.line, room, json) + note;
        return true;
    }
    let mut selected = Selection {
        lines: BTreeMap::new(),
        left: room,
        omitted,
        json,
    };
    selected.keep(first, room / if failed.is_empty() { 3 } else { 4 });
    if let Some(entry) = failed.first() {
        selected.keep(entry, room / if failed.len() > 1 { 3 } else { 2 });
    }
    if let Some(entry) = last_failure {
        selected.keep(&entry, room / 3);
        if failed.last().is_some_and(|e| entry.start > e.start) {
            failed.push(entry);
        }
    }
    if let Some(last) = tail.back().filter(|e| e.end == total) {
        selected.keep(last, room / 3);
    }
    for entry in failed.iter().filter(|e| !e.details[0].is_empty()) {
        selected.keep(entry, room);
        selected.details(entry);
    }
    for entry in failed
        .iter()
        .chain(&signal)
        .chain(tail.iter().rev())
        .chain(&head)
    {
        selected.keep(entry, room);
    }
    let mut summary = String::new();
    let mut next = 0;
    for (n, (end, part)) in selected.lines {
        if !summary.is_empty() {
            summary.push('\n');
        }
        if n > next {
            summary.push_str("… ");
        }
        summary += &part;
        next = end;
    }
    summary += &label;
    summary += &omissions(selected.omitted);
    summary += note;
    *text = summary;
    true
}

pub fn remember(report: &mut Report, cli: &Cli, mut out: Vec<u8>, mut err: Vec<u8>) {
    let size = out.len() + err.len();
    report.captured = size as u64;
    if cli.inside_task || !cli.save_runs() || cli.raw || report.run.is_some() {
        return;
    }
    let limit = cli.output_limit(report.code != 0);
    if size < limit
        && (!cli.json
            || !report.truncated
                && serde_json::to_string(report).is_ok_and(|s| s.chars().count() < limit))
    {
        return;
    }
    out.truncate(STREAM_LIMIT);
    err.truncate(STREAM_LIMIT);
    let incomplete = size > out.len() + err.len();
    let log = Log {
        kind: cli.action.name().to_owned(),
        code: report.code,
        state: if report.code == 0 { "ok" } else { "failed" }.into(),
        stderr_len: Some(err.len() as u64),
        out,
        err,
        incomplete,
        ..Default::default()
    };
    match storage::save(&log) {
        Ok(id) => report.run = Some(id),
        Err(_) => report.capture.save_failed = true,
    }
    report.capture.incomplete = incomplete;
    report.truncated |= incomplete;
}

pub fn run(input: &str, cli: &Cli) -> Result<Report> {
    let mut reader = logs::reader(input)?;
    if cli.raw {
        let captured = io::copy(&mut reader, &mut io::stdout().lock())?;
        return Ok(Report {
            captured,
            passthrough: true,
            ..Default::default()
        });
    }
    let mut data = Vec::new();
    reader.read_to_end(&mut data)?;
    let filter_started = std::time::Instant::now();
    let reuse = !cli.save_runs() && !cli.inside_task;
    let mut report = if reuse {
        let captured = data.len() as u64;
        let text = String::from_utf8(std::mem::take(&mut data))
            .unwrap_or_else(|err| crate::clean(err.as_bytes()));
        Report {
            captured,
            ..Report::ok(text)
        }
    } else {
        Report::ok(crate::clean(&data))
    };
    report.filter_started = Some(filter_started);
    if storage::is_id(input) {
        report.run = Some(input.into());
    }
    if !reuse {
        remember(&mut report, cli, data, Vec::new());
    }
    Ok(report)
}
