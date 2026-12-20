use clap::{Args, Parser, Subcommand, ValueEnum};
use std::{ffi::OsString, path::PathBuf, str::FromStr};

#[derive(Debug, Clone, Copy)]
pub struct Lines(pub usize, pub usize);
impl FromStr for Lines {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (a, b) = s.split_once(['-', ':']).unwrap_or((s, s));
        match (a.parse(), b.parse()) {
            (Ok(a), Ok(b)) if a > 0 && b >= a => Ok(Self(a, b)),
            _ => Err("expected 1-based N or START-END"),
        }
    }
}

const DEFAULT_BUDGET: u32 = 4000;

#[derive(Parser)]
#[command(
    version,
    about = "Get actionable diagnostics and targeted project context.",
    disable_help_subcommand = true
)]
pub struct Options<A: Subcommand> {
    #[arg(
        global = true,
        short = 'C',
        long,
        value_name = "DIR",
        help = "Run from this directory"
    )]
    pub cwd: Option<PathBuf>,
    /// Maximum returned characters (minimum 256)
    #[arg(global=true,short='b',long,default_value_t=DEFAULT_BUDGET, value_parser=clap::value_parser!(u32).range(256..))]
    pub budget: u32,
    #[arg(skip)]
    pub explicit_budget: bool,
    #[arg(skip)]
    pub inside_task: bool,
    #[arg(skip)]
    pub plain_read: bool,
    /// Bypass output filtering and clipping
    #[arg(global = true, long, conflicts_with = "json")]
    pub raw: bool,
    /// Return machine-readable results
    #[arg(global = true, long)]
    pub json: bool,
    /// Number every source line and show expanded diagnostics and batch headers
    #[arg(global = true, long, short = 'd', conflicts_with = "raw")]
    pub detail: bool,
    /// Skip log storage, structure caching and usage tracking for this invocation
    #[arg(global = true, long)]
    pub no_store: bool,
    #[arg(
        global = true,
        long,
        conflicts_with = "no_store",
        help = "Save encrypted output for replay for up to 24 hours. Off by default"
    )]
    pub store: bool,
    #[command(subcommand)]
    pub action: A,
}

pub type Cli = Options<Action>;

