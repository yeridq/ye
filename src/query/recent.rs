use crate::{
    Action, Cli, Report,
    cli::{Lines, Query},
    optimized, storage, workflow,
};
use std::{collections::HashMap, env, path::Path};

const MIN: usize = 512;
const REPEAT: &str = " shown above · --detail to repeat";

#[derive(Default)]
struct Seen(HashMap<usize, String>);

impl Seen {
    fn collect(&mut self, file: &Path, script: &str, out: &str) {
        let mut ranges = Vec::new();
        let single = !script.trim().contains([';', '\n']);
        let mut plain = false;
        for part in script.split(['\n', ';']) {
            let Some(words) = workflow::rewrite::tokens(part.trim()) else {
                continue;
            };
            let [program, op, path, rest @ ..] = words.as_slice() else {
                continue;
            };
            if !matches!(*program, "ye" | "ye.exe") {
                continue;
            }
            let same = workflow::rewrite::literal(path).map(Path::new) == Some(file);
            match (*op, rest) {
                ("read", []) if single => {
                    plain = true;
                    ranges.push((Lines(1, usize::MAX), same));
                }
                ("read", [span] | ["-L" | "--lines", span]) => {
                    let Ok(span) = span.parse::<Lines>() else {
                        return;
                    };
                    ranges.push((span, same));
                }
                ("read", ["-s" | "--symbol", _]) if single => {
                    if let Some((label, _)) = out.split_once(' ')
                        && let Ok(n) = label.parse::<usize>()
                    {
                        ranges.push((Lines(n, usize::MAX), same));
                    }
                }
                ("slice", spans) => {
                    if let Ok(spans) = spans
                        .iter()
                        .map(|s| s.parse::<Lines>())
                        .collect::<Result<Vec<_>, _>>()
                    {
                        ranges.extend(spans.into_iter().map(|s| (s, same)));
                    } else {
                        return;
                    }
                }
                ("read", _) => return,
                _ => {}
            }
        }
        if !ranges.iter().any(|(_, same)| *same) {
            return;
        }
        let omit_first = single && (plain || ranges.len() > 1);
        let mut ranges = ranges.into_iter().peekable();
        let mut active = None;
        for (i, raw) in out.lines().enumerate() {
            if raw.starts_with("… truncated") {
                active = None;
                continue;
            }
            let line = raw.strip_prefix("read:").unwrap_or(raw);
            let skip = line
                .strip_prefix("… ")
                .and_then(|s| s.strip_suffix(REPEAT))
                .and_then(|s| s.parse::<Lines>().ok());
            let mut unnumbered = false;
            let (span, same, n, resume) = if let Some(next) = active.take() {
                next
            } else {
                let Some(&(span, same)) = ranges.peek() else {
                    break;
                };
                unnumbered =
                    i == 0 && omit_first && span.0 == 1 && (plain || !raw.starts_with("read:"));
                let Some(n) = skip.map(|s| s.0).or_else(|| {
                    if unnumbered {
                        Some(1)
                    } else {
                        line.split_once(' ')?.0.parse().ok()
                    }
                }) else {
                    continue;
                };
                if span.0 != n {
                    continue;
                }
                ranges.next();
                (span, same, n, false)
            };
            if let Some(Lines(from, last)) = skip {
                if from == n && last < span.1 {
                    active = Some((span, same, last + 1, true));
                }
                continue;
            }
            let source = if resume || (!plain && !unnumbered && (n - span.0).is_multiple_of(10)) {
                let Some(body) = line.strip_prefix(&format!("{n} ")) else {
                    continue;
                };
                body
            } else {
                raw
            };
            if same {
                self.0.entry(n).or_insert_with(|| source.to_owned());
            }
            if n < span.1 {
                active = Some((span, same, n + 1, false));
            }
        }
    }

