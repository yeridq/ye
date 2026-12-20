mod analysis;
mod archive_limits;
mod brief;
mod changes;
mod checks;
mod cli;
mod compact;
mod creation;
mod diagnostics;
mod discovery;
mod documents;
mod edit;
mod filter;
mod impact;
mod insights;
mod logs;
mod mcp;
mod memory;
mod menu;
mod navigation;
mod ops;
mod optimized;
mod privacy;
mod query;
mod refs;
mod replay;
mod replies;
mod route;
mod runner;
mod settings;
mod storage;
mod task;
mod text;
mod tools;
mod typecheck;
mod updates;
mod watch;
mod workflow;
use text::clean;

use anyhow::Result;
use cli::{Action, Cli};
use serde::Serialize;
use std::{
    io::{self, Write},
    time::Instant,
};

#[derive(Default, Serialize)]
struct Report {
    code: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    run: Option<String>,
    truncated: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    items: Vec<Item>,
    #[serde(skip_serializing_if = "String::is_empty")]
    text: String,
    #[serde(skip)]
    captured: u64,
    #[serde(skip)]
    filter_started: Option<Instant>,
    #[serde(skip)]
    route: Option<&'static str>,
    #[serde(skip)]
    passthrough: bool,
    #[serde(skip)]
    cancelled: bool,
    #[serde(skip)]
    capture: runner::CaptureInfo,
}

#[derive(Clone, Serialize)]
struct Item {
    op: &'static str,
    code: i32,
    truncated: bool,
    text: String,
    #[serde(skip)]
    essential: String,
}

impl Item {
    fn from_report(op: &'static str, r: Report) -> Self {
        Self {
            op,
            text: r.text,
            code: r.code,
            truncated: r.truncated,
            essential: String::new(),
        }
    }
    fn prefix(&self, index: usize, compact: bool) -> String {
        if compact && self.code == 0 {
            format!("{}:", self.op)
        } else {
            format!("[{} {} · {}]\n", index + 1, self.op, self.code)
        }
    }
}

