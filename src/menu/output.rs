use crate::{cli::Mode, runner, storage, text};
use clap::ValueEnum;
use crossterm::event::KeyCode;
use process_wrap::std::*;
use std::{
    io,
    path::Path,
    process::{Command, Stdio},
    thread::{self, JoinHandle},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

struct Job {
    child: Box<dyn ChildWrapper>,
    reader: JoinHandle<runner::Capture>,
}

impl Job {
    fn spawn(mut command: Command) -> io::Result<Self> {
        let (reader, writer) = io::pipe()?;
        command
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer);
        let mut cmd = CommandWrap::from(command);
        #[cfg(windows)]
        cmd.wrap(JobObject);
        #[cfg(unix)]
        cmd.wrap(ProcessGroup::leader());
        cmd.wrap(KillOnDrop);
        let child = cmd.spawn()?;
        let reader = thread::spawn(move || runner::drain(reader, None::<io::Sink>, true));
        Ok(Self { child, reader })
    }
}

pub(super) enum Row {
    Text(String),
    Tracking(&'static str),
    Metric(String, String),
    Heading(&'static str),
}

impl Row {
    fn metric(label: &str, value: impl ToString) -> Self {
        Self::Metric(label.into(), value.to_string())
    }

    fn tokens(label: &str, tokens: Option<i128>) -> Self {
        let Some(tokens) = tokens else {
            return Self::metric(label, "Unavailable");
        };
        let mut digits = tokens.unsigned_abs().to_string();
        for i in (1..digits.len()).rev().skip(2).step_by(3) {
            digits.insert(i, ',');
        }
        let sign = if tokens < 0 { "-" } else { "" };
        Self::metric(label, format!("~{sign}{digits}"))
    }
}

#[derive(Default)]
pub(super) struct Output {
    pub title: String,
    pub stats: bool,
    pub all: bool,
    pub failed: bool,
    pub lines: Vec<Row>,
    pub offset: usize,
    pub visible: usize,
    pub show_art: bool,
    pub top: usize,
    job: Option<Job>,
    stats_job: Option<JoinHandle<anyhow::Result<storage::Statistics>>>,
    text: String,
    size: (u16, u16),
}

impl Output {
    pub fn start(cmd: Command, args: &[String], line: &str, session: Option<&Path>) -> Self {
        if args == ["stats"] || args == ["stats", "--all"] {
            return Self::load_statistics(true, session, false);
        }
        if args == ["stats", "--local"] {
            return Self::load_statistics(false, session, false);
        }
        if args[0] == "stats"
            && args.len() <= 2
            && let Ok(mode) = args.get(1).map(|s| Mode::from_str(s, false)).transpose()
        {
            return Self::statistics(storage::statistics(mode, session));
        }
        let title = if args == ["doctor"] {
            "DOCTOR".into()
        } else {
            format!("ye › {line}")
        };
        let mut output = Self {
            title,
            ..Self::default()
        };
        match Job::spawn(cmd) {
            Ok(job) => output.job = Some(job),
            Err(err) => output.fail(err),
        }
        output
    }

    pub fn load_statistics(all: bool, session: Option<&Path>, history: bool) -> Self {
        let mut output = Self {
            title: "STATISTICS".into(),
            stats: true,
            all,
            ..Self::default()
        };
        let session = session.map(Path::to_owned);
        match thread::Builder::new().spawn(move || {
            if all {
                storage::all_statistics(history)
            } else {
                storage::workspace_statistics(None, session.as_deref(), history)
            }
        }) {
            Ok(job) => output.stats_job = Some(job),
            Err(err) => output.fail(err),
        }
        output
    }

    pub fn statistics(result: anyhow::Result<storage::Statistics>) -> Self {
        let mut output = Self {
            title: "STATISTICS".into(),
            stats: true,
            ..Self::default()
        };
        match result {
            Ok(s) => {
                output.lines = vec![
                    Row::Tracking(s.status),
                    Row::metric("Switch estimates", s.personalization),
                    Row::Text(String::new()),
                    Row::Heading("TOKEN ESTIMATES"),
                    Row::tokens("Ye output", Some(i128::from(s.tokens_used))),
                    Row::tokens("Direct savings", Some(s.tokens_saved)),
                    Row::tokens("Reuse savings", s.cumulative().map(|_| s.tokens_reused)),
                    Row::tokens("Cumulative saved", s.cumulative()),
                    Row::metric("Matched changes", format!("{} / {}", s.matched, s.changed)),
                ];
                if let Some(p) = s.projection {
                    output.lines.push(Row::Text(String::new()));
                    output.lines.push(Row::Heading("HISTORY PROJECTION"));
                    if p.calls > 0 {
                        output.lines.extend([
                            Row::tokens("Older reuse", Some(p.extra)),
                            Row::tokens("Projected total", Some(p.total)),
                            Row::metric("Older changes", p.changes),
                            Row::metric("Ye calls sampled", p.calls),
                            Row::metric("Workspaces sampled", p.workspaces),
                        ]);
                    } else {
                        output.lines.push(Row::Text("No eligible history".into()));
                    }
                }
                output.lines.extend([
                    Row::Text(String::new()),
                    Row::metric("Commands", s.commands),
                    Row::metric("Total time", format!("{} ms", s.ms)),
                    Row::metric("Nonzero exits", s.failures),
                    Row::metric("Truncated", s.cuts),
                    Row::metric("Replays", s.replays),
                    Row::metric("Native fallbacks", s.fallbacks),
                    Row::Text(String::new()),
                    Row::metric("Captured bytes", s.bytes),
                    Row::metric("Rendered bytes", s.returned),
                    Row::metric("Expanded captures", s.expanded),
                ]);
                if let Some(n) = s.workspaces {
                    output.all = true;
                    output.title = "STATISTICS / ALL WORKSPACES".into();
                    output.lines.splice(..2, [Row::metric("Workspaces", n)]);
                }
                if s.full {
                    output.lines.push(Row::Heading(if s.workspaces.is_some() {
                        "Some workspace logs are full"
                    } else {
                        "Metrics full · ye stats reset"
                    }));
                }
                if !s.counts.is_empty() {
                    output.lines.push(Row::Text(String::new()));
                    output.lines.push(Row::Heading("BY COMMAND"));
                    for (op, n) in s.counts {
                        output.lines.push(Row::Metric(op, n.to_string()));
                    }
                }
            }
            Err(err) => output.fail(io::Error::other(err)),
        }
        output
    }

    fn fail(&mut self, error: io::Error) {
        self.failed = true;
        self.text = error.to_string();
    }

    pub fn running(&self) -> bool {
        self.job.is_some() || self.stats_job.is_some()
    }

    fn poll(&mut self) {
        if self.stats_job.as_ref().is_some_and(|job| job.is_finished()) {
            let result = self
                .stats_job
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Statistics interrupted")));
            *self = Self::statistics(result);
            return;
        }
        let Some(job) = &mut self.job else { return };
        match job.child.try_wait() {
            Ok(None) => return,
            Ok(Some(_)) if !job.reader.is_finished() => return,
            Ok(Some(status)) => {
                self.failed = !status.success();
                let capture = self.job.take().unwrap().reader.join().unwrap();
                self.text = text::clean(&capture.buf).replace('\t', "    ");
                if capture.failed {
                    self.text.push_str("\nOutput incomplete");
                }
                if self.failed {
                    self.text.push_str(&format!("\n{status}"));
                } else if self.text.trim().is_empty() {
                    self.text = "Done".into();
                }
            }
            Err(error) => {
                self.job = None;
                self.fail(error);
            }
        }
        self.size = (0, 0);
    }

    pub fn update(&mut self, size: (u16, u16)) {
        self.poll();
        if size == self.size {
            return;
        }
        self.size = size;
        let (pad, split, body) = super::view::layout(size, true);
        self.show_art = self.stats
            || (self.title.width() <= split.saturating_sub(pad)
                && self.text.lines().count() + 2 <= body
                && self
                    .text
                    .lines()
                    .all(|s| s.width() <= split.saturating_sub(pad)));
        let (_, right, _) = super::view::layout(size, self.show_art);
        let width = right.saturating_sub(pad).max(1);
        if !self.stats || self.failed {
            self.lines.clear();
            for line in self.text.lines() {
                let mut start = 0;
                let mut used = 0;
                for (i, ch) in line.char_indices() {
                    let w = ch.width().unwrap_or(0);
                    if used + w > width && used > 0 {
                        self.lines.push(Row::Text(line[start..i].to_owned()));
                        start = i;
                        used = 0;
                    }
                    used += w;
                }
                self.lines.push(Row::Text(line[start..].to_owned()));
            }
        }
        self.top = if self.show_art && width >= super::view::LOGO_WIDTH && body >= 22 {
            7 + (body.saturating_sub(self.lines.len() + 9) / 2).min(4)
        } else {
            0
        };
        self.visible = body.saturating_sub(self.top + 2).max(1);
        self.offset = self
            .offset
            .min(self.lines.len().saturating_sub(self.visible));
    }

    pub fn key(&mut self, code: KeyCode) {
        self.offset = match code {
            KeyCode::Up => self.offset.saturating_sub(1),
            KeyCode::Down => self.offset.saturating_add(1),
            KeyCode::PageUp => self.offset.saturating_sub(self.visible),
            KeyCode::PageDown => self.offset.saturating_add(self.visible),
            KeyCode::Home => 0,
            KeyCode::End => self.lines.len(),
            _ => self.offset,
        }
        .min(self.lines.len().saturating_sub(self.visible));
    }
}
