use crate::{Report, cli::Cli, logs::Record};
use anyhow::{Context, Result, ensure};
use clap::Args;
use regex::RegexBuilder;
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, BufRead, BufReader, Write},
    path::PathBuf,
    str::FromStr,
};

#[derive(Clone)]
struct Columns(Vec<(usize, usize)>);

impl FromStr for Columns {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut ranges = Vec::new();
        for part in value.split(',') {
            let (start, end) = part.split_once('-').unwrap_or((part, part));
            let first = if start.is_empty() {
                1
            } else {
                start.parse().map_err(|_| "invalid column")?
            };
            let last = if end.is_empty() {
                usize::MAX
            } else {
                end.parse().map_err(|_| "invalid column")?
            };
            if first == 0 || last < first || start.is_empty() && end.is_empty() {
                return Err("expected positive columns like 1,3-5,8-");
            }
            ranges.push((first, last));
        }
        Ok(Self(ranges))
    }
}

impl Columns {
    fn contains(&self, n: usize) -> bool {
        self.0.iter().any(|&(first, last)| first <= n && n <= last)
    }
}

#[derive(Args, Default)]
#[group(id = "selection", multiple = true)]
pub struct Selection {
    #[arg(long, help = "Skip the first N matches", value_name = "N")]
    skip: Option<usize>,
    #[arg(long, help = "Take the first N remaining matches", value_name = "N")]
    head: Option<usize>,
    #[arg(long, help = "Keep the last N of those matches", value_name = "N")]
    tail: Option<usize>,
    #[arg(
        long,
        short = 'f',
        conflicts_with = "chars",
        allow_hyphen_values = true,
        help = "Choose fields by one-based positions like 1,3-5,8-"
    )]
    fields: Option<Columns>,
    #[arg(long, short = 'D', requires = "fields", value_parser = clap::builder::NonEmptyStringValueParser::new(), help = "Field separator, default TAB")]
    delimiter: Option<String>,
    #[arg(
        long,
        visible_alias = "cut",
        allow_hyphen_values = true,
        help = "Choose Unicode characters by one-based positions like 1-80"
    )]
    chars: Option<Columns>,
}

impl Selection {
    pub fn cut(ranges: &str, delimiter: Option<String>, chars: bool) -> Result<Self> {
        let positions = ranges.parse().map_err(anyhow::Error::msg)?;
        Ok(if chars {
            Self {
                chars: Some(positions),
                ..Self::default()
            }
        } else {
            Self {
                fields: Some(positions),
                delimiter,
                ..Self::default()
            }
        })
    }

    pub fn active(&self) -> bool {
        self.head.is_some()
            || self.tail.is_some()
            || self.skip.is_some()
            || self.fields.is_some()
            || self.chars.is_some()
    }

    pub fn project(&self, line: &str) -> String {
        if let Some(fields) = &self.fields {
            let delimiter = self.delimiter.as_deref().unwrap_or("\t");
            if line.contains(delimiter) {
                return line
                    .split(delimiter)
                    .enumerate()
                    .filter_map(|(i, s)| fields.contains(i + 1).then_some(s))
                    .collect::<Vec<_>>()
                    .join(delimiter);
            }
        }
        if let Some(chars) = &self.chars {
            return line
                .chars()
                .enumerate()
                .filter_map(|(i, c)| chars.contains(i + 1).then_some(c))
                .collect();
        }
        line.to_owned()
    }

    pub fn window<T>(&self) -> Window<T> {
        Window {
            skip: self.skip.unwrap_or_default(),
            remaining: self.head.unwrap_or(usize::MAX),
            tail: self.tail,
            pending: VecDeque::new(),
        }
    }
}

pub struct Window<T> {
    skip: usize,
    remaining: usize,
    tail: Option<usize>,
    pub pending: VecDeque<T>,
}

impl<T> Window<T> {
    pub fn done(&self) -> bool {
        self.remaining == 0 || self.tail == Some(0)
    }

    pub fn push(&mut self, build: impl FnOnce() -> T) -> Option<T> {
        if self.done() {
            return None;
        }
        if self.skip > 0 {
            self.skip -= 1;
            return None;
        }
        self.remaining -= 1;
        let row = build();
        if let Some(limit) = self.tail {
            if self.pending.len() == limit {
                self.pending.pop_front();
            }
            self.pending.push_back(row);
            None
        } else {
            Some(row)
        }
    }
}