impl Cli {
    pub(crate) fn common_command(args: impl ExactSizeIterator<Item = OsString>) -> Option<Self> {
        let mut input = args.peekable();
        let mut raw = false;
        let mut json = false;
        let mut no_store = false;
        loop {
            match input.peek()?.to_str()? {
                "--raw" if !raw => raw = true,
                "--json" if !json => json = true,
                "--no-store" if !no_store => no_store = true,
                _ => break,
            }
            input.next();
        }
        let cmd = input.next()?;
        if json && (raw || cmd != "session" || input.len() != 0) {
            return None;
        }
        let action = match cmd.to_str()? {
            "read" if !raw => Action::Query(Self::simple_read(input)?),
            "status" if input.peek().is_none() => Action::Query(Query::Status),
            "switches" | "mode" if input.peek().is_none() => Action::Switches,
            "cleanup" if input.peek().is_none() => Action::Cleanup,
            "runs" if input.peek().is_none() => Action::Runs {
                failed: false,
                limit: 10,
            },
            "history" if input.peek().is_none() => Action::History {
                term: None,
                success: false,
                limit: 10,
            },
            "last" if input.peek().is_none() => Action::Last {
                failed: false,
                lines: None,
                stream: Stream::Both,
            },
            "tools" if input.len() <= 1 => {
                let arg = input.next().map(OsString::into_string).transpose().ok()?;
                let check = arg.as_deref() == Some("--check");
                if !check && arg.as_ref().is_some_and(|s| s.starts_with('-')) {
                    return None;
                }
                Action::Tools {
                    check,
                    name: if check { None } else { arg },
                }
            }
            "native" if input.len() >= 2 && input.peek()? == "--" => {
                input.next();
                Action::Native {
                    argv: input.collect(),
                    batch: None,
                    jobs: None,
                }
            }
            "native" if matches!(input.len(), 2 | 4) => {
                let mut batch = None;
                let mut jobs = None;
                while let Some(option) = input.next() {
                    let value = input.next()?;
                    match option.to_str()? {
                        "--batch"
                            if batch.is_none()
                                && !value.is_empty()
                                && (value == "-"
                                    || !value.as_encoded_bytes().starts_with(b"-")) =>
                        {
                            batch = Some(value.into());
                        }
                        "-j" | "--jobs" if jobs.is_none() => {
                            let [n @ b'1'..=b'8'] = value.as_encoded_bytes() else {
                                return None;
                            };
                            jobs = Some(*n - b'0');
                        }
                        _ => return None,
                    }
                }
                Action::Native {
                    argv: Vec::new(),
                    batch: Some(batch?),
                    jobs,
                }
            }
            "diff" if input.len() <= 1 => {
                let staged = match input.next() {
                    None => false,
                    Some(flag) if flag == "--cached" || flag == "--staged" => true,
                    _ => return None,
                };
                Action::Query(Query::Diff { staged, path: None })
            }
            "auto" if !input.peek()?.as_encoded_bytes().starts_with(b"-") => Action::Auto {
                argv: input.collect(),
            },
            "archive" => Action::Ops(crate::ops::Ops::Archive(crate::ops::files::Archive::parse(
                input.collect(),
            )?)),
            "gpu" if input.peek().is_none() => Action::Ops(crate::ops::Ops::Gpu {
                id: None,
                fields: None,
            }),
            "find" => Action::Query(Query::Find(Find::parse(input.collect())?)),
            "watch" => Action::Watch(parse_args(input)?),
            "py" if input.len() >= 3 && input.peek()? == "--python-exe" => {
                let args = input.collect::<Vec<_>>();
                if !std::path::Path::new(&args[1]).is_absolute()
                    || !matches!(args[2].to_str(), Some("-c" | "-m" | "--" | "--version"))
                        && args[2].as_encoded_bytes().starts_with(b"-")
                {
                    return None;
                }
                Action::Ops(crate::ops::Ops::Py(parse_args(args)?))
            }
            "py" | "uv"
                if input.peek().is_some_and(|arg| {
                    !arg.as_encoded_bytes().starts_with(b"-")
                        || matches!(arg.to_str(), Some("--" | "-c" | "-m" | "--version"))
                }) =>
            {
                Action::Ops(if cmd == "py" {
                    crate::ops::Ops::Py(parse_args(input)?)
                } else {
                    crate::ops::Ops::Uv(parse_args(input)?)
                })
            }
            "logs" => Action::Logs(parse_args(input)?),
            "filter" => Action::Filter(parse_args(input)?),
            "check" => Action::Check(parse_args(input)?),
            "verify" => Action::Verify(parse_args(input)?),
            "run" => Action::Run(parse_args(input)?),
            "test" => Action::Test(parse_args(input)?),
            "tool" => Action::Tool(parse_args(input)?),
            "errors" if input.len() == 1 => {
                let input = input.next()?.into_string().ok()?;
                if input.starts_with('-') && input != "-" {
                    return None;
                }
                Action::Errors {
                    input,
                    lines: None,
                    stream: Stream::Both,
                }
            }
            "compact" | "adaptive" if input.len() <= 1 => {
                let input = input
                    .next()
                    .unwrap_or_else(|| "-".into())
                    .into_string()
                    .ok()?;
                if input.starts_with('-') && input != "-" {
                    return None;
                }
                Action::Compact { input }
            }
            "slice" if input.len() >= 2 => {
                let file = input.next()?;
                if file.is_empty() || file.as_encoded_bytes().starts_with(b"-") {
                    return None;
                }
                let ranges = input
                    .map(|v| v.to_str()?.parse().ok())
                    .collect::<Option<_>>()?;
                Action::Slice {
                    file: file.into(),
                    ranges,
                }
            }
            "batch" => {
                let file = match input.next() {
                    None => None,
                    Some(flag) if (flag == "-f" || flag == "--file") && input.len() == 1 => {
                        let file = input.next()?;
                        if file.is_empty() || file.as_encoded_bytes().starts_with(b"-") {
                            return None;
                        }
                        Some(file.into())
                    }
                    _ => return None,
                };
                Action::Batch { file }
            }
            "session" if input.peek().is_none() => Action::Session { text_only: false },
            "session" if !raw && input.len() == 1 && input.peek()? == "--json" => {
                json = true;
                Action::Session { text_only: false }
            }
            "session" if !raw && input.len() == 1 && input.peek()? == "--text-only" => {
                Action::Session { text_only: true }
            }
            "files" if input.len() <= 2 => {
                let name = input.next().unwrap_or_default().into_string().ok()?;
                let path = input.next().unwrap_or_else(|| ".".into());
                if name.starts_with('-')
                    || path.as_encoded_bytes().starts_with(b"-")
                    || path.is_empty()
                {
                    return None;
                }
                Action::Query(Query::Files {
                    filters: Default::default(),
                    name,
                    path: path.into(),
                })
            }
            "route" => Action::Route(crate::route::Options::parse(input.collect())?),
            "shell" => Action::Shell(parse_args(input)?),
            name if name == "rg"
                || (!matches!(name, "read" | "test")
                    && crate::tools::names().any(|s| s == name)) =>
            {
                Action::Shortcut(std::iter::once(cmd).chain(input).collect())
            }
            _ => return None,
        };
        Some(Self {
            cwd: None,
            budget: DEFAULT_BUDGET,
            explicit_budget: false,
            inside_task: false,
            plain_read: false,
            raw,
            json,
            detail: false,
            no_store,
            store: false,
            action,
        })
    }

    fn simple_read(mut args: impl Iterator<Item = OsString>) -> Option<Query> {
        let file = args.next()?;
        if file.is_empty() || file.as_encoded_bytes().starts_with(b"-") {
            return None;
        }
        let (mut range, mut lines, mut symbol) = (None, None, None);
        if let Some(arg) = args.next() {
            match arg.to_str()? {
                "-s" | "--symbol" => {
                    let name = args.next()?.into_string().ok()?;
                    if name.is_empty() || name.starts_with('-') {
                        return None;
                    }
                    symbol = Some(name);
                }
                "-L" | "--lines" => lines = Some(args.next()?.to_str()?.parse().ok()?),
                value => range = Some(value.parse().ok()?),
            }
        }
        if args.next().is_some() {
            return None;
        }
        Some(Query::Read {
            file: file.into(),
            range,
            lines,
            symbol,
        })
    }

