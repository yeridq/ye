use crate::{Report, cli::Mode, impact, storage, workflow};
use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand, ValueEnum};
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use std::{env, fs, path::PathBuf};

#[derive(Subcommand)]
pub(crate) enum Command {
    #[command(about = "Preview global switches together. Add --apply to save")]
    Set(Switches),
    #[command(about = "Preview a tracking, estimates or update setting. Add --apply to save")]
    Preference(Preference),
    #[command(about = "Preview or enable optimized launches and session output for this account")]
    Optimize {
        #[arg(value_name = "on|off", action = clap::ArgAction::Set, value_parser = clap::builder::BoolishValueParser::new())]
        enabled: Option<bool>,
        #[arg(
            long,
            requires = "enabled",
            help = "Save the previewed preference and refresh executable checks"
        )]
        apply: bool,
    },
    #[command(about = "Suggest ways to reduce output tokens in this workspace")]
    Advise,
    #[command(
        about = "Pin existing Ye hooks to this executable without changing switches or trust"
    )]
    PinHooks {
        #[arg(long, help = "Save the previewed changes")]
        apply: bool,
    },
    #[command(about = "Install the bundled ye-settings skill for this user")]
    Install { agent: Agent },
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Switches {
    #[arg(long = "on", value_delimiter = ',', value_name = "PART", help = workflow::HELP)]
    #[serde(default)]
    enable: Vec<String>,
    #[arg(long = "off", value_delimiter = ',', value_name = "PART")]
    #[serde(default)]
    disable: Vec<String>,
    #[arg(long)]
    #[serde(default)]
    apply: bool,
}

impl Switches {
    pub fn run(&self) -> Result<Report> {
        workflow::configure(&self.enable, &self.disable, self.apply)
    }
}

#[derive(Clone, Copy, ValueEnum, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Name {
    Estimates,
    WorkspaceEstimates,
    Stats,
    DefaultStats,
    AutoUpdate,
}