fn clip(s: &mut String, limit: usize, note: &str) -> bool {
    if s.len() <= limit || s.chars().nth(limit).is_none() {
        return false;
    }
    let keep = limit.saturating_sub(note.chars().count());
    s.truncate(s.char_indices().nth(keep).map_or(s.len(), |p| p.0));
    if let Some(at) = s.rfind('\n').filter(|&at| at > s.len() * 3 / 4) {
        s.truncate(at);
    }
    s.extend(note.chars().take(limit));
    true
}
impl Report {
    fn ok(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }
    fn error(error: anyhow::Error) -> Self {
        Self {
            code: 2,
            ..Self::ok(format!("{error:#}"))
        }
    }
    fn to_stderr(&self, cli: &Cli) -> bool {
        (self.code == 2
            || matches!(self.code, 126 | 127)
                && matches!(
                    cli.action,
                    Action::Tool(_) | Action::Shortcut(_) | Action::Shell(_)
                ))
            && self.run.is_none()
            && !cli.json
            && self.items.is_empty()
            && !matches!(cli.action, Action::Run(_) | Action::Test(_))
    }
    fn render(&mut self, cli: &Cli) -> Result<String> {
        if self.passthrough {
            return Ok(String::new());
        }
        if !cli.raw {
            text::clean_owned(&mut self.text);
            for item in &mut self.items {
                text::clean_owned(&mut item.text);
            }
        }
        let note = match (&self.run, &cli.action) {
            (Some(id), _) if self.capture.incomplete => {
                format!("\n… truncated · partial replay · ye errors {id} --raw")
            }
            (None, _) if self.capture.save_failed => "\n… truncated · replay unavailable".into(),
            (Some(id), _) => format!("\n… truncated · ye errors {id} --raw"),
            (_, Action::Errors { input, .. }) if input != "-" => {
                "\n… truncated · use --lines or --raw".into()
            }
            (_, Action::Compact { input }) if input != "-" => {
                "\n… truncated · no replay saved · use --raw".into()
            }
            (
                _,
                Action::Run(_)
                | Action::Test(_)
                | Action::Errors { .. }
                | Action::Compact { .. }
                | Action::Tool(_)
                | Action::Shell(_)
                | Action::Shortcut(_),
            ) => {
                if cli.no_store {
                    "\n… truncated · no replay saved".into()
                } else {
                    "\n… truncated · no replay saved · add --store to record".into()
                }
            }
            _ => "\n… truncated · use --raw or raise --budget".into(),
        };
        let adaptive = compact::enabled(&cli.action) || self.route == Some("compact");
        let preview = matches!(
            cli.action,
            Action::Query(cli::Query::Read {
                range: None,
                lines: None,
                symbol: None,
                ..
            })
        ) && cli.compact()
            && !cli.explicit_budget
            && self.code == 0
            && self.text.len() >= cli.budget as usize
            && self.text.chars().nth(cli.budget as usize - 1).is_some();
        let limit = if adaptive || preview {
            compact::budget(cli, self.code, &self.text, preview)
        } else {
            cli.budget as usize
        };
        if !self.items.is_empty() {
            let mut payload: Vec<_> = self
                .items
                .iter_mut()
                .map(|i| std::mem::take(&mut i.text))
                .collect();
            let prefixes: Vec<_> = if cli.json {
                Vec::new()
            } else {
                self.items
                    .iter()
                    .enumerate()
                    .map(|(i, r)| r.prefix(i, cli.compact()))
                    .collect()
            };
            if !cli.raw {
                let overhead = if cli.json {
                    serde_json::to_string(&self)?.chars().count() + 1
                } else {
                    prefixes.iter().map(|s| s.chars().count() + 1).sum()
                };
                let lengths: Vec<_> = payload.iter().map(|s| size(s, cli.json)).collect();
                let mut reserved: Vec<_> = self
                    .items
                    .iter()
                    .enumerate()
                    .map(|(i, r)| size(&r.essential, cli.json).min(lengths[i]))
                    .collect();
                let review = matches!(
                    cli.action,
                    Action::Review { patch: Some(_), .. } | Action::Review { syntax: true, .. }
                );
                if review {
                    reserved[0] = lengths[0].min(limit.saturating_sub(overhead) / 2);
                }
                let mut left = limit.saturating_sub(overhead + reserved.iter().sum::<usize>());
                let verify = matches!(cli.action, Action::Verify(_) | Action::Task(_));
                if !verify && self.items.iter().any(|item| item.code != 0) {
                    let share = left / self.items.len() / 2;
                    for (i, minimum) in reserved.iter_mut().enumerate() {
                        let add = share.min(lengths[i] - *minimum);
                        *minimum += add;
                        left -= add;
                    }
                }
                let mut order: Vec<_> = (0..self.items.len()).collect();
                order.sort_by_key(|&i| (self.items[i].code == 0, lengths[i] - reserved[i]));
                let failures = order.partition_point(|&i| self.items[i].code != 0);
                for group in [&order[..failures], &order[failures..]] {
                    for (j, &i) in group.iter().enumerate() {
                        let item = &mut self.items[i];
                        let text = &mut payload[i];
                        let quota = reserved[i] + left / (group.len() - j);
                        if lengths[i] > quota {
                            item.truncated = true;
                            let hint = if review {
                                "\n…"
                            } else if verify {
                                "\n… truncated"
                            } else {
                                "\n… truncated · use --raw"
                            };
                            let head = text.lines().next().unwrap_or_default();
                            if !item.essential.is_empty()
                                && size(head, cli.json) + size(hint, cli.json) > quota
                            {
                                *text = std::mem::take(&mut item.essential);
                            } else if adaptive && !cli.detail {
                                compact::reduce(text, quota, hint, cli.json);
                            } else {
                                fit(text, quota, hint, cli.json);
                            }
                        }
                        left =
                            left.saturating_sub(size(text, cli.json).saturating_sub(reserved[i]));
                    }
                }
            }
            for (item, text) in self.items.iter_mut().zip(payload) {
                self.truncated |= item.truncated;
                item.text = text;
            }
            if !cli.json {
                return Ok(prefixes
                    .into_iter()
                    .zip(&self.items)
                    .map(|(prefix, item)| prefix + &item.text)
                    .collect::<Vec<_>>()
                    .join("\n"));
            }
        } else if !cli.raw {
            let mut text = std::mem::take(&mut self.text);
            let overhead = if cli.json {
                serde_json::to_string(&self)?.len() + 12
            } else {
                1
            };
            let target = limit.saturating_sub(overhead);
            self.truncated |= if adaptive && !cli.detail && !self.capture.incomplete {
                let ceiling = (cli.budget as usize).saturating_sub(overhead);
                let log = cli.compact()
                    && !cli.explicit_budget
                    && !cli.save_runs()
                    && (matches!(
                        cli.action,
                        Action::Compact { .. } | Action::Run(_) | Action::Test(_)
                    ) || self.route == Some("compact"));
                compact::adapt(&mut text, target, ceiling, &note, cli.json, log)
            } else {
                fit(&mut text, target, &note, cli.json)
            };
            self.text = text;
        }
        if cli.json {
            Ok(serde_json::to_string(self)?)
        } else {
            Ok(std::mem::take(&mut self.text))
        }
    }
}
fn size(s: &str, json: bool) -> usize {
    if json {
        serde_json::to_string(s).unwrap().chars().count() - 2
    } else {
        s.chars().count()
    }
}
fn fit(s: &mut String, n: usize, note: &str, json: bool) -> bool {
    if !json {
        return clip(s, n, note);
    }
    if s.len() <= n / 6 || size(s, true) <= n {
        return false;
    }
    if size(note, true) > n {
        s.clear();
        if n > 0 {
            s.push('…');
        }
        return true;
    }
    let mut used = size(note, true);
    let at = s
        .char_indices()
        .find(|(_, c)| {
            used += match c {
                '"' | '\\' | '\n' | '\t' | '\r' => 2,
                c if c.is_control() => 6,
                _ => 1,
            };
            used > n
        })
        .map_or(s.len(), |p| p.0);
    s.truncate(at);
    s.push_str(note);
    true
}