    pub fn parse_options() -> Self {
        use clap::{CommandFactory, FromArgMatches, parser::ValueSource};
        let mut options = Self::common_command(std::env::args_os().skip(1)).unwrap_or_else(|| {
            let query = std::env::args_os()
                .skip(1)
                .any(|s| s.to_str().is_some_and(Query::has_subcommand));
            let mut matches = query
                .then(|| Options::<Query>::command().try_get_matches().ok())
                .flatten()
                .unwrap_or_else(|| Self::command().get_matches());
            let explicit = matches.value_source("budget") == Some(ValueSource::CommandLine);
            let mut cli = Self::from_arg_matches_mut(&mut matches).unwrap_or_else(|e| e.exit());
            cli.explicit_budget = explicit;
            cli
        });
        options.no_store |= std::env::var_os("YE_NO_STORE").is_some_and(|v| v == "1")
            || matches!(
                &options.action,
                Action::Doctor { plan: true, .. } | Action::Doctor { release: true, .. }
            )
            || matches!(&options.action, Action::Update(update) if update.changelog);
        options
    }

    pub fn save_runs(&self) -> bool {
        !self.no_store
            && (self.store
                || matches!(&self.action, Action::Run(a) | Action::Test(a) if a.remember))
    }

    pub fn output_limit(&self, failed: bool) -> usize {
        if self.explicit_budget || self.detail || failed {
            self.budget as usize
        } else {
            self.budget.min(1200) as usize
        }
    }

    pub fn validate_modes(&self) -> Result<(), clap::Error> {
        if self.raw && (self.json || self.detail) {
            use clap::CommandFactory;
            let other = if self.json { "--json" } else { "--detail" };
            return Err(Self::command().error(
                clap::error::ErrorKind::ArgumentConflict,
                format!("the argument '--raw' cannot be used with '{other}'"),
            ));
        }
        Ok(())
    }

    pub fn compact(&self) -> bool {
        !self.detail && !self.raw && !self.json
    }
}

#[test]
fn common_session_and_batch_flags_match_the_parser() {
    let fast = |args: &[&str]| Cli::common_command(args.iter().map(OsString::from));
    let summarize = |cli: Cli| {
        let shape = match cli.action {
            Action::Session { text_only: false } => (None, None),
            Action::Native { argv, batch, jobs } if argv.is_empty() => (batch, jobs),
            _ => panic!("unexpected parse"),
        };
        (cli.raw, cli.json, cli.no_store, shape)
    };
    for args in [
        vec!["session", "--json"],
        vec!["--json", "--no-store", "session"],
        vec!["native", "--batch", "-"],
        vec!["--raw", "native", "--batch", "-", "--jobs", "1"],
        vec!["native", "-j", "8", "--batch", "test file.json"],
        vec!["--no-store", "native", "--batch", "-", "-j", "4"],
    ] {
        let parsed =
            Cli::try_parse_from(std::iter::once("ye").chain(args.iter().copied())).unwrap();
        assert_eq!(summarize(fast(&args).unwrap()), summarize(parsed));
    }
    for args in [
        vec!["--json", "session", "--json"],
        vec!["--raw", "session", "--json"],
        vec!["session", "--json", "--text-only"],
        vec!["native", "-j", "1"],
        vec!["native", "--batch", "-", "-j", "0"],
        vec!["native", "--batch", "-", "-j", "9"],
        vec!["native", "--batch", "-", "--jobs", "-1"],
        vec!["native", "--batch", "-", "--batch", "-"],
        vec!["native", "--batch", "-", "--", "tool"],
    ] {
        assert!(fast(&args).is_none(), "{args:?}");
    }
}

#[test]
fn shortcut_names_do_not_shadow_commands() {
    let command = <Cli as clap::CommandFactory>::command();
    for name in crate::tools::names().chain(["rg"]) {
        assert_eq!(
            command.find_subcommand(name).is_some(),
            matches!(name, "read" | "test" | "find"),
            "{name}"
        );
    }
}

pub(crate) fn parse_args<T: Args>(input: impl IntoIterator<Item = OsString>) -> Option<T> {
    let cmd = T::augment_args(clap::Command::new("ye").no_binary_name(true));
    let mut matched = cmd.try_get_matches_from(input).ok()?;
    T::from_arg_matches_mut(&mut matched).ok()
}

