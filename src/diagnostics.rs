use crate::{storage, text::clean_log};
use regex_lite::Regex;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::SystemTime,
};

// The hot path sees every log line. Avoid compiling Unicode word-boundary
// automata or allocating case-folded copies of thousands of passing lines.
pub(crate) fn signal(line: &str) -> bool {
    signal_at(line).is_some()
}
pub(crate) fn signal_at(line: &str) -> Option<usize> {
    let mut rest = line.as_bytes();
    while !rest.is_empty() {
        let n = rest
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
            .count();
        let word = &rest[..n];
        let next = &rest[n..];
        let eq = |needle: &[u8]| word.eq_ignore_ascii_case(needle);
        let phrase = |suffix: &[u8]| {
            next.get(..suffix.len())
                .is_some_and(|x| x.eq_ignore_ascii_case(suffix))
                && !next
                    .get(suffix.len())
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
        };
        if match n {
            4 => eq(b"fail"),
            5 => eq(b"error") || eq(b"fatal") || eq(b"panic"),
            6 => {
                eq(b"failed")
                    || eq(b"errors")
                    || (eq(b"cannot") && phrase(b" find"))
                    || (eq(b"caused") && phrase(b" by"))
            }
            7 => eq(b"failure"),
            8 => eq(b"panicked"),
            9 => eq(b"exception") || eq(b"traceback") || eq(b"assertion"),
            12 => eq(b"segmentation") && phrase(b" fault"),
            _ => false,
        } {
            return Some(line.len() - rest.len());
        }
        if next.first() == Some(&b':')
            && [b"error".as_slice(), b"exception"].iter().any(|suffix| {
                n > suffix.len() && word[n - suffix.len()..].eq_ignore_ascii_case(suffix)
            })
        {
            return Some(line.len() - rest.len());
        }
        rest = next.get(1..).unwrap_or_default();
    }
    None
}
fn passing_test(line: &str) -> bool {
    let mut fields = line.split_ascii_whitespace();
    match fields.next() {
        Some("PASS" | "PASS:" | "PASSED" | "PASSED:") => true,
        Some("---") => fields.next() == Some("PASS:"),
        Some("test") => line.ends_with(" ... ok"),
        Some("ok") => fields.next().is_some_and(|n| n.parse::<u64>().is_ok()),
        _ => false,
    }
}
static TOTALS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:=+\s*)?(?:(?:tests?|test suites?):?\s*)?\d+ (?:passed|skipped|failed|ignored|errors?|failures?)(?:\s*[,;·]\s*\d+ (?:passed|failed|skipped|ignored|errors?|failures?|warnings?|xfailed|xpassed|deselected|total))*(?:\s+in\s+[\d.]+s)?(?:\s*=+)?\.?$").unwrap()
});
static SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:test result:|failures:$|error: (?:could not compile|test failed|aborting due to))").unwrap()
});
static RUN_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:exit -?\d+ \d+ms|(?:ok|failed|timeout|cancelled) · exit -?\d+ · \d+ ms)(?: · INCOMPLETE CAPTURE)? ye errors y-[a-zA-Z0-9]{12}$").unwrap()
});
static LOC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?:^|[ \t('"=])((?:[a-zA-Z]:[\\/])?[^[:cntrl:]"'():<>|]+?\.[a-zA-Z0-9_]{1,10})(?::|\(|", line )([0-9]+)"#).unwrap()
});
static MORE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)^(?:--> |at |file |left:|right:|expected|actual|received|got[: ]|note:|help:|E\s+|[+-]\s+)").unwrap()
});

pub(crate) fn continuation(line: &str) -> bool {
    MORE.is_match(line)
}

