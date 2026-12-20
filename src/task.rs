use crate::{
    Item, Report,
    cli::{Action, Cli, Query},
    storage, tools,
};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct Task {
    #[arg(
        short,
        long,
        default_value = "ye.tasks.json",
        help = "Workflow definitions in the current directory"
    )]
    file: PathBuf,
    #[arg(long, help = "Run independent read-only steps concurrently")]
    parallel: bool,
    #[arg(long, conflicts_with_all = ["json", "detail", "raw"], help = "Join complete read steps in order without source numbering")]
    text_only: bool,
    #[command(subcommand)]
    action: Option<Operation>,
}

#[derive(Subcommand)]
enum Operation {
    #[command(about = "Store one command after -- or import a JSON array of argument arrays")]
    Save {
        name: String,
        #[arg(long, conflicts_with = "command")]
        steps: Option<PathBuf>,
        #[arg(long)]
        replace: bool,
        #[arg(trailing_var_arg=true,required_unless_present="steps",num_args=1..)]
        command: Vec<String>,
    },
    List,
    Show {
        name: String,
    },
    Remove {
        name: String,
    },
    #[command(
        about = "Run NAME with literal arguments for {1}, {2}, etc. The word run is optional"
    )]
    Run {
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(external_subcommand)]
    Named(Vec<String>),
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Definition {
    Single(Vec<String>),
    Steps(Vec<Vec<String>>),
}

impl Definition {
    fn steps(&self) -> &[Vec<String>] {
        match self {
            Self::Single(step) => std::slice::from_ref(step),
            Self::Steps(list) => list,
        }
    }
}

type Tasks = BTreeMap<String, Definition>;

fn load<T: serde::de::DeserializeOwned>(file: &Path) -> Result<T> {
    let bytes = fs::read(file).with_context(|| file.display().to_string())?;
    serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))
        .with_context(|| file.display().to_string())
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 80
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            && !name.starts_with('-'),
        "expected a short task name"
    );
    ensure!(
        !matches!(name, "save" | "list" | "show" | "remove" | "run" | "help"),
        "reserved task name"
    );
    Ok(())
}

fn placeholder(token: &str) -> Option<usize> {
    token.strip_prefix('{')?.strip_suffix('}')?.parse().ok()
}

fn parse(args: &[String], parent: &Cli, parallel: bool) -> Result<(Cli, &'static str)> {
    let mut cli =
        Cli::try_parse_from(std::iter::once("ye").chain(args.iter().map(String::as_str)))?;
    ensure!(
        cli.cwd.is_none() && !cli.raw && !cli.json && !cli.detail && !cli.store,
        "put working directory and output options before task"
    );
    cli.inside_task = true;
    cli.no_store |= parent.no_store;
    cli.budget = if parent.raw { u32::MAX } else { parent.budget };
    cli.explicit_budget = true;
    let name = match &cli.action {
        Action::Tool(tool) => tools::task_tool(&tool.argv, parallel)?,
        Action::Shortcut(args) => tools::task_tool(args, parallel)?,
        Action::Query(Query::Status | Query::Diff { .. } | Query::Context { .. }) => {
            bail!("use a native query or git shortcut")
        }
        Action::Query(_) | Action::Slice { .. } | Action::Tools { .. } => cli.action.name(),
        Action::Logs(logs) if (logs.last || logs.input != "-") && (!parallel || !logs.fresh) => {
            "logs"
        }
        Action::Check(opts) if !opts.watch => "check",
        Action::Watch(_) if !parallel => "watch",
        Action::Filter(opts) if opts.file != Path::new("-") => "filter",
        Action::Compact { input } if input != "-" => "compact",
        _ => bail!(
            "expected a native task step, without external runners, nested tasks or interactive input"
        ),
    };
    Ok((cli, name))
}

fn prepare(
    def: &Definition,
    values: Option<&[String]>,
    cli: &Cli,
    parallel: bool,
) -> Result<Vec<(Cli, &'static str)>> {
    ensure!(
        (1..=64).contains(&def.steps().len()),
        "expected 1 to 64 task steps"
    );
    let mut used = vec![false; values.map_or(0, <[String]>::len)];
    let mut plan = Vec::new();
    for (i, step) in def.steps().iter().enumerate() {
        ensure!(
            step.first()
                .is_some_and(|s| !s.is_empty() && !s.starts_with('-') && placeholder(s).is_none()),
            "expected a fixed command at step {}",
            i + 1
        );
        let mut args = step.clone();
        for (index, arg) in args.iter_mut().enumerate() {
            if let Some(n) = placeholder(arg) {
                ensure!(n > 0, "placeholders start at 1");
                ensure!(
                    index != 1 || step[0] != "tool",
                    "expected a fixed tool name"
                );
                if let Some(values) = values {
                    let value = values
                        .get(n - 1)
                        .with_context(|| format!("missing argument {n}"))?;
                    used[n - 1] = true;
                    arg.clone_from(value);
                } else {
                    *arg = "1".into();
                }
            }
        }
        let parsed = parse(&args, cli, parallel).with_context(|| format!("step {}", i + 1))?;
        plan.push(parsed);
    }
    ensure!(
        used.iter().all(|&v| v),
        "unexpected arguments · use {{1}}, {{2}} in a task"
    );
    Ok(plan)
}