#[derive(Subcommand)]
pub enum Action {
    #[command(flatten)]
    Ops(crate::ops::Ops),
    #[command(flatten)]
    Analyze(crate::analysis::Analyze),
    #[command(flatten)]
    Creation(crate::creation::Creation),
    /// Preview local file and diagnostic excerpts for a task without contacting a model
    Brief {
        task: String,
        #[arg(long, conflicts_with_all = ["json", "detail", "raw"], help = "Omit the heading for a single complete, explicitly named source file")]
        text_only: bool,
    },
    #[command(about = "Send a task to Codex. Use --share-context to include local evidence")]
    Codex(Codex),
    /// Capture a program and report actionable diagnostics
    Run(Run),
    #[command(about = "Wait for a log event, file change or process exit using OS notifications")]
    Watch(crate::watch::Watch),
    #[command(about = "Extract failures, transitions and events from text or JSONL")]
    Logs(crate::logs::Logs),
    #[command(
        about = "Check TypeScript with cached results. Use --detail for file counts and timing"
    )]
    Check(crate::typecheck::Check),
    #[command(about = "Save or run a named workflow of native Ye commands")]
    Task(crate::task::Task),
    #[command(
        visible_alias = "adaptive",
        about = "Summarize text and errors. Add --store to keep a replay"
    )]
    Compact {
        #[arg(default_value = "-", help = "File, saved run ID or - for stdin")]
        input: String,
    },
    #[command(about = "List native commands and their supported operations")]
    Tools {
        #[arg(long, help = "Check the built-in command registry")]
        check: bool,
        name: Option<String>,
    },
    #[command(about = "Show Ye and third-party license texts. Use --raw for the full inventory")]
    Licenses,
    #[command(
        about = "Run a native tool, including the shell forms of find, read and test",
        long_about = r#"Run one native tool or reuse a trusted process with --session. Send one JSON object per line, for example {"args":["wc","-l"],"stdin":"a\nb\n"}. Prefix file queries or captured checks with ye, for example {"args":["ye","read","main.rs","2-6"]}. Responses have code and optional out and err strings. Set "raw":true on native tool requests for full output. Shortened replies have "truncated":true. Use stdin_base64 for binary input. Invalid UTF-8 returns out_base64 or err_base64. Requests are limited to 1 MiB. Set "slot":0 through 63 for conditional text responses. An identical request and complete successful response can return null. Retain the previous full reply in the client. Commands still run. Raw requests cannot use slots. Commands may write files or launch programs. Shell variables and the working directory reset after each request. EOF closes the process. Use {"args":["ye","native","--","program","arg"]} for a captured external program. It receives only the supplied input. Inherited streams, implicit native fallbacks and the timeout utility require a standalone invocation."#
    )]
    Tool(crate::tools::Tool),
    #[command(about = "Match, cut, limit and summarize a text file or stdin in one pass")]
    Filter(crate::filter::Filter),
    #[command(about = "Run a Bash or PowerShell script with its pipelines and shell state")]
    Shell(crate::tools::Shell),
    #[command(about = "Dispatch one command, using the original executable for unsupported forms")]
    Route(crate::route::Options),
    #[command(
        about = "Choose a summary or native execution, e.g. ye auto git status. Use route --agent --plan -- PROGRAM to preview"
    )]
    Auto {
        #[arg(required = true, trailing_var_arg = true, num_args = 1..)]
        argv: Vec<OsString>,
    },
    #[command(about = "Enable all workflow integrations or selected parts")]
    On(crate::workflow::Change),
    #[command(about = "Disable all workflow integrations or selected parts")]
    Off(crate::workflow::Change),
    #[command(
        visible_alias = "mode",
        about = "List active workflow integrations and switches"
    )]
    Switches,
    #[command(about = "Install this copy for your Windows account")]
    Install {
        #[arg(long)]
        directory: Option<std::path::PathBuf>,
        #[arg(
            long,
            help = "Add the managed folder to your user PATH for new terminals"
        )]
        add_path: bool,
    },
    #[command(
        visible_alias = "remove",
        about = "Remove managed Ye and disconnect its agents. Keep preferences, projects and saved runs"
    )]
    Uninstall {
        #[arg(long, help = "Managed folder, defaults to this executable's folder")]
        directory: Option<std::path::PathBuf>,
    },
    #[command(about = "Disconnect this copy's managed hooks and MCP registrations")]
    Detach {
        #[arg(long, hide = true)]
        managed_directory: Option<std::path::PathBuf>,
    },
    #[command(about = "Choose an agent preset or open interactive setup")]
    Setup {
        #[arg(value_enum)]
        preset: Option<crate::workflow::Preset>,
    },
    #[command(about = "Check, update or roll back a managed Windows installation")]
    Update(crate::updates::Options),
    #[command(
        about = "Inspect Ye, change preferences, get savings advice or install the agent skill"
    )]
    Settings {
        #[command(subcommand)]
        command: Option<crate::settings::Command>,
    },
    #[command(about = "Install or manage Ye MCP, or serve over stdin and stdout")]
    Mcp {
        #[command(subcommand)]
        command: Option<crate::mcp::install::Command>,
    },
    #[command(about = "Run the original executable with inherited streams and exit status")]
    Native {
        #[arg(required_unless_present="batch", last=true, num_args=1.., conflicts_with="batch")]
        argv: Vec<OsString>,
        #[arg(long, value_name = "FILE", conflicts_with_all = ["store", "json", "detail"], help = "Run argument arrays from JSON or - for stdin. Use an independent group for automatic parallelism. Closed child stdin, ordered stdout and stderr, first failing exit code")]
        batch: Option<PathBuf>,
        #[arg(long, short = 'j', requires = "batch", conflicts_with = "argv", value_parser = clap::value_parser!(u8).range(1..=8), help = "Simultaneous programs per group. Default 1, or 4 for explicitly independent groups with optimized calls on")]
        jobs: Option<u8>,
    },
    #[command(external_subcommand)]
    Shortcut(Vec<OsString>),
    /// Capture tests, highlighting failures and test totals
    Test(Run),
    /// Run project build, lint and test checks, or preview them with --plan
    Verify(Verify),
    /// List changed paths and likely dependent files and tests
    Affected {
        /// Project paths to seed instead of Git changes
        paths: Vec<PathBuf>,
        /// Show only affected tests
        #[arg(long)]
        tests: bool,
        #[arg(long, help = "List affected paths without import chains")]
        paths_only: bool,
    },
    #[command(
        about = "Ask a language server for references, callers, definitions, implementations or hover text"
    )]
    Refs(Refs),
    #[command(
        about = "List language server symbols and exact positions, optionally including bodies"
    )]
    Symbols(crate::refs::Symbols),
    #[command(about = "Show language server diagnostics for a file")]
    Diagnostics(crate::refs::Diagnostics),
    #[command(about = "Preview a workspace semantic rename, use --apply to write")]
    Rename(crate::edit::Rename),
    #[command(about = "Preview a symbol edit, use --apply to write")]
    Edit(crate::edit::Edit),
    #[command(about = "Preview literal or regex replacements, use --apply to write")]
    Replace(crate::edit::Replace),
    #[command(about = "Manage persistent project notes outside the checkout")]
    Memory {
        #[command(subcommand)]
        command: crate::memory::Memory,
    },
    #[command(about = "Summarize repository state, optionally with focused tracked patches")]
    Review {
        #[arg(
            long,
            help = "Compare syntax trees and suppress formatting-only changes"
        )]
        syntax: bool,
        #[arg(help = "Include staged and unstaged hunks, optionally limited to one path")]
        #[arg(long, num_args=0..=1, value_name="PATH")]
        patch: Option<Option<PathBuf>>,
    },
    #[command(
        about = "Apply a jq filter to JSON or JSON Lines",
        visible_alias = "json"
    )]
    Jq {
        filter: String,
        #[arg(default_value = "-")]
        file: PathBuf,
        #[arg(short = 'r', long)]
        raw_output: bool,
    },
    #[command(about = "Summarize GitHub pull requests, issues or CI using gh")]
    Gh {
        #[arg(value_enum)]
        kind: crate::insights::Feed,
        #[arg(short = 'R', long)]
        repo: Option<String>,
        #[arg(short, long, default_value_t=10, value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
    #[command(about = "Search opt-in command records in this workspace")]
    History {
        term: Option<String>,
        #[arg(long)]
        success: bool,
        #[arg(short, long, default_value_t=10, value_parser=clap::value_parser!(u32).range(1..))]
        limit: u32,
    },
    #[command(about = "Execute a successful remembered command by ID in its original directory")]
    Rerun { id: String },
    /// List saved runs in this workspace, newest first
    Runs {
        #[arg(long)]
        failed: bool,
        #[arg(long, short, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..))]
        limit: u32,
    },
    /// Check workspace tools and log storage without running project code
    Doctor {
        #[arg(
            long,
            conflicts_with = "release",
            help = "Repair recognized Ye hooks, stale MCP paths and the managed user PATH"
        )]
        fix: bool,
        #[arg(
            long,
            requires = "fix",
            help = "Preview repairs without writing changes"
        )]
        plan: bool,
        #[arg(
            long,
            help = "Check local release prerequisites and Git state without publishing"
        )]
        release: bool,
        #[arg(
            long,
            help = "Check for a newer release using the configured HTTPS feed"
        )]
        online: bool,
        /// Check an additional executable on PATH (repeatable)
        #[arg(long)]
        require: Vec<String>,
        #[arg(long, requires = "require", conflicts_with_all = ["release","fix","online"], help = "Check only explicitly requested executables")]
        only: bool,
    },
    /// Inspect a run ID, a file or - for stdin
    Errors {
        input: String,
        #[arg(help = "Logical lines by default, physical LF-delimited lines with --raw")]
        #[arg(long, short = 'L')]
        lines: Option<Lines>,
        #[arg(long, value_enum, default_value = "both")]
        stream: Stream,
    },
    #[command(about = "Replay the newest matching saved run without launching a command")]
    Last {
        #[arg(long)]
        failed: bool,
        #[arg(help = "Logical lines by default, physical LF-delimited lines with --raw")]
        #[arg(long, short = 'L')]
        lines: Option<Lines>,
        #[arg(long, value_enum, default_value = "both")]
        stream: Stream,
    },
    #[command(about = "Read several one-based ranges of one file in a single pass")]
    Slice {
        file: PathBuf,
        #[arg(required=true,num_args=1..)]
        ranges: Vec<Lines>,
    },
    /// Run read-only argument arrays from UTF-8 JSON stdin or a file
    Batch {
        #[arg(long, short)]
        file: Option<PathBuf>,
    },
    #[command(
        about = "Serve read-only JSON lines on stdin until EOF",
        long_about = r#"Send one JSON object per line, for example {"args":["map","src"]}. Use a read-only batch command. Pass the last response's tag as "if_none_match" to omit unchanged complete results. Set "text_only":true instead to receive successful complete results as JSON strings. Errors and truncated results remain objects. With optimized calls on, use ["map","src"] for plain text. Piped object requests retain JSON. Use --json to force JSON or --text-only to force text. In JSON mode, set "slot":0 through 63 to receive null when a successful complete reply and request are unchanged. Keep the prior full reply in the client. Slots cannot be combined with if_none_match. Parsed files stay in bounded memory until exit. Use --no-store to disable reuse."#
    )]
    Session {
        #[arg(long, conflicts_with_all = ["json", "raw", "detail", "store"], help = "Write successful replies as plain text in order. Report failures on stderr and exit nonzero")]
        text_only: bool,
    },
    #[command(about = "Show all workspace totals or manage tracking for this workspace")]
    Stats {
        #[arg(value_enum)]
        mode: Option<Mode>,
        #[arg(long, help = "Show or change the tracking default for all workspaces")]
        global: bool,
        #[arg(long, conflicts_with_all = ["mode", "global"], help = "Show saved totals across all workspaces")]
        all: bool,
        #[arg(long, conflicts_with_all = ["mode", "global", "all"], help = "Show only this workspace")]
        local: bool,
        #[arg(long, conflicts_with_all = ["mode", "global"], help = "Estimate older savings from local Codex command history by workspace")]
        estimate_history: bool,
    },
    #[command(
        about = "Delete workspace runs and caches. Add --memory or --kits to erase saved data"
    )]
    Purge {
        #[arg(long, help = "Also erase this workspace's saved notes")]
        memory: bool,
        #[arg(
            long,
            help = "Also erase all reusable kits saved by this user across projects"
        )]
        kits: bool,
    },
    #[command(about = "Delete only expired replays across workspaces in this storage location")]
    Cleanup,
    #[command(flatten)]
    Query(Query),
}