#[derive(Default)]
struct Issue {
    line: usize,
    msg: String,
    extra: Vec<String>,
    count: usize,
}
fn cargo(v: &Value) -> Option<String> {
    let msg = if v["message"].is_object() {
        &v["message"]
    } else {
        v
    };
    if msg["level"] != "error" {
        return None;
    }
    let span = msg["spans"]
        .as_array()
        .and_then(|a| a.iter().find(|s| s["is_primary"] == true).or(a.first()));
    let location = span
        .map(|s| {
            format!(
                " {}:{}:{}",
                s["file_name"].as_str().unwrap_or(""),
                s["line_start"],
                s["column_start"]
            )
        })
        .unwrap_or_default();
    let code = msg["code"]["code"]
        .as_str()
        .map(|s| format!("[{s}]"))
        .unwrap_or_default();
    let detail = span
        .and_then(|s| s["label"].as_str())
        .map(|s| format!(" · {s}"))
        .unwrap_or_default();
    Some(format!(
        "error{code}{location} {}{detail}",
        msg["message"].as_str()?
    ))
}
fn excerpt(
    root: &Path,
    path: &str,
    line: usize,
    compact: bool,
    recorded: Option<SystemTime>,
) -> Option<(PathBuf, String)> {
    if line == 0 {
        return None;
    }
    let p = Path::new(path.trim());
    let file = [std::env::current_dir().ok()?.join(p), root.join(p)]
        .into_iter()
        .find_map(|q| {
            let f = q.canonicalize().ok()?;
            let m = f.metadata().ok()?;
            if let Some(limit) = recorded
                && m.modified().ok()? > limit
            {
                return None;
            }
            (f.starts_with(root) && m.is_file() && m.len() < 2_000_000).then_some(f)
        })?;
    let src = fs::read_to_string(&file).ok()?;
    if compact {
        let s = src.lines().nth(line - 1)?;
        let end = s.char_indices().nth(200).map(|(i, _)| i);
        let fragment = end.map_or(s, |at| &s[..at]);
        return Some((
            file,
            format!(">{line}:{fragment}{}", if end.is_some() { "…" } else { "" }),
        ));
    }
    let mut lines = String::new();
    let mut found = false;
    for (i, l) in src.lines().enumerate().skip(line.saturating_sub(2)).take(3) {
        let flag = if i + 1 == line {
            found = true;
            ">"
        } else {
            " "
        };
        lines += &format!(
            "\n{flag} {} | {}",
            i + 1,
            l.chars().take(200).collect::<String>()
        );
    }
    let rel = file.strip_prefix(root).ok()?.display();
    found.then(|| (file.clone(), format!("{rel}:{line}{lines}")))
}

fn source(issues: &[Issue], compact: bool, recorded: Option<SystemTime>) -> String {
    let Ok(root) = storage::project() else {
        return String::new();
    };
    let mut printed = HashSet::new();
    let mut text = String::new();
    for issue in issues.iter().take(12) {
        for s in std::iter::once(&issue.msg).chain(issue.extra.iter().rev()) {
            let Some(loc) = LOC.captures(s) else { continue };
            let n = loc[2].parse().unwrap_or_default();
            let path = &loc[1];
            let mut paths = std::iter::once(path)
                .chain(path.match_indices(' ').map(|(i, _)| &path[i + 1..]))
                .take(10);
            if let Some((p, ctx)) =
                paths.find_map(|path| excerpt(&root, path, n, compact, recorded))
            {
                if printed.insert((p.clone(), n)) {
                    if compact && issues.len() > 1 {
                        text +=
                            &format!("\n{} {ctx}", p.strip_prefix(&root).unwrap_or(&p).display())
                    } else {
                        text += &format!("\n{ctx}");
                    }
                }
                break;
            }
        }
        if printed.len() >= 3 {
            break;
        }
    }
    text
}

fn push(issues: &mut Vec<Issue>, seen: &mut HashMap<String, usize>, mut next: Issue) {
    let key = format!("{}\n{}", next.msg, next.extra.join("\n"));
    if let Some(i) = seen.get(&key) {
        issues[*i].count += 1
    } else {
        next.count = 1;
        seen.insert(key, issues.len());
        issues.push(next)
    }
}
#[derive(Default)]
pub struct Summary {
    pub text: String,
    pub partial: bool,
}
impl Summary {
    fn complete(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            partial: false,
        }
    }
}

fn bounded(s: &str, max: usize, partial: &mut bool) -> String {
    if let Some((at, _)) = s.char_indices().nth(max) {
        *partial = true;
        s[..at].into()
    } else {
        s.into()
    }
}

