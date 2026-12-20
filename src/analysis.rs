use crate::{
    Report,
    cli::{Cli, Run},
    runner,
};
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use std::{path::PathBuf, time::Instant};
mod data;
mod source;
pub use source::syntax;

#[derive(Subcommand)]
pub enum Analyze {
    #[command(about = "Match syntax subtrees with $NAME placeholders")]
    Ast {
        pattern: String,
        #[arg(default_value = ".")]
        path: PathBuf,
        #[command(flatten)]
        filters: crate::discovery::Filters,
    },
    #[command(about = "Show changed JSON pointers and values")]
    Jdiff { before: PathBuf, after: PathBuf },
    #[command(about = "Query YAML, TOML, XML, JSON or CSV using jq expressions")]
    Yq {
        filter: String,
        #[arg(default_value = "-")]
        file: PathBuf,
        #[arg(short = 'p', long)]
        format: Option<String>,
        #[arg(short = 'r', long)]
        raw_output: bool,
    },
    #[command(about = "Compare explicit commands with warmups and median timings")]
    Bench {
        #[arg(long,num_args=1..,required=true)]
        compare: Vec<String>,
        #[arg(long,default_value_t=5,value_parser=clap::value_parser!(u32).range(1..=1000))]
        runs: u32,
        #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u32).range(0..=100))]
        warmup: u32,
        #[arg(long,default_value_t=60,value_parser=clap::value_parser!(u64).range(1..))]
        timeout: u64,
    },
    #[command(about = "Select, summarize or join CSV columns")]
    Csv {
        #[command(subcommand)]
        command: data::Csv,
    },
    #[command(about = "Count lines by language and rank files by branch points")]
    Scc {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long, default_value_t = 10)]
        top: usize,
        #[command(flatten)]
        filters: crate::discovery::Filters,
    },
    #[command(about = "Check spelling in source identifiers")]
    Typos {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[command(flatten)]
        filters: crate::discovery::Filters,
    },
}
impl Analyze {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Ast { .. } => "ast",
            Self::Jdiff { .. } => "jdiff",
            Self::Yq { .. } => "yq",
            Self::Bench { .. } => "bench",
            Self::Csv { .. } => "csv",
            Self::Scc { .. } => "scc",
            Self::Typos { .. } => "typos",
        }
    }
    pub fn run(&self, cli: &Cli) -> Result<Report> {
        match self {
            Self::Ast {
                pattern,
                path,
                filters,
            } => source::scan(path, filters, source::Mode::Ast(pattern), cli),
            Self::Scc { path, top, filters } => {
                source::scan(path, filters, source::Mode::Count(*top), cli)
            }
            Self::Typos { path, filters } => source::scan(path, filters, source::Mode::Spell, cli),
            Self::Jdiff { before, after } => data::diff(before, after, cli),
            Self::Yq {
                filter,
                file,
                format,
                raw_output,
            } => data::query(filter, file, format.as_deref(), *raw_output, cli),
            Self::Csv { command } => command.run(),
            Self::Bench {
                compare,
                runs,
                warmup,
                timeout,
            } => bench(compare, *runs, *warmup, *timeout),
        }
    }
}
fn bench(commands: &[String], runs: u32, warmup: u32, timeout: u64) -> Result<Report> {
    let args = commands
        .iter()
        .map(|s| {
            let words = shell_words::split(s)?;
            ensure!(!words.is_empty(), "empty benchmark command");
            Ok(Run {
                remember: false,
                timeout: Some(timeout),
                argv: words.into_iter().map(Into::into).collect(),
                argv_file: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let cli = Cli::try_parse_from(["ye", "--no-store", "runs"]).context("benchmark settings")?;
    let session = runner::Session::new()?;
    let mut samples = vec![vec![]; args.len()];
    for round in 0..warmup + runs {
        for offset in 0..args.len() {
            let i = (offset + round as usize) % args.len();
            let start = Instant::now();
            let mut result = runner::capture(&session, &args[i], &cli, "bench")?;
            let ms = start.elapsed().as_secs_f64() * 1000.;
            if result.code != 0 {
                result.text = format!(
                    "command {} failed on round {}\n{}",
                    i + 1,
                    round + 1,
                    result.text
                );
                return Ok(result);
            }
            if round >= warmup {
                samples[i].push(ms)
            }
        }
    }
    let mut rows = vec![];
    let mut base = 0.;
    for (i, s) in samples.iter_mut().enumerate() {
        s.sort_by(f64::total_cmp);
        let n = s.len();
        let median = (s[(n - 1) / 2] + s[n / 2]) / 2.;
        if i == 0 {
            base = median
        }
        rows.push(format!(
            "#{} median {median:.3} ms min {:.3} ms max {:.3} ms {:.2}x baseline time n={runs}",
            i + 1,
            s[0],
            s[n - 1],
            median / base
        ));
    }
    Ok(Report::ok(rows.join("\n")))
}