#[derive(Args)]
pub struct Codex {
    #[arg(
        long,
        help = "Let Ye include selected local context in the prompt. By default only the task is sent"
    )]
    pub share_context: bool,
    #[arg(
        required_unless_present_any = ["file", "questions"],
        help = "Task or extra instructions for a file brief"
    )]
    pub task: Option<String>,
    #[arg(
        short,
        long,
        value_name = "BRIEF",
        help = "Send a trusted local Markdown or text brief with --share-context"
    )]
    pub file: Option<PathBuf>,
    #[arg(long, value_name = "JSON", conflicts_with_all = ["file", "task", "with", "no_auto", "trust_project"], help = "Ask related questions in one request. Each JSON array item needs question and either evidence text or complete Ye replies in replies. Supply a local file or - for stdin. Preview with --dry-run, send with --share-context")]
    pub questions: Option<PathBuf>,
    #[arg(
        long,
        help = "Preview what --share-context would select without sending data or running checks"
    )]
    pub dry_run: bool,
    #[arg(long, conflicts_with_all = ["with", "trust_project"], help = "With --share-context, use only ordinary brief excerpts")]
    pub no_auto: bool,
    #[arg(
        long,
        help = "Suggest project checks, language servers and kit setup inside the Codex session only"
    )]
    pub trust_project: bool,
    /// Override automatic selection with verify, affected, refs, review, runs or doctor
    #[arg(long, num_args=1.., allow_hyphen_values=true, value_name="COMMAND")]
    pub with: Vec<OsString>,
    /// Additional codex exec arguments after --
    #[arg(last = true)]
    pub args: Vec<OsString>,
}

