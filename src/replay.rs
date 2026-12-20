use crate::{
    Report,
    cli::{Cli, Lines, Stream},
    diagnostics,
    runner::heading,
    storage::{self, Log, Saved},
};
use anyhow::{Context, Result, ensure};
use std::{
    fmt::Write as _,
    fs::File,
    io::{self, Cursor, Read, Seek, Take, Write},
};

struct Combined {
    first: Take<Cursor<Vec<u8>>>,
    separator: bool,
}
impl Read for Combined {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.first.limit() != 0 {
            let n = self.first.read(buf)?;
            if n > 0 {
                self.separator = buf[n - 1] != b'\n';
            }
            return Ok(n);
        }
        if std::mem::take(&mut self.separator) {
            buf[0] = b'\n';
            return Ok(1);
        }
        self.first.get_mut().read(buf)
    }
}

pub(crate) fn select(saved: Saved, stream: Stream) -> Result<(Log, Box<dyn Read>)> {
    let Saved {
        log,
        mut reader,
        stdout,
        stderr,
        ..
    } = saved;
    let input: Box<dyn Read> = match stream {
        Stream::Stderr => {
            reader.seek_relative(stdout as i64)?;
            Box::new(reader.take(stderr))
        }
        Stream::Both if stderr > 0 => Box::new(Combined {
            first: reader.take(stdout),
            separator: false,
        }),
        _ => Box::new(reader.take(stdout)),
    };
    Ok((log, input))
}

pub fn summary(id: &str, compact: bool) -> Result<Report> {
    let saved = storage::open(id)?;
    let recorded = Some(saved.recorded);
    let (log, mut data) = select(saved, Stream::Both)?;
    let mut bytes = Vec::new();
    data.read_to_end(&mut bytes)?;
    let summary = diagnostics::summarize(&bytes, log.code != 0, true, compact, recorded);
    Ok(Report {
        truncated: log.incomplete || summary.partial,
        ..Report::ok(format!(
            "{}\n{}",
            heading(&log, Some(id), compact),
            summary.text
        ))
    })
}

pub fn last(failed: bool, lines: Option<Lines>, stream: Stream, cli: &Cli) -> Result<Report> {
    let (id, skipped) = storage::latest(failed)?;
    let mut report = replay(&id, lines, stream, cli)?;
    if skipped > 0 && !cli.raw {
        report
            .text
            .insert_str(0, &format!("Skipped {skipped} unreadable headers\n"));
        report.truncated = true;
    }
    Ok(report)
}

pub fn replay(input: &str, lines: Option<Lines>, stream: Stream, cli: &Cli) -> Result<Report> {
    let mut result = Report::default();
    let mut failed = false;
    let mut recorded = None;
    let mut data: Box<dyn Read> = if storage::is_id(input) {
        let saved = storage::open(input)?;
        result.run = Some(input.to_owned());
        result.truncated = saved.log.incomplete;
        result.capture.incomplete = saved.log.incomplete;
        failed = saved.log.code != 0;
        if !cli.raw {
            recorded = Some(saved.recorded);
            result.text = heading(&saved.log, Some(input), cli.compact()) + "\n";
        } else if saved.log.incomplete {
            eprintln!("INCOMPLETE CAPTURE");
        }
        if cli.raw && lines.is_none() && matches!(stream, Stream::Both) {
            let mut out = saved.reader.take(saved.stdout);
            io::copy(&mut out, &mut io::stdout().lock())?;
            io::copy(&mut out.into_inner(), &mut io::stderr().lock())?;
            result.passthrough = true;
            return Ok(result);
        }
        select(saved, stream)?.1
    } else {
        ensure!(matches!(stream, Stream::Both), "--stream requires a run ID");
        if input == "-" {
            Box::new(io::stdin())
        } else {
            Box::new(File::open(input).with_context(|| format!("cannot read {input}"))?)
        }
    };
    if cli.raw {
        let mut out = io::stdout().lock();
        match lines {
            Some(range) => raw_lines(&mut data, range, &mut out)?,
            None => {
                io::copy(&mut data, &mut out)?;
            }
        }
        result.passthrough = true;
    } else if let Some(range) = lines {
        filtered_lines(&mut data, range, &mut result.text, cli.budget as usize)?;
    } else {
        let mut bytes = Vec::new();
        data.read_to_end(&mut bytes)?;
        let summary = diagnostics::summarize(&bytes, failed, false, cli.compact(), recorded);
        result.truncated |= summary.partial;
        result.text += &summary.text;
    }
    Ok(result)
}

fn raw_lines(
    input: &mut dyn Read,
    Lines(start, end): Lines,
    out: &mut dyn Write,
) -> io::Result<()> {
    let mut buf = [0; 16384];
    let mut line = 1;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        for piece in buf[..n].split_inclusive(|b| *b == b'\n') {
            if line >= start {
                out.write_all(piece)?;
            }
            if piece.ends_with(b"\n") {
                if line == end {
                    return Ok(());
                }
                line += 1;
            }
        }
    }
}

struct Selection<'a> {
    lines: Lines,
    line: usize,
    at_start: bool,
    cr: bool,
    text: &'a mut String,
    max_bytes: usize,
}
impl Selection<'_> {
    fn prefix(&mut self) {
        if self.at_start {
            if self.line > self.lines.0 {
                self.text.push('\n');
            }
            let _ = write!(self.text, "{} | ", self.line);
            self.at_start = false;
        }
    }
}
impl vte::Perform for Selection<'_> {
    fn terminated(&self) -> bool {
        self.line > self.lines.1 || self.text.len() > self.max_bytes
    }
    fn print(&mut self, c: char) {
        self.cr = false;
        if self.line >= self.lines.0 && !self.terminated() && !c.is_control() {
            self.prefix();
            self.text.push(c);
        }
    }
    fn execute(&mut self, b: u8) {
        if self.terminated() {
            return;
        }
        let paired = self.cr && b == b'\n';
        self.cr = b == b'\r';
        if !paired && matches!(b, b'\r' | b'\n') {
            if self.line >= self.lines.0 {
                self.prefix();
            }
            self.line += 1;
            self.at_start = true;
        } else if b == b'\t' && self.line >= self.lines.0 {
            self.prefix();
            self.text.push('\t');
        }
    }
}
fn filtered_lines(
    input: &mut dyn Read,
    lines: Lines,
    text: &mut String,
    budget: usize,
) -> io::Result<()> {
    use vte::Perform;
    let mut selection = Selection {
        lines,
        line: 1,
        at_start: true,
        cr: false,
        text,
        max_bytes: budget.saturating_mul(4),
    };
    let mut parser = vte::Parser::new();
    let mut buf = [0; 16384];
    while !selection.terminated() {
        let n = input.read(&mut buf)?;
        if n == 0 {
            parser.advance(&mut selection, &[0]);
            break;
        }
        let _ = parser.advance_until_terminated(&mut selection, &buf[..n]);
    }
    Ok(())
}