fn activity(text: &str, result: &mut String, partial: &mut bool) {
    use std::fmt::Write;
    static EVENT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i-u)\b(?:retr(?:y|ies|ied|ying)|back[ _-]?off|backing[ _-]off|attempt(?:s|ing)?|wait(?:s|ing|ed)?|poll(?:s|ing|ed)?|sleep(?:s|ing)?|reconnect(?:s|ing|ed)?)\b").unwrap()
    });
    if !EVENT.is_match(text) {
        return;
    }
    const LIMIT: usize = 1024;
    let mut folded = String::new();
    let mut events = String::new();
    let mut complete = true;
    let mut repeated = false;
    for block in crate::compact::blocks::<8>(text) {
        let rows = block.lines();
        let event = rows.iter().any(|s| EVENT.is_match(s) && !signal(s));
        if !event && (!complete || rows.iter().any(|s| signal(s) || passing_test(s.trim()))) {
            continue;
        }
        if rows.iter().all(|s| s.trim().is_empty()) {
            continue;
        }
        let len = rows.iter().map(|line| line.len() + 1).sum::<usize>() + 48;
        complete &= folded.len() + len <= LIMIT;
        if !complete && !event {
            continue;
        }
        if event && events.len() + len > LIMIT {
            events.push_str("\n… more activity · use --raw");
            *partial = true;
            complete = false;
            break;
        }
        let dst = if complete { &mut folded } else { &mut events };
        let offset = dst.len();
        let start = block.start;
        if block.count == 1 {
            write!(dst, "\n{start} {}", rows[0]).unwrap();
        } else if rows.len() == 1 {
            write!(dst, "\n{start} {} ×{}", rows[0], block.count).unwrap();
        } else {
            write!(
                dst,
                "\n{start} [next {} lines ×{}]",
                rows.len(),
                block.count
            )
            .unwrap();
            for line in rows {
                dst.push('\n');
                dst.push_str(line);
            }
        }
        if event && complete {
            repeated |= block.count > 1;
            events.push_str(&folded[offset..]);
        }
    }
    result.push_str(if complete && repeated {
        &folded
    } else {
        &events
    });
}

pub fn summarize(
    bytes: &[u8],
    failed: bool,
    tests: bool,
    compact: bool,
    recorded: Option<SystemTime>,
) -> Summary {
    summarize_inner(bytes, failed, tests, compact, true, false, recorded)
}

/// Passing build/lint steps already have a status line. Keep recognized issues.
pub fn successful_check(bytes: &[u8]) -> Summary {
    summarize_inner(bytes, false, false, true, true, true, None)
}

/// Previews may contain paths from untrusted logs. Never open those files implicitly.
pub fn preview(bytes: &[u8]) -> Summary {
    summarize_inner(bytes, false, false, true, false, false, None)
}