#[derive(Args)]
pub struct Verify {
    #[arg(long, conflicts_with_all = ["file", "actions"], help = "Run tests affected by Git changes, falling back to the full test suite when unsure")]
    pub affected: bool,
    #[arg(
        long,
        conflicts_with = "file",
        help = "Run only actionlint against GitHub workflows"
    )]
    pub actions: bool,
    /// Preview all checks without executing them
    #[arg(long)]
    pub plan: bool,
    /// Explicit UTF-8 JSON array of argument arrays, replacing detected checks
    #[arg(short, long)]
    pub file: Option<PathBuf>,
    /// Stop after the first unsuccessful check
    #[arg(long)]
    pub fail_fast: bool,
    #[arg(short = 'j', long, requires = "file", value_parser = clap::value_parser!(u8).range(1..=8), help = "Run independent explicit checks in groups of N without stdin. Default 1. A failed group finishes before fail-fast stops later groups")]
    pub jobs: Option<u8>,
    /// Per-check timeout in seconds
    #[arg(long, short = 't', value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,
}

#[derive(Args)]
pub struct Refs {
    pub file: PathBuf,
    /// A qualified declaration name or one-based LINE:COLUMN (UTF-16)
    pub symbol: String,
    #[arg(help = "Look up another name or position in the same document and session")]
    #[arg(long, value_name = "SYMBOL")]
    pub also: Vec<String>,
    /// Request incoming calls using the server's call hierarchy
    #[arg(long, group = "lookup")]
    pub callers: bool,
    #[arg(
        long,
        group = "lookup",
        help = "Label references with their enclosing local symbol where available"
    )]
    pub enclosing: bool,
    #[arg(
        long,
        help = "Interpret SYMBOL as a unique regex use site, targeting its first capture or the match"
    )]
    pub pattern: bool,
    #[arg(
        long,
        requires = "pattern",
        value_name = "SYMBOL",
        help = "Limit regex search to this declaration"
    )]
    pub within: Option<String>,
    #[arg(long, group = "lookup", help = "Go to the definition at a use site")]
    pub definition: bool,
    #[arg(long, group = "lookup", help = "Go to the declaration at a use site")]
    pub declaration: bool,
    #[arg(
        long,
        group = "lookup",
        alias = "implementation",
        help = "Find concrete implementations"
    )]
    pub implementations: bool,
    #[arg(
        long,
        group = "lookup",
        help = "Show signature, type and documentation"
    )]
    pub hover: bool,
    #[arg(long, conflicts_with_all = ["lookup", "also"], help = "List reference paths and one-based positions without source excerpts")]
    pub locations: bool,
    #[command(flatten)]
    pub lsp: Server,
}