impl Name {
    fn current(self) -> Result<bool> {
        match self {
            Self::Estimates => impact::enabled(),
            Self::WorkspaceEstimates => impact::workspace_enabled(),
            Self::Stats => storage::tracking_enabled(),
            Self::DefaultStats => storage::tracking_default(),
            Self::AutoUpdate => crate::updates::automatic(),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Estimates => "Global estimates",
            Self::WorkspaceEstimates => "Workspace estimates",
            Self::Stats => "Workspace stats",
            Self::DefaultStats => "Global default-stats",
            Self::AutoUpdate => "Installation auto-update",
        }
    }
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preference {
    name: Name,
    #[arg(value_name = "on|off", action = clap::ArgAction::Set, value_parser = clap::builder::BoolishValueParser::new())]
    enabled: bool,
    #[arg(long)]
    #[serde(default)]
    apply: bool,
}

fn state(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

impl Preference {
    pub fn run(&self, no_store: bool) -> Result<Report> {
        ensure!(
            !no_store || !self.apply,
            "Collection is paused by no-store. Preferences are read-only"
        );
        let old = self.name.current()?;
        let mode = if self.enabled { Mode::On } else { Mode::Off };
        if self.apply {
            match self.name {
                Name::Estimates => impact::set_enabled(self.enabled)?,
                Name::WorkspaceEstimates => impact::control(mode)?,
                Name::Stats => storage::set_tracking(self.enabled)?,
                Name::AutoUpdate => crate::updates::set_automatic(self.enabled, None)?,
                Name::DefaultStats => {
                    storage::global_stats(Some(mode))?;
                }
            }
            ensure!(
                self.name.current()? == self.enabled,
                "Setting changed during update"
            );
        }
        let action = if self.apply { "Saved" } else { "Preview" };
        let mut text = format!(
            "{action} · {} {} -> {}",
            self.name.label(),
            state(old),
            state(self.enabled)
        );
        match self.name {
            Name::WorkspaceEstimates | Name::Stats => {
                text.push_str(&format!(
                    "\nWorkspace {}",
                    storage::project_label(&storage::project()?)
                ));
                if matches!(self.name, Name::WorkspaceEstimates)
                    && self.enabled
                    && !impact::enabled()?
                {
                    text.push_str("\nMeasurement stays paused while global estimates are off");
                }
            }
            Name::DefaultStats => text.push_str("\nExisting workspace overrides take priority"),
            Name::AutoUpdate => text.push_str("\nDaily updates on menu launch"),
            Name::Estimates => {}
        }
        Ok(Report::ok(text))
    }
}

pub(crate) fn show(no_store: bool) -> Result<Report> {
    let switches = workflow::State::load()?;
    let mut report = if switches.fresh {
        Report::ok(format!(
            "Ye off\nOff  {}\nGroups  git files checks agents shell all",
            workflow::PARTS.join(" ")
        ))
    } else {
        switches.report()
    };
    let estimates = impact::enabled()?;
    report.text.push_str(if crate::optimized::enabled() {
        "\nOptimized calls on"
    } else {
        "\nOptimized calls off"
    });
    let auto_update = match crate::updates::automatic() {
        Ok(on) => state(on),
        Err(_) => "unavailable",
    };
    report.text.push_str(&format!(
        "\nGlobal · estimates {} · default-stats {}\nInstallation · auto-update {auto_update}\nWorkspace {}\nworkspace-estimates {} · stats {}",
        state(estimates), state(storage::tracking_default()?), storage::project_label(&storage::project()?),
        state(impact::workspace_enabled()?), state(storage::tracking_enabled()?)
    ));
    if no_store {
        report.text.push_str("\nCollection paused by no-store");
    } else if !estimates {
        report
            .text
            .push_str("\nWorkspace estimates require global estimates");
    }
    Ok(report)
}

const TIPS: &[(&str, &str)] = &[
    ("status", "ye status for short Git status"),
    ("diff", "ye diff --staged for staged changes only"),
    (
        "search",
        "ye find -l PATTERN PATH before requesting matching lines",
    ),
    ("read", "ye read FILE START-END for a focused excerpt"),
    ("logs", "ye compact LOG to keep failures and final output"),
    ("navigation", "ye def NAME PATH to read just the definition"),
    ("check", "ye check for quick TypeScript feedback"),
    (
        "test",
        "ye test -- PROGRAM ARGS for test failures and totals",
    ),
];

pub(crate) fn advise(no_store: bool) -> Result<Report> {
    let switches = workflow::State::load()?;
    let mut lines = vec![format!(
        "Output token estimates · {}",
        storage::project_label(&storage::project()?)
    )];
    if !no_store && storage::tracking_enabled()? {
        let stats = storage::statistics(None, None)?;
        lines.push(format!(
            "{} workspace commands · ~{} returned · ~{} saved directly across {} comparable captures ({} bytes/token)",
            stats.commands,
            stats.tokens_used,
            stats.tokens_saved,
            stats.comparable,
            storage::BYTES_PER_TOKEN
        ));
        lines.push(stats.reuse_summary());
        if stats.cuts > 0 {
            lines.push(format!("{} truncated · narrow searches with --head or use ye slice FILE RANGES before raising budgets", stats.cuts));
        }
    }
    let profile = if no_store {
        impact::Profile::default()
    } else {
        impact::Profile::load()
    };
    let mut findings = Vec::new();
    let mut awaiting_comparison = false;
    for &(part, tip) in TIPS {
        let sample = profile.summary(part);
        awaiting_comparison |= sample.runs >= impact::MIN_RUNS;
        if let Some(delta) = sample.tokens {
            let volume = sample.avg_tokens.saturating_mul(sample.runs);
            findings.push((
                std::cmp::Reverse(volume),
                format!(
                    "{part} · {delta:+}% · {} local runs · ~{} tokens/run · switch {}\n  Try {tip}",
                    sample.runs,
                    sample.avg_tokens,
                    state(switches.enabled(part))
                ),
            ));
        }
    }
    if findings.is_empty() {
        let reason = if no_store {
            "Local measurements skipped by no-store".into()
        } else if profile.status() == "paused" {
            "Personal estimates paused".into()
        } else if awaiting_comparison {
            "No comparable input or raw output yet".into()
        } else {
            format!(
                "Local comparisons need {}+ runs per category",
                impact::MIN_RUNS
            )
        };
        lines.push(reason);
        lines.push("General tips for reducing output".into());
        for &(part, tip) in TIPS {
            if matches!(part, "search" | "read" | "logs") {
                lines.push(format!("  Try {tip}"));
            }
        }
    } else {
        findings.sort();
        lines.push("Largest outputs first · change vs input or raw output".into());
        lines.extend(findings.into_iter().take(3).map(|(_, text)| text));
    }
    lines.push("Switches affect routing and guidance. No settings changed.".into());
    Ok(Report::ok(lines.join("\n")))
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Agent {
    Codex,
    Claude,
}

fn install(agent: Agent) -> Result<Report> {
    let home = || {
        env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(PathBuf::from)
    };
    let base = match agent {
        Agent::Codex => home().map(|p| p.join(".agents")),
        Agent::Claude => env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| home().map(|p| p.join(".claude"))),
    }
    .context("Missing agent home")?;
    ensure!(base.is_absolute(), "Expected absolute agent home");
    let skills = base.join("skills");
    let dest = skills.join("ye-settings");
    let mut files = vec![(
        "SKILL.md",
        include_str!("../integrations/ye-settings/SKILL.md"),
    )];
    if matches!(agent, Agent::Codex) {
        files.push((
            "agents/openai.yaml",
            include_str!("../integrations/ye-settings/agents/openai.yaml"),
        ));
    }
    if dest.try_exists()? {
        ensure!(
            files
                .iter()
                .all(|(file, content)| fs::read_to_string(dest.join(file))
                    .is_ok_and(|s| s == *content)),
            "Existing skill differs. Left {} untouched",
            dest.display()
        );
        return Ok(Report::ok(format!(
            "Already installed · {}",
            dest.display()
        )));
    }
    fs::create_dir_all(&skills)?;
    let temp = tempfile::tempdir_in(&skills)?;
    for (file, contents) in files {
        let path = temp.path().join(file);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, contents)?;
    }
    fs::rename(temp.path(), &dest)?;
    Ok(Report::ok(format!(
        "Installed {} · start a new agent session with ye on PATH",
        dest.display()
    )))
}

pub(crate) fn run(command: Option<&Command>, no_store: bool) -> Result<Report> {
    match command {
        None => show(no_store),
        Some(Command::Set(switches)) => switches.run(),
        Some(Command::Preference(preference)) => preference.run(no_store),
        Some(Command::Optimize { enabled, apply }) => {
            crate::optimized::configure(*enabled, *apply, no_store)
        }
        Some(Command::Advise) => advise(no_store),
        Some(Command::PinHooks { apply }) => workflow::pin_hooks(*apply),
        Some(Command::Install { agent }) => install(*agent),
    }
}