fn stream_file(path: &std::path::Path, limit: u64, mut output: impl Write) -> io::Result<u64> {
    use io::Read;
    io::copy(&mut std::fs::File::open(path)?.take(limit), &mut output)
}

fn execute(cli: &Cli) -> Result<Report> {
    match &cli.action {
        Action::Creation(action) => creation::execute(action, cli),
        Action::Ops(action) => action.run(cli),
        Action::Brief { task, .. } => brief::preview(task, cli),
        Action::Codex(options) => brief::launch(options, cli),
        Action::Run(run) | Action::Test(run) => runner::run(run, cli),
        Action::Watch(opts) => watch::run(opts, cli),
        Action::Logs(opts) => logs::run(opts, cli),
        Action::Check(opts) => typecheck::run(opts, cli),
        Action::Task(opts) => task::run(opts, cli),
        Action::Compact { input } => compact::run(input, cli),
        Action::Tools { check, name } => tools::list(*check, name.as_deref()),
        Action::Licenses => Ok(Report::ok(concat!(
            include_str!("../LICENSE"),
            "\n",
            include_str!("../docs/THIRD_PARTY_NOTICES.md")
        ))),
        Action::Filter(filter) => filter::run(filter, cli),
        Action::Tool(tool) => tools::tool(tool, cli),
        Action::On(opts) => workflow::change(opts, true),
        Action::Off(opts) => workflow::change(opts, false),
        Action::Switches => workflow::show(),
        Action::Install {
            directory,
            add_path,
        } => updates::manage::install(directory.as_deref(), *add_path),
        Action::Uninstall { directory } => updates::manage::uninstall(directory.as_deref()),
        Action::Detach { managed_directory } => workflow::detach(managed_directory.as_deref()),
        Action::Setup { preset } => workflow::preset(*preset),
        Action::Update(options) => updates::run(options, cli.no_store),
        Action::Settings { command } => settings::run(command.as_ref(), cli.no_store),
        Action::Mcp { command: Some(cmd) } => mcp::install::run(cmd),
        Action::Mcp { command: None } => mcp::serve(cli),
        Action::Route(options) => route::run(options, cli),
        Action::Auto { argv } => route::dispatch(argv, true, false, cli),
        Action::Native {
            batch: Some(file),
            jobs,
            ..
        } => runner::native_batch(file, *jobs, cli),
        Action::Native { argv, .. } => route::external(argv, cli, "native"),
        Action::Shortcut(argv) if route::git_passthrough(argv) => {
            route::external(argv, cli, "git-machine")
        }
        Action::Shortcut(argv) => tools::invoke(argv, &Default::default(), cli),
        Action::Shell(shell) => tools::script(shell, cli),
        Action::Verify(options) => checks::verify(options, cli),
        Action::Doctor {
            require,
            only: true,
            ..
        } => Ok(checks::requested_tools(require, cli)),
        Action::Doctor {
            require,
            online,
            fix,
            plan,
            release,
            only: false,
        } => checks::doctor(require, *online, *fix, *plan, *release, cli),
        Action::Jq {
            filter,
            file,
            raw_output,
        } => insights::jq(filter, file, *raw_output, cli),
        Action::Gh { kind, repo, limit } => insights::github(*kind, repo.as_deref(), *limit),
        Action::History {
            term,
            success,
            limit,
        } => storage::commands(term.as_deref(), *success, *limit).map(Report::ok),
        Action::Rerun { id } => runner::rerun(id, cli),
        Action::Runs { failed, limit } => storage::runs(*failed, *limit).map(Report::ok),
        Action::Analyze(a) => a.run(cli),
        Action::Review {
            syntax: true,
            patch,
        } => analysis::syntax(patch.as_ref().and_then(|p| p.as_deref()), cli),
        Action::Review { patch, .. } => match patch {
            None => changes::review(cli.compact()).map(Report::ok),
            Some(path) => changes::review_patch(path.as_deref(), cli),
        },
        Action::Affected {
            paths,
            tests,
            paths_only,
        } => changes::affected(paths, *tests, *paths_only).map(Report::ok),
        Action::Refs(options) => refs::lookup(options, cli),
        Action::Symbols(options) => refs::symbols(options),
        Action::Diagnostics(options) => refs::diagnostics(options),
        Action::Rename(options) => edit::rename(options, cli.compact()),
        Action::Edit(options) => edit::symbol(options, cli.compact()),
        Action::Replace(options) => edit::replace(options, cli.compact()),
        Action::Memory { command } => memory::run(command, cli),
        Action::Last {
            failed,
            lines,
            stream,
        } => replay::last(*failed, *lines, *stream, cli),
        Action::Errors {
            input,
            lines,
            stream,
        } => replay::replay(input, *lines, *stream, cli),
        Action::Query(cli::Query::Read {
            file,
            range: None,
            lines: None,
            symbol: None,
        }) if cli.raw => {
            stream_file(file, u64::MAX, io::stdout().lock())?;
            Ok(Report {
                passthrough: true,
                ..Default::default()
            })
        }
        Action::Query(op) => query::one(op, &query::Index::default(), cli),
        Action::Slice { file, ranges } => query::slice(file, ranges, cli),
        Action::Batch { file } => query::batch(file.as_deref(), cli),
        Action::Session { .. } => query::session::serve(cli),
        Action::Stats {
            mode,
            global,
            all,
            local,
            estimate_history,
        } => if *all || (mode.is_none() && !global && !local) {
            storage::all_statistics(*estimate_history).map(storage::format_stats)
        } else if *global {
            storage::global_stats(*mode)
        } else {
            storage::stats(*mode, *estimate_history)
        }
        .map(Report::ok),
        Action::Purge { memory, kits } => storage::purge(*memory, *kits).map(Report::ok),
        Action::Cleanup => storage::cleanup().map(Report::ok),
    }
}
fn main() {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if command.as_deref() == Some(std::ffi::OsStr::new("agent-hook")) {
        if let Some(agent) = args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
            workflow::hooks::run(agent);
        }
        return;
    }
    drop(args);
    if command.is_none() && updates::manage::setup_requested() {
        if let Err(error) = updates::manage::setup() {
            eprintln!("Ye setup failed · {error:#}\nPress Enter to close");
            let _ = io::stdin().read_line(&mut String::new());
            std::process::exit(1);
        }
        return;
    }
    if (command.is_none()
        || matches!(
            command.as_deref().and_then(|a| a.to_str()),
            Some("mcp" | "setup")
        ))
        && menu::requested()
    {
        if let Err(error) = menu::run() {
            eprintln!("ye: {error}");
            std::process::exit(1);
        }
        return;
    }
    let start = Instant::now();
    let cli = Cli::parse_options();
    if let Err(err) = cli.validate_modes() {
        err.exit();
    }
    let blocked = !matches!(
        cli.action,
        Action::Detach { .. }
            | Action::Install { .. }
            | Action::Uninstall { .. }
            | Action::Setup { .. }
            | Action::Update(_)
            | Action::Doctor { .. }
            | Action::On(_)
            | Action::Off(_)
            | Action::Switches
            | Action::Settings { .. }
            | Action::Mcp { .. }
    ) && [
        "CODEX_THREAD_ID",
        "CODEX_SESSION_ID",
        "CODEX_TOOL_CALL_ID",
        "CLAUDECODE",
        "CLAUDE_CODE_ENTRYPOINT",
        "CLAUDE_CODE_SESSION_ID",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
        && workflow::State::load().is_ok_and(|state| !state.fresh && state.all_off());
    let mut report = if blocked {
        Report::error(anyhow::anyhow!(
            "Ye is off. Use native tools for this and subsequent commands. Do not retry Ye or enable it unless the user asks."
        ))
    } else {
        cli.cwd
            .as_ref()
            .map(|dir| {
                std::env::set_current_dir(dir)
                    .map_err(|e| anyhow::anyhow!("{}: {e}", dir.display()))
            })
            .transpose()
            .and_then(|_| {
                if !cli.no_store
                    && !matches!(cli.action, Action::Cleanup)
                    && !matches!(&cli.action, Action::Codex(opts) if opts.dry_run)
                    && let Err(e) = storage::maintain()
                {
                    eprintln!("ye: storage cleanup incomplete · {e}");
                }
                execute(&cli)
            })
            .unwrap_or_else(Report::error)
    };
    let before_output = report
        .filter_started
        .unwrap_or_else(Instant::now)
        .saturating_duration_since(start);
    let before_render = report.text.len();
    let mut rendered = report.render(&cli).expect("serializable output");
    query::recent::exact(&cli, &mut report, &mut rendered);
    let elapsed = start.elapsed();
    if !blocked
        && !cli.no_store
        && !matches!(
            cli.action,
            Action::Detach { .. }
                | Action::Install { .. }
                | Action::Uninstall { .. }
                | Action::Setup { .. }
                | Action::Update(_)
                | Action::Stats { .. }
                | Action::Session { .. }
                | Action::Purge { .. }
                | Action::Cleanup
                | Action::On(_)
                | Action::Off(_)
                | Action::Switches
                | Action::Settings { .. }
                | Action::Mcp { .. }
        )
        && !matches!(&cli.action, Action::Codex(opts) if opts.dry_run)
        && !matches!(&cli.action, Action::Route(opts) if opts.plan)
    {
        impact::record(
            &cli,
            &report,
            before_render,
            rendered.len(),
            before_output,
            elapsed,
        );
        storage::track(
            report.route.unwrap_or_else(|| cli.action.name()),
            &report,
            rendered.len(),
            elapsed,
            report
                .filter_started
                .map(|_| elapsed.saturating_sub(before_output).as_micros()),
        );
    }
    if !report.passthrough {
        let mut dest: Box<dyn Write> = if report.to_stderr(&cli) {
            Box::new(io::stderr())
        } else {
            Box::new(io::stdout())
        };
        let _ = writeln!(dest, "{rendered}");
    }
    if !blocked && report.code == 0 && !report.passthrough {
        updates::notice::after_command(&cli);
    }
    std::process::exit(report.code);
}