#[derive(Args)]
pub struct Server {
    #[arg(
        long,
        help = "Override the document language ID for a custom server",
        requires = "server"
    )]
    pub language_id: Option<String>,
    /// Override the default stdio language server executable
    #[arg(long)]
    pub server: Option<OsString>,
    /// Literal argument to an explicit --server (repeatable)
    #[arg(long, requires = "server", allow_hyphen_values = true)]
    pub server_arg: Vec<OsString>,
    /// Overall language server timeout in seconds
    #[arg(long, short='t', help="Language server timeout in seconds (60 for rust-analyzer, 30 otherwise)", value_parser=clap::value_parser!(u64).range(1..=3600))]
    pub timeout: Option<u64>,
}

#[derive(Args)]
pub struct Run {
    #[arg(
        long,
        help = "Save encrypted arguments and output for history and rerun. Avoid secrets"
    )]
    pub remember: bool,
    /// Kill the process tree after this many seconds
    #[arg(long,short='t',value_parser=clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,
    /// Program and literal arguments. Use -- before the program
    #[arg(required_unless_present="argv_file",num_args=1..,trailing_var_arg=true)]
    pub argv: Vec<OsString>,
    /// Read a UTF-8 JSON array including program, preserving empty arguments
    #[arg(long, conflicts_with = "argv")]
    pub argv_file: Option<PathBuf>,
}
#[derive(Copy, Clone, ValueEnum)]
pub enum Mode {
    On,
    Off,
    Reset,
}
#[derive(Copy, Clone, ValueEnum)]
pub enum Stream {
    Both,
    Stdout,
    Stderr,
}

#[derive(Parser)]
#[command(name = "ye", disable_help_subcommand = true)]
pub struct BatchOp {
    #[command(subcommand)]
    pub op: Query,
}

#[derive(Args, Default)]
pub struct Find {
    #[arg(skip)]
    pub ripgrep: bool,
    #[arg(
        short = 'n',
        long,
        help = "Print one numbered row per hit instead of grouping identical matches"
    )]
    pub line_number: bool,
    #[arg(long,short='M',value_parser=clap::value_parser!(u32).range(1..),help="Limit displayed characters per match")]
    pub max_columns: Option<u32>,
    #[arg(
        long,
        requires = "max_columns",
        help = "Show the start of long lines instead of omitting them"
    )]
    pub max_columns_preview: bool,
    #[arg(
        long,
        help = "Also extract text from PDF, Office Open XML and ZIP files"
    )]
    pub documents: bool,
    #[command(flatten)]
    pub filters: crate::discovery::Filters,
    #[arg(long, value_parser=clap::value_parser!(u32).range(1..=10000), conflicts_with_all=["count","files_with_matches","plain","selection"], help="Include surrounding lines")]
    pub context: Option<u32>,
    #[command(flatten)]
    pub selection: crate::filter::Selection,
    #[arg(long, conflicts_with_all = ["count", "files_with_matches"], help = "Show just the selected text without paths or line numbers")]
    pub plain: bool,
    pub pattern: String,
    #[arg(value_name = "PATH", default_value = ".", num_args = 1..)]
    pub paths: Vec<PathBuf>,
    #[arg(short = 'i', long)]
    pub ignore_case: bool,
    #[arg(short = 'F', long, alias = "literal")]
    pub fixed_strings: bool,
    #[arg(
        short,
        long,
        help = "Count matching lines per file",
        conflicts_with_all = ["files_with_matches", "selection"]
    )]
    pub count: bool,
    #[arg(
        short = 'l',
        long,
        help = "List matching paths only",
        conflicts_with = "selection"
    )]
    pub files_with_matches: bool,
}

impl Find {
    pub(crate) fn parse(args: Vec<OsString>) -> Option<Self> {
        Self::simple(&args).or_else(|| parse_args(args))
    }

    fn simple(args: &[OsString]) -> Option<Self> {
        let mut search = Self::default();
        let mut input = args.iter();
        let operand = |s: &OsString| !s.is_empty() && !s.as_encoded_bytes().starts_with(b"-");
        loop {
            let arg = input.next()?;
            match arg.to_str()? {
                "-n" | "--line-number" if !search.line_number => search.line_number = true,
                "-i" | "--ignore-case" if !search.ignore_case => search.ignore_case = true,
                "-F" | "--fixed-strings" if !search.fixed_strings => search.fixed_strings = true,
                "-g" | "--glob" => {
                    let glob = input.next()?;
                    if !operand(glob) {
                        return None;
                    }
                    search.filters.glob.push(glob.to_str()?.to_owned());
                }
                value if operand(arg) => {
                    search.pattern = value.to_owned();
                    break;
                }
                _ => return None,
            }
        }
        for path in input {
            if !operand(path) {
                return None;
            }
            search.paths.push(path.into());
        }
        if search.paths.is_empty() {
            search.paths.push(".".into());
        }
        Some(search)
    }
}