#[derive(Args)]
pub struct Filter {
    #[arg(default_value = "-", help = "UTF-8 file or - for stdin")]
    pub(crate) file: PathBuf,
    #[arg(
        short = 'e',
        long = "match",
        value_name = "PATTERN",
        help = "Select lines matching this regex"
    )]
    pattern: Option<String>,
    #[arg(short = 'i', long, requires = "pattern")]
    ignore_case: bool,
    #[arg(short = 'F', long, requires = "pattern")]
    fixed_strings: bool,
    #[arg(short = 'v', long, requires = "pattern")]
    invert: bool,
    #[arg(
        long,
        requires = "pattern",
        conflicts_with = "invert",
        help = "Replace matches before selecting columns, with $1 for the first capture"
    )]
    replace: Option<String>,
    #[command(flatten)]
    selection: Selection,
    #[arg(long, help = "Sort selected rows in Unicode order")]
    sort: bool,
    #[arg(
        long,
        help = "Collapse consecutive duplicate rows after optional sorting"
    )]
    unique: bool,
    #[arg(short, long, help = "Return only the final row count")]
    count: bool,
}

fn process(
    input: impl BufRead,
    mut output: impl Write,
    options: &Filter,
    cli: &Cli,
) -> Result<Report> {
    let re = options
        .pattern
        .as_ref()
        .map(|pattern| {
            let pattern = if options.fixed_strings {
                regex::escape(pattern)
            } else {
                pattern.clone()
            };
            RegexBuilder::new(&pattern)
                .case_insensitive(options.ignore_case)
                .build()
        })
        .transpose()?;
    let mut window = options.selection.window();
    let mut sorted = Vec::new();
    let mut last = None;
    let mut count = 0usize;
    let mut text = String::new();
    let cap = (cli.budget as usize).saturating_mul(4).max(64 * 1024);
    let mut failures = Vec::new();
    let mut tail = VecDeque::<String>::new();
    let mut overflow = 0usize;
    let mut emit = |line: String| -> io::Result<()> {
        if options.unique && last.as_ref() == Some(&line) {
            return Ok(());
        }
        if !options.count {
            if cli.raw {
                writeln!(output, "{line}")?;
            } else if text.len() >= cap {
                overflow += 1;
                if tail.len() == 3
                    && let Some(previous) = tail.pop_front()
                    && failures.len() < 4
                    && Record::parse(&previous, &[]).failed
                {
                    failures.push(previous);
                }
                tail.push_back(line.clone());
            } else {
                if count != 0 {
                    text.push('\n');
                }
                text.push_str(&line);
            }
        }
        count += 1;
        if options.unique {
            last = Some(line);
        }
        Ok(())
    };
    let mut lines = input.lines();
    while !window.done() {
        let Some(line) = lines.next() else { break };
        let line = line?;
        if let Some(re) = &re
            && re.is_match(&line) == options.invert
        {
            continue;
        }
        if let Some(row) = window.push(|| {
            if let (Some(re), Some(replacement)) = (&re, &options.replace) {
                options
                    .selection
                    .project(&re.replace_all(&line, replacement.as_str()))
            } else {
                options.selection.project(&line)
            }
        }) {
            if options.sort {
                sorted.push(row);
            } else {
                emit(row)?;
            }
        }
    }
    if options.sort {
        sorted.extend(window.pending);
        sorted.sort_unstable();
        for row in sorted {
            emit(row)?;
        }
    } else {
        for row in window.pending {
            emit(row)?;
        }
    }
    if overflow > 0 {
        let skipped = overflow - failures.len() - tail.len();
        if skipped > 0 {
            text.push_str(&format!("\n… {skipped} matches omitted"));
        }
        for row in failures.into_iter().chain(tail) {
            text.push('\n');
            text.push_str(&row);
        }
    }
    if options.count {
        text = count.to_string();
    }
    Ok(Report {
        truncated: overflow > 0,
        passthrough: !options.count && (cli.raw || (count == 0 && !cli.json)),
        ..Report::ok(text)
    })
}

pub fn run(options: &Filter, cli: &Cli) -> Result<Report> {
    let input: Box<dyn BufRead> = if options.file.as_os_str() == "-" {
        Box::new(io::stdin().lock())
    } else {
        let file = File::open(&options.file).with_context(|| options.file.display().to_string())?;
        ensure!(!file.metadata()?.is_dir(), "expected a text file");
        Box::new(BufReader::new(file))
    };
    if !cli.raw {
        return process(input, io::sink(), options, cli);
    }
    match process(input, io::stdout().lock(), options, cli) {
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe) =>
        {
            Ok(Report {
                passthrough: true,
                ..Default::default()
            })
        }
        other => other,
    }
}