    fn shorten(&mut self, span: Option<Lines>, text: &str, share: bool) -> Option<String> {
        let first = span.map_or(1, |s| s.0);
        let mut result = String::new();
        let mut hidden = false;
        let mut known = None;
        let mut offset = 0;
        let mut next = first;
        let mut resume = false;
        for raw in text.split_inclusive('\n').chain(std::iter::once("")) {
            let numbered = span.is_some() && (next - first).is_multiple_of(10);
            let mut source = raw.strip_suffix('\n').unwrap_or(raw);
            if numbered && !raw.is_empty() {
                source = source.strip_prefix(&format!("{next} "))?;
            }
            if !raw.is_empty() && self.0.get(&next).is_some_and(|s| s == source) {
                known.get_or_insert((next, offset));
            } else {
                if share && !raw.is_empty() {
                    self.0.insert(next, source.to_owned());
                }
                if let Some((from, start)) = known.take() {
                    if offset - start >= MIN {
                        result.push_str(&format!("… {from}-{}{REPEAT}", next - 1));
                        if !raw.is_empty() {
                            result.push('\n');
                        }
                        hidden = true;
                        resume = true;
                    } else {
                        result.push_str(&text[start..offset]);
                    }
                }
                if resume && !numbered && !raw.is_empty() {
                    result.push_str(&format!("{next} "));
                }
                resume = false;
                result.push_str(raw);
            }
            offset += raw.len();
            next = next.checked_add(1)?;
        }
        (hidden && result.len() < text.len()).then_some(result)
    }
}

pub(super) fn reduce(cli: &Cli, file: &Path, sections: &mut [(Option<Lines>, &mut String)]) -> u64 {
    if !matches!(
        cli.action,
        Action::Query(Query::Read { .. }) | Action::Slice { .. }
    ) || !sections.iter().any(|(_, s)| s.len() >= MIN)
        || sections.iter().any(|(span, s)| {
            s.contains(['\x1b'])
                || s.contains('\r') && span.is_some()
                || s.len() > (cli.budget as usize).saturating_mul(4)
                || (span.is_none() && s.chars().count() >= cli.budget as usize)
        })
        || !optimized::codex_display(cli, "read")
    {
        return 0;
    }
    let share = sections.len() > 1
        && sections
            .iter()
            .map(|(_, s)| s.chars().count() + 8)
            .sum::<usize>()
            <= cli.budget as usize;
    let mut seen = Seen::default();
    if storage::recent::visit(|script, out, _| seen.collect(file, script, out)).is_none() {
        seen.0.clear();
    }
    if seen.0.is_empty() && !share {
        return 0;
    }
    let before = sections.iter().map(|(_, text)| text.len() as u64).sum();
    let mut changed = false;
    for (span, text) in sections {
        let clean = text.contains('\r').then(|| text.replace("\r\n", "\n"));
        if let Some(shorter) = seen.shorten(*span, clean.as_deref().unwrap_or(text), share) {
            **text = shorter;
            changed = true;
        }
    }
    if changed { before } else { 0 }
}

pub(crate) fn exact(cli: &Cli, report: &mut Report, text: &mut String) {
    let part = match &cli.action {
        Action::Query(Query::Read { .. }) | Action::Slice { .. }
            if report.truncated && report.captured == 0 =>
        {
            "read"
        }
        Action::Query(Query::Def { .. } | Query::Map { .. } | Query::Locate { .. }) => "navigation",
        Action::Query(Query::Find(search))
            if !search.plain && !search.count && !search.files_with_matches =>
        {
            "search"
        }
        Action::Tools { check: false, .. } => "codex",
        _ => return,
    };
    if text.len() < MIN || report.code != 0 || !optimized::codex_display(cli, part) {
        return;
    }
    let notice = if report.truncated {
        format!(
            "… same truncated {} preview shown above · --raw to expand",
            cli.action.name()
        )
    } else {
        format!("… same {} result{REPEAT}", cli.action.name())
    };
    let args: Vec<_> = env::args_os().skip(1).collect();
    let mut repeated = None;
    let checked = storage::recent::visit(|script, out, complete| {
        if repeated.is_some() {
            return;
        }
        let Some(words) = workflow::rewrite::tokens(script.trim()) else {
            return;
        };
        let Some((program, rest)) = words.split_first() else {
            return;
        };
        if matches!(*program, "ye" | "ye.exe")
            && rest.len() == args.len()
            && rest
                .iter()
                .zip(&args)
                .all(|(word, arg)| workflow::rewrite::literal(word).is_some_and(|s| s == arg))
        {
            if complete && out.trim_end() == notice {
                return;
            }
            repeated = Some(complete && out.lines().eq(text.lines()));
        }
    });
    if checked.is_some() && repeated == Some(true) {
        report.captured = text.len() as u64;
        *text = notice;
    }
}

pub(super) fn read(cli: &Cli, file: &Path, span: Option<Lines>, mut text: String) -> Report {
    let captured = reduce(cli, file, &mut [(span, &mut text)]);
    Report {
        captured,
        ..Report::ok(text)
    }
}