#[derive(Subcommand)]
pub enum Query {
    #[command(
        about = "Read a file, numbered range or symbol. Oversized files get a short preview unless you set --budget or --raw"
    )]
    Read {
        file: PathBuf,
        #[arg(conflicts_with_all=["lines","symbol"])]
        range: Option<Lines>,
        #[arg(short = 'L', long, conflicts_with = "symbol")]
        lines: Option<Lines>,
        #[arg(long, short)]
        symbol: Option<String>,
    },
    #[command(about = "Regex search (-F literal, -i ignore case, -c line counts, -l paths)")]
    Find(Find),
    /// Locate files by case-insensitive name substring
    Files {
        #[command(flatten)]
        filters: crate::discovery::Filters,
        #[arg(default_value = "")]
        name: String,
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    #[command(about = "Show a compact directory tree with Git status")]
    Tree {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[command(flatten)]
        filters: crate::discovery::Filters,
    },
    /// Show short Git status
    Status,
    /// Show a unified Git diff with minimal context
    Diff {
        #[arg(long, alias = "cached")]
        staged: bool,
        path: Option<PathBuf>,
    },
    #[command(about = "List matching syntactic declarations and their ranges, without bodies")]
    Locate {
        symbol: String,
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long, help = "Match part of a qualified name")]
        substring: bool,
        #[command(flatten)]
        filter: crate::navigation::SymbolFilter,
    },
    #[command(about = "Find syntactic declarations and show their source in one pass")]
    Def {
        symbol: String,
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(
            long,
            value_name = "SYMBOL",
            help = "Include another name in the same search (64 names total)"
        )]
        also: Vec<String>,
    },
    /// Outline declarations, signatures and imports
    Map {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[command(flatten)]
        filter: crate::navigation::SymbolFilter,
    },
    /// Rank definitions, changes, usages and nearby tests
    Context {
        term: String,
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Include diagnostics from a specific saved run
        #[arg(long)]
        run: Option<String>,
    },
}
impl Query {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Read { .. } => "read",
            Self::Find(_) => "find",
            Self::Tree { .. } => "tree",
            Self::Files { .. } => "files",
            Self::Status => "status",
            Self::Diff { .. } => "diff",
            Self::Map { .. } => "map",
            Self::Locate { .. } => "locate",
            Self::Def { .. } => "def",
            Self::Context { .. } => "context",
        }
    }
}
impl Action {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Analyze(a) => a.name(),
            Self::Ops(action) => action.name(),
            Self::Creation(action) => action.name(),
            Self::Brief { .. } => "brief",
            Self::Codex(_) => "codex",
            Self::Run(_) => "run",
            Self::Watch(_) => "watch",
            Self::Logs(_) => "logs",
            Self::Check(_) => "check",
            Self::Task(_) => "task",
            Self::Compact { .. } => "compact",
            Self::Tool(_) | Self::Shortcut(_) => "tool",
            Self::Tools { .. } => "tools",
            Self::Licenses => "licenses",
            Self::Route(_) => "route",
            Self::Auto { .. } => "auto",
            Self::On(_) => "on",
            Self::Off(_) => "off",
            Self::Switches => "switches",
            Self::Install { .. } => "install",
            Self::Uninstall { .. } => "uninstall",
            Self::Detach { .. } => "detach",
            Self::Setup { .. } => "setup",
            Self::Update(_) => "update",
            Self::Settings { .. } => "settings",
            Self::Mcp { .. } => "mcp",
            Self::Native { .. } => "native",
            Self::Filter(_) => "filter",
            Self::Shell(_) => "shell",
            Self::Test(_) => "test",
            Self::Verify(_) => "verify",
            Self::Affected { .. } => "affected",
            Self::Refs(_) => "refs",
            Self::Symbols(_) => "symbols",
            Self::Diagnostics(_) => "diagnostics",
            Self::Edit(_) => "edit",
            Self::Replace(_) => "replace",
            Self::Rename(_) => "rename",
            Self::Memory { .. } => "memory",
            Self::Review { .. } => "review",
            Self::Jq { .. } => "jq",
            Self::Gh { .. } => "gh",
            Self::History { .. } => "history",
            Self::Rerun { .. } => "rerun",
            Self::Runs { .. } => "runs",
            Self::Doctor { .. } => "doctor",
            Self::Errors { .. } => "errors",
            Self::Last { .. } => "last",
            Self::Batch { .. } => "batch",
            Self::Session { .. } => "session",
            Self::Slice { .. } => "slice",
            Self::Stats { .. } => "stats",
            Self::Purge { .. } => "purge",
            Self::Cleanup => "cleanup",
            Self::Query(q) => q.name(),
        }
    }
}