fn summarize_inner(
    bytes: &[u8],
    failed: bool,
    tests: bool,
    compact: bool,
    with_source: bool,
    issues_only: bool,
    recorded: Option<SystemTime>,
) -> Summary {
    let mut partial = false;
    let mut totals_line = None;
    let text = clean_log(bytes);
    let mut issues = Vec::new();
    let mut seen = HashMap::new();
    let mut active: Option<Issue> = None;
    let mut traceback = false;
    let mut trace_indent = 0;
    let mut summary = None;
    let mut totals = [0usize; 3];
    let mut suites = 0;
    let mut head = Vec::new();
    let mut tail = std::collections::VecDeque::new();
    let mut omitted = 0;
    let mut skipped = 0;
    let mut line_count = 0;
    let mut fail_lines = 0;
    let mut counts = [None, None, None];
    for (i, s) in text.lines().enumerate() {
        line_count = i + 1;
        let t = s.trim();
        if t.is_empty() {
            continue;
        }
        if tail.len() >= 6
            && let Some(earlier) = tail.pop_front()
        {
            if failed && head.len() < 3 {
                head.push(earlier);
            } else {
                omitted += 1;
            }
        }
        tail.push_back((i + 1, t));
        if t.starts_with(['P', '-', 't', 'o']) && passing_test(t) {
            continue;
        }
        if t.starts_with("FAIL ") || t.starts_with("FAIL:") {
            fail_lines += 1;
        }
        // Both Node's spec and TAP reporters print one counter per line.
        if let Some(counter) = t.strip_prefix("ℹ ").or_else(|| t.strip_prefix("# "))
            && let Some((key, number)) = counter.split_once(' ')
            && let Some(slot) = ["pass", "fail", "skipped"].iter().position(|&s| s == key)
            && let Ok(n) = number.parse::<usize>()
        {
            counts[slot] = Some(n);
            continue;
        }
        if let Some(a) = active.as_mut()
            && i < a.line + 25
            && let Some(gutter) = t.strip_prefix('|')
        {
            let label = gutter.trim_start();
            if label.starts_with(['^', '~', '-']) {
                let detail = label.trim_start_matches(['^', '~', '-', ' ']);
                if !detail.is_empty() && a.extra.len() < 12 {
                    a.extra.push(bounded(detail, 300, &mut partial));
                } else if !detail.is_empty() {
                    partial = true;
                }
            }
            continue;
        }
        let record =
            if t.starts_with('{') && (t.contains("\"reason\"") || t.contains("\"message\"")) {
                serde_json::from_str::<Value>(t).ok()
            } else {
                None
            };
        let structured = record.as_ref().and_then(cargo);
        if let Some(value) = record.as_ref()
            && structured.is_none()
        {
            let is_cargo_noise = match value["reason"].as_str() {
                Some("compiler-artifact") => {
                    value["target"].is_object() && value["filenames"].is_array()
                }
                Some("build-script-executed") => {
                    value["package_id"].is_string() && value["out_dir"].is_string()
                }
                Some("build-finished") => value["success"].is_boolean(),
                Some("compiler-message") => matches!(
                    value["message"]["level"].as_str(),
                    Some("warning" | "note" | "help" | "failure-note")
                ),
                _ => false,
            };
            if is_cargo_noise {
                continue;
            }
        }
        let possible_total = match t.as_bytes()[0] {
            b'0'..=b'9' => t
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .starts_with(' '),
            b'=' | b't' | b'T' => true,
            _ => false,
        };
        if possible_total && TOTALS.is_match(t) {
            if tests {
                totals_line = Some(t);
            }
            continue;
        }
        if let Some((_, counts)) = t
            .strip_prefix("test result: ")
            .and_then(|s| s.split_once(". "))
        {
            let nums = counts
                .split(';')
                .take(3)
                .filter_map(|field| field.split_whitespace().next()?.parse::<usize>().ok())
                .collect::<Vec<_>>();
            if nums.len() == 3 {
                suites += 1;
                for (slot, n) in totals.iter_mut().zip(nums) {
                    *slot += n;
                }
            }
        }
        if t.starts_with("test result:") || t.starts_with("Tests:") || t.starts_with("Finished ") {
            summary = Some(t);
            continue;
        }
        if t.starts_with("warning:") || t.starts_with("warning[") {
            if let Some(a) = active.take() {
                push(&mut issues, &mut seen, a)
            }
            continue;
        }
        let t = structured.as_deref().unwrap_or(t);
        // Rust prints one panic as a test marker, a thread location and an assertion.
        if let Some(a) = active.as_mut()
            && a.msg.contains("panicked at ")
            && a.line == i
            && !t.starts_with("thread '")
            && !t.starts_with("note:")
        {
            a.extra.push(bounded(t, 300, &mut partial));
            continue;
        }
        let trace_start = t.starts_with("Traceback");
        let hit = signal(t) && !SUMMARY.is_match(t) && !RUN_HEADER.is_match(t);
        if hit && (!traceback || trace_start) {
            if let Some(a) = active.take() {
                push(&mut issues, &mut seen, a)
            }
            if issues.len() >= 512 {
                skipped += 1;
                continue;
            }
            traceback = trace_start;
            if trace_start {
                trace_indent = s.len() - s.trim_start().len();
            }
            active = Some(Issue {
                line: i + 1,
                msg: bounded(t, 500, &mut partial),
                ..Default::default()
            });
        } else if let Some(a) = active.as_mut() {
            if traceback
                && s.len() - s.trim_start().len() <= trace_indent
                && !t.starts_with("File ")
                && (hit
                    || (t.ends_with("Error") || t.ends_with("Exception"))
                        && t.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.')))
            {
                a.msg = bounded(t, 500, &mut partial);
                traceback = false;
            } else if traceback || (i < a.line + 14 && continuation(t)) {
                if traceback
                    && compact
                    && t.bytes().all(|b| matches!(b, b'^' | b'~' | b' ' | b'\t'))
                {
                    continue;
                }
                if a.extra.len() >= 5 {
                    partial = true;
                    if !traceback
                        && t.starts_with("at ")
                        && a.extra.iter().all(|v| v.starts_with("at "))
                    {
                        continue;
                    }
                    let keep_frame = traceback
                        && !t.starts_with("File \"")
                        && a.extra[0].starts_with("File \"")
                        && !a.extra[1..].iter().any(|v| v.starts_with("File \""));
                    a.extra.remove(usize::from(keep_frame));
                }
                a.extra.push(bounded(t, 300, &mut partial));
            }
        }
    }
    if let Some(a) = active {
        push(&mut issues, &mut seen, a)
    }
    let panics = issues
        .iter()
        .filter_map(|a| a.msg.strip_prefix("thread '")?.split_once('\''))
        .filter(|(_, rest)| rest.contains("panicked at "))
        .map(|(name, _)| format!("test {name} ... FAILED"))
        .collect::<HashSet<_>>();
    issues.retain(|a| !panics.contains(&a.msg));
    if summary.is_some_and(|line| line.starts_with("Finished "))
        || !compact
        || failed
        || totals_line.is_some_and(|line| line.starts_with('='))
    {
        summary = totals_line.or(summary);
    }
    let aggregate;
    let node_summary;
    if let [Some(pass), Some(fail), skipped] = counts {
        node_summary = format!(
            "{pass} passed · {fail} failed · {} skipped",
            skipped.unwrap_or_default()
        );
        summary = Some(&node_summary);
    }
    if suites > 0 {
        aggregate = format!(
            "{} passed · {} failed · {} ignored · {suites} suites",
            totals[0], totals[1], totals[2]
        );
        summary = Some(&aggregate);
    }
    if issues.is_empty() {
        if issues_only {
            return Summary::default();
        }
        if tail.is_empty() {
            return Summary::complete(if failed { "No output captured" } else { "" });
        }
        if !failed
            && tests
            && let Some(s) = summary
        {
            return Summary::complete(s);
        }
        if !failed && tests && compact {
            // Successful test runners without totals often print setup/noise. Keep
            // warnings and explicit pass counts visible, even if they occur late.
            let mut evidence = Vec::new();
            let mut nonempty = 0;
            for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
                let lower = line.to_ascii_lowercase();
                if nonempty == 0
                    || [
                        "warn", "passed", "skipped", "ignored", "success", "pending", "flaky",
                        "disabled", "todo",
                    ]
                    .iter()
                    .any(|s| lower.contains(s))
                {
                    evidence.push(line);
                }
                nonempty += 1;
            }
            let omitted = nonempty - evidence.len();
            let mut result = evidence.join("\n");
            if omitted > 0 {
                result += &format!(" … (+{omitted} lines)")
            }
            return Summary::complete(result);
        }
        if failed || !tests {
            if text.chars().nth(3000).is_none() {
                return Summary::complete(text.trim_end());
            }
            if compact && let Some(folded) = crate::compact::fold_runs(&text, 3000) {
                return Summary::complete(folded);
            }
        }
        let mut result = if failed {
            let mut result = "Unrecognized failure\n".to_string();
            for (i, t) in head {
                result += &format!("{i} | {t}\n");
            }
            if omitted > 0 {
                result += &format!("… {omitted} lines omitted\n");
            }
            result
        } else if omitted > 0 {
            "Last lines only · use --raw for full output\n".into()
        } else {
            String::new()
        };
        result += &tail
            .iter()
            .map(|(i, t)| format!("{i} | {t}"))
            .collect::<Vec<_>>()
            .join("\n");
        return Summary {
            text: result,
            partial: omitted > 0,
        };
    }
    let occurrences = issues.iter().map(|issue| issue.count).sum::<usize>();
    let mut result = if tests || fail_lines > 0 || occurrences > issues.len() {
        let mut header = format!(
            "Scanned {line_count} lines · {} distinct diagnostics",
            issues.len()
        );
        if occurrences > issues.len() && skipped == 0 {
            header += &format!(" · {occurrences} occurrences, first-seen order");
        }
        if fail_lines > 0 {
            header += &format!(" · {fail_lines} FAIL lines");
        }
        header
    } else if compact {
        String::new()
    } else if issues.len() == 1 {
        "1 diagnostic".into()
    } else {
        format!("{} distinct diagnostics", issues.len())
    };
    partial |= skipped > 0;
    if partial {
        if !result.is_empty() {
            result += " · ";
        }
        result += "partial diagnostics, use --raw";
    }
    for issue in &issues {
        if compact {
            if !result.is_empty() {
                result.push('\n')
            }
            result += &format!("{} {}", issue.line, issue.msg);
        } else {
            result += &format!("\n{} | {}", issue.line, issue.msg);
        }
        if issue.count > 1 {
            result += &format!(" (×{})", issue.count)
        }
    }
    for issue in &issues {
        for l in &issue.extra {
            if compact {
                let l = l.strip_prefix("--> ").unwrap_or(l);
                if issues.len() == 1 {
                    result.push('\n')
                } else {
                    result += &format!("\n{}>", issue.line)
                }
                if let Some((path, rest)) = l
                    .strip_prefix("File \"")
                    .and_then(|s| s.split_once("\", line "))
                {
                    result += &format!("{path}:{rest}")
                } else {
                    result += l
                }
            } else {
                result += &format!("\n  {} ↳ {l}", issue.line);
            }
        }
    }
    if let Some(s) = summary {
        result += &format!("\n{s}")
    }
    if with_source {
        result += &source(&issues, compact, recorded)
    }
    if !issues_only {
        activity(&text, &mut result, &mut partial);
    }
    Summary {
        text: result,
        partial,
    }
}