fn execute(def: &Definition, values: &[String], cli: &Cli, opts: &Task) -> Result<Report> {
    let parallel = opts.parallel;
    let mut plan = prepare(def, Some(values), cli, parallel)?;
    if opts.text_only {
        for (step, _) in &mut plan {
            ensure!(
                matches!(step.action, Action::Query(Query::Read { symbol: None, .. })),
                "--text-only requires read steps without symbol selection"
            );
            step.plain_read = true;
        }
    }
    let perform = |(step, name): &(Cli, &'static str)| {
        let report = crate::execute(step).unwrap_or_else(Report::error);
        (*name, report)
    };
    let mut results = Vec::new();
    if parallel {
        crate::query::pool();
        results = plan.par_iter().map(perform).collect();
    } else {
        for step in &plan {
            let result = perform(step);
            let failed = result.1.code != 0;
            results.push(result);
            if failed {
                break;
            }
        }
    }
    let mut report = Report::default();
    let mut lines = Vec::new();
    let numbered = cli.compact()
        && !cli.explicit_budget
        && !cli.save_runs()
        && plan
            .iter()
            .all(|(step, _)| matches!(&step.action, Action::Query(q) if crate::query::numbered(q)))
        && results.iter().all(|(_, r)| {
            r.code == 0
                && !r.truncated
                && r.text
                    .split_once(' ')
                    .is_some_and(|(n, _)| n.parse::<usize>().is_ok())
        });
    let plain = opts.text_only && results.iter().all(|(_, r)| r.code == 0 && !r.truncated);
    for (index, (name, mut result)) in results.into_iter().enumerate() {
        if report.code == 0 {
            report.code = result.code;
        }
        report.truncated |= result.truncated;
        let text = result.text.trim_end_matches(['\n', '\r']);
        let summary = if plan.len() == 1 || numbered || plain {
            text.to_owned()
        } else {
            format!("[{} {name} · {}] {text}", index + 1, result.code)
        };
        lines.push(summary);
        if cli.json {
            result.text = text.to_owned();
            report.items.push(Item::from_report(name, result));
        }
    }
    let joined = lines.join("\n");
    if cli.json {
        let overhead = report.items.iter().map(|i| i.op.len() + 60).sum::<usize>() + 74;
        if overhead > cli.output_limit(report.code != 0) {
            report.items.clear();
            report.truncated = true;
        }
    }
    if report.items.is_empty() {
        report.text.clone_from(&joined);
    }
    crate::compact::remember(&mut report, cli, joined.into_bytes(), Vec::new());
    Ok(report)
}

pub fn run(opts: &Task, cli: &Cli) -> Result<Report> {
    ensure!(
        !opts.text_only
            || matches!(
                opts.action,
                Some(Operation::Run { .. } | Operation::Named(_))
            ),
        "--text-only requires a named task"
    );
    let path = &opts.file;
    let exists = path.try_exists()?;
    let mut tasks: Tasks = if exists { load(path)? } else { Tasks::new() };
    let lookup = |name: &str| {
        tasks
            .get(name)
            .with_context(|| format!("unknown task {name:?} in {}", path.display()))
    };
    match opts.action.as_ref().unwrap_or(&Operation::List) {
        Operation::List => Ok(Report::ok(if tasks.is_empty() {
            "No saved tasks".to_owned()
        } else {
            tasks.keys().cloned().collect::<Vec<_>>().join("\n")
        })),
        Operation::Show { name } => Ok(Report::ok(serde_json::to_string(lookup(name)?)?)),
        Operation::Save {
            name,
            steps,
            replace,
            command,
        } => {
            validate_name(name)?;
            ensure!(
                *replace || !tasks.contains_key(name),
                "task already exists · use --replace"
            );
            let def = if let Some(source) = steps {
                load(source)?
            } else {
                Definition::Single(command.clone())
            };
            prepare(&def, None, cli, false)?;
            tasks.insert(name.clone(), def);
            storage::put_json(path, &tasks, exists)?;
            Ok(Report::ok(format!("saved {name} · {}", path.display())))
        }
        Operation::Remove { name } => {
            ensure!(tasks.remove(name).is_some(), "unknown task {name:?}");
            storage::put_json(path, &tasks, true)?;
            Ok(Report::ok(format!("removed {name}")))
        }
        Operation::Run { name, args } => execute(lookup(name)?, args, cli, opts),
        Operation::Named(args) => execute(lookup(&args[0])?, &args[1..], cli, opts),
    }
}
