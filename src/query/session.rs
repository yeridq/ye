use super::{BatchOp, Cli, Index, Report, Snapshot, one};
use crate::replies::{Replies, Slot};
use anyhow::{Result, ensure};
use clap::Parser;
use serde::Deserialize;
use std::{
    collections::VecDeque,
    fs,
    io::{self, BufRead, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

const FRAME: usize = 64 * 1024;
const FILE: u64 = 512 * 1024;
const CAPACITY: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Cache(Mutex<VecDeque<(PathBuf, Arc<Snapshot>)>>);

impl Cache {
    pub(super) fn snapshot(&self, path: &Path) -> Option<Arc<Snapshot>> {
        let meta = fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > FILE {
            return None;
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        fs::File::open(path)
            .ok()?
            .take(FILE + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > FILE as usize {
            return None;
        }
        let mut entries = self.0.lock().ok()?;
        let value = entries
            .iter()
            .position(|(p, _)| p == path)
            .and_then(|pos| entries.remove(pos))
            .map(|(_, old)| old)
            .filter(|old| old.bytes == bytes)
            .unwrap_or_else(|| {
                Arc::new(Snapshot {
                    bytes,
                    ..Default::default()
                })
            });
        entries.push_back((path.to_owned(), value.clone()));
        let mut used = entries.iter().map(|(_, v)| v.bytes.len()).sum::<usize>();
        while entries.len() > 256 || used > CAPACITY {
            used -= entries.pop_front()?.1.bytes.len();
        }
        Some(value)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    args: Vec<String>,
    if_none_match: Option<String>,
    slot: Option<Slot>,
    #[serde(default)]
    text_only: bool,
}

fn options(cli: &Cli, text: bool) -> Cli {
    Cli {
        action: crate::cli::Action::Session { text_only: text },
        cwd: None,
        no_store: cli.no_store,
        store: false,
        json: !text,
        raw: false,
        detail: cli.detail,
        explicit_budget: cli.explicit_budget,
        budget: cli.budget,
        inside_task: false,
        plain_read: text,
    }
}

fn operation(args: &[String]) -> Result<BatchOp> {
    if matches!(
        args.first().map(String::as_str),
        Some("read" | "find" | "status" | "diff")
    ) && let Some(cli) = Cli::common_command(args.iter().map(Into::into))
        && let crate::cli::Action::Query(op) = cli.action
    {
        return Ok(BatchOp { op });
    }
    Ok(BatchOp::try_parse_from(
        std::iter::once("ye").chain(args.iter().map(String::as_str)),
    )?)
}

fn answer(
    request: Request,
    line: &[u8],
    cli: &Cli,
    plain: &Cli,
    cache: &Option<Arc<Cache>>,
    previous: &mut Option<(Vec<String>, BatchOp)>,
    replies: &mut Replies,
) -> Result<(String, i32)> {
    let started = Instant::now();
    ensure!(
        request.slot.is_none() || (!cli.plain_read && request.if_none_match.is_none()),
        "slot requires JSON framing without if_none_match"
    );
    ensure!(
        !(request.text_only || cli.plain_read) || request.if_none_match.is_none(),
        "text_only cannot be combined with if_none_match"
    );
    let op = match previous.take() {
        Some((args, op)) if args == request.args => op,
        _ => operation(&request.args)?,
    };
    let index = Index {
        cache: cache.clone(),
        ..Default::default()
    };
    let options = if request.text_only { plain } else { cli };
    let mut result = one(&op.op, &index, options).unwrap_or_else(Report::error);
    let rendered = result.render(cli)?;
    let baseline = rendered.len();
    let (output, repeated) = if !cli.plain_read && result.code == 0 && !result.truncated {
        if let Some(slot) = request.slot
            && replies.unchanged(slot, line, rendered.as_bytes())
        {
            ("null".to_string(), true)
        } else if request.text_only {
            (serde_json::to_string(&result.text)?, false)
        } else {
            conditional(&request, rendered, cli.budget as usize)?
        }
    } else {
        (rendered, false)
    };
    if !cli.no_store {
        *previous = Some((request.args, op));
        result.captured = baseline as u64;
        crate::storage::track(
            if repeated {
                "session-unchanged"
            } else {
                "session"
            },
            &result,
            output.len(),
            started.elapsed(),
            None,
        );
    }
    let code = if result.truncated && result.code == 0 {
        2
    } else {
        result.code
    };
    Ok((output, code))
}

fn conditional(request: &Request, rendered: String, limit: usize) -> Result<(String, bool)> {
    let mut bytes = serde_json::to_vec(&request.args)?;
    bytes.extend_from_slice(rendered.as_bytes());
    let tag = crate::storage::fingerprint(&bytes);
    if request.if_none_match.as_ref() == Some(&tag) {
        return Ok((
            serde_json::json!({"code":0,"unchanged":true,"tag":tag}).to_string(),
            true,
        ));
    }
    let suffix = format!(r#","tag":"{tag}"}}"#);
    if rendered.chars().count() + suffix.len() > limit {
        return Ok((rendered, false));
    }
    let mut tagged = rendered;
    tagged.pop();
    tagged.push_str(&suffix);
    Ok((tagged, false))
}

pub(crate) fn serve(cli: &Cli) -> Result<Report> {
    ensure!(
        !cli.raw && !cli.store,
        "session uses JSON lines without replay"
    );
    let cache = (!cli.no_store).then(|| Arc::new(Cache::default()));
    let plain = options(cli, true);
    let json = options(cli, false);
    let automatic = cli.compact() && crate::optimized::enabled();
    let text = matches!(cli.action, crate::cli::Action::Session { text_only: true })
        || (automatic && io::stdout().is_terminal());
    let mut reader = io::stdin().lock();
    let mut writer = io::stdout().lock();
    let mut line = Vec::new();
    let mut previous = None;
    let mut replies = Replies::default();
    let mut code = 0;
    let mut number = 0u64;
    loop {
        line.clear();
        if reader
            .by_ref()
            .take(FRAME as u64 + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        number += 1;
        let mut prefix = line.iter().copied().filter(|b| !b.is_ascii_whitespace());
        let array = prefix.next() == Some(b'[') && prefix.next() != Some(b'[');
        let cli = if text || (automatic && array) {
            &plain
        } else {
            &json
        };
        let response = if line.len() > FRAME {
            if !line.ends_with(b"\n") {
                reader.skip_until(b'\n')?;
            }
            Err(anyhow::anyhow!("request exceeds 64 KiB"))
        } else {
            let request = if array {
                serde_json::from_slice(&line).map(|args| Request {
                    args,
                    if_none_match: None,
                    slot: None,
                    text_only: false,
                })
            } else {
                serde_json::from_slice(&line)
            };
            request.map_err(Into::into).and_then(|request| {
                answer(
                    request,
                    &line,
                    cli,
                    &plain,
                    &cache,
                    &mut previous,
                    &mut replies,
                )
            })
        };
        let (text, status) = response.unwrap_or_else(|e| {
            let mut report = Report::error(e);
            (report.render(cli).expect("serializable error"), 2)
        });
        if status != 0 {
            replies.clear();
        }
        if cli.plain_read && status != 0 {
            if code == 0 {
                code = status;
            }
            writeln!(
                io::stderr().lock(),
                "session request {number} (exit {status}): {text}"
            )?;
            continue;
        }
        writeln!(writer, "{text}")?;
        writer.flush()?;
    }
    Ok(Report {
        code,
        passthrough: true,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_files_lose_their_index() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["a.rs", "b.rs"].map(|s| dir.path().join(s));
        let cache = Cache::default();
        let [a, b] = paths.each_ref().map(|p| {
            fs::write(p, "fn a() {}").unwrap();
            let file = cache.snapshot(p).unwrap();
            file.declarations(p).unwrap();
            file
        });
        fs::write(&paths[0], "fn b() {}").unwrap();
        let new = cache.snapshot(&paths[0]).unwrap();
        assert!(!Arc::ptr_eq(&a, &new));
        assert!(
            new.declarations(&paths[0])
                .unwrap()
                .get(&paths[0], "b")
                .is_ok()
        );
        assert!(Arc::ptr_eq(&b, &cache.snapshot(&paths[1]).unwrap()));
        fs::remove_file(&paths[0]).unwrap();
        assert!(cache.snapshot(&paths[0]).is_none());
    }
}
