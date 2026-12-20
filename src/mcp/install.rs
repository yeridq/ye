use crate::{Report, settings::Agent, storage};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::PathBuf,
};
use toml_edit::{DocumentMut, Item, Table};

pub(crate) const CLIENTS: [Agent; 2] = [Agent::Codex, Agent::Claude];

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    #[command(about = "Register this Ye executable with one agent or all detected agents")]
    Install { agent: Option<Agent> },
    #[command(about = "Show the user-level MCP registration for each agent")]
    Status,
    #[command(about = "Remove registrations for this Ye executable")]
    Uninstall { agent: Option<Agent> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Missing,
    Ready,
    Installed,
    Custom,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Missing => "Not detected",
            Self::Ready => "Ready",
            Self::Installed => "Installed",
            Self::Custom => "Name in use",
        }
    }
}

impl Agent {
    pub fn title(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
        }
    }

    fn config(self) -> Result<(PathBuf, bool)> {
        let (key, program) = match self {
            Self::Codex => ("CODEX_HOME", "codex"),
            Self::Claude => ("CLAUDE_CONFIG_DIR", "claude"),
        };
        let custom = env::var_os(key).map(PathBuf::from);
        let home = env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(PathBuf::from);
        let dir = custom
            .clone()
            .or_else(|| home.as_ref().map(|h| h.join(format!(".{program}"))))
            .context("Missing agent home")?;
        ensure!(dir.is_absolute(), "Expected absolute agent home");
        let path = match self {
            Self::Codex => dir.join("config.toml"),
            Self::Claude if custom.is_some() || dir.join(".claude.json").is_file() => {
                dir.join(".claude.json")
            }
            Self::Claude => home.context("Missing home")?.join(".claude.json"),
        };
        let detected = dir.is_dir() || path.is_file() || which::which(program).is_ok();
        Ok((path, detected))
    }
}

struct Registration {
    path: PathBuf,
    before: Option<String>,
    status: Status,
    after: Option<String>,
}

fn codex(raw: &str, exe: &str, install: Option<bool>) -> Result<(Status, Option<String>)> {
    let mut doc = raw
        .parse::<DocumentMut>()
        .map_err(|_| anyhow::anyhow!("Invalid Codex config.toml"))?;
    let servers = doc
        .entry("mcp_servers")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .context("Invalid mcp_servers table")?;
    let status = match servers.get("ye") {
        None => Status::Ready,
        Some(item)
            if item.as_table_like().is_some_and(|t| {
                t.len() == 2
                    && t.get("command").and_then(Item::as_str) == Some(exe)
                    && t.get("args").and_then(Item::as_array).is_some_and(|a| {
                        a.len() == 1 && a.get(0).and_then(toml_edit::Value::as_str) == Some("mcp")
                    })
            }) =>
        {
            Status::Installed
        }
        Some(_) => Status::Custom,
    };
    match (status, install) {
        (Status::Ready, Some(true)) => {
            let mut entry = Table::new();
            entry.insert("command", toml_edit::value(exe));
            entry.insert(
                "args",
                toml_edit::value(toml_edit::Array::from_iter(["mcp"])),
            );
            servers.insert("ye", Item::Table(entry));
        }
        (Status::Installed, Some(false)) => {
            servers.remove("ye");
        }
        _ => return Ok((status, None)),
    }
    Ok((status, Some(doc.to_string())))
}

fn claude(raw: &str, exe: &str, install: Option<bool>) -> Result<(Status, Option<String>)> {
    let mut doc: Value = serde_json::from_str(raw).context("Invalid Claude .claude.json")?;
    let servers = doc
        .as_object_mut()
        .context("Invalid Claude config")?
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("Invalid mcpServers object")?;
    let entry = json!({"type":"stdio","command":exe,"args":["mcp"],"env":{}});
    let status = match servers.get("ye") {
        None => Status::Ready,
        Some(v) if v == &entry => Status::Installed,
        Some(_) => Status::Custom,
    };
    match (status, install) {
        (Status::Ready, Some(true)) => {
            servers.insert("ye".into(), entry);
        }
        (Status::Installed, Some(false)) => {
            servers.remove("ye");
        }
        _ => return Ok((status, None)),
    }
    Ok((status, Some(serde_json::to_string_pretty(&doc)? + "\n")))
}

impl Registration {
    fn load(agent: Agent, install: Option<bool>, auto: bool) -> Result<Self> {
        Self::for_executable(agent, install, auto, &env::current_exe()?)
    }

    fn for_executable(
        agent: Agent,
        install: Option<bool>,
        auto: bool,
        exe: &std::path::Path,
    ) -> Result<Self> {
        let (path, detected) = agent.config()?;
        let before = match fs::symlink_metadata(&path) {
            Ok(meta) => {
                ensure!(meta.is_file(), "Expected a regular config file");
                Some(fs::read_to_string(&path)?)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let exe = exe.to_str().context("Expected a UTF-8 path to Ye")?;
        let raw = before.as_deref().map(|s| s.trim_start_matches('\u{feff}'));
        let (status, after) = if !detected && auto {
            (Status::Missing, None)
        } else {
            match agent {
                Agent::Codex => codex(raw.unwrap_or_default(), exe, install)?,
                Agent::Claude => claude(raw.unwrap_or("{}"), exe, install)?,
            }
        };
        Ok(Self {
            path,
            before,
            status,
            after,
        })
    }

    fn save(self) -> Result<()> {
        let Some(contents) = self.after else {
            return Ok(());
        };
        let dir = self.path.parent().context("Missing config folder")?;
        storage::create(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(contents.as_bytes())?;
        file.flush()?;
        if let Some(before) = self.before {
            ensure!(
                fs::symlink_metadata(&self.path)?.is_file()
                    && fs::read_to_string(&self.path)? == before,
                "Agent config changed. Refresh and try again"
            );
            file.persist(self.path)?;
        } else {
            file.persist_noclobber(self.path)?;
        }
        Ok(())
    }
}

pub(crate) fn status(agent: Agent) -> Result<Status> {
    Ok(Registration::load(agent, None, true)?.status)
}

pub(crate) fn repair(agent: Agent) -> Result<Option<crate::workflow::Edit>> {
    let entry = Registration::load(agent, None, true)?;
    if entry.status != Status::Custom {
        return Ok(None);
    }
    let before = entry.before.as_deref().context("Missing MCP config")?;
    let raw = before.trim_start_matches('\u{feff}');
    let old = match agent {
        Agent::Codex => raw
            .parse::<toml::Table>()?
            .get("mcp_servers")
            .and_then(|v| v.get("ye"))
            .and_then(|v| v.get("command"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        Agent::Claude => serde_json::from_str::<Value>(raw)?["mcpServers"]["ye"]["command"]
            .as_str()
            .map(str::to_owned),
    };
    let Some(old) = old else { return Ok(None) };
    if !crate::workflow::missing_ye(std::path::Path::new(&old))? {
        return Ok(None);
    }
    let edit = match agent {
        Agent::Codex => codex,
        Agent::Claude => claude,
    };
    let Some(stripped) = edit(raw, &old, Some(false))?.1 else {
        return Ok(None);
    };
    let exe = env::current_exe()?;
    let mut after = edit(
        &stripped,
        exe.to_str().context("Invalid Ye path")?,
        Some(true),
    )?
    .1
    .context("Cannot replace managed MCP path")?;
    if before.starts_with('\u{feff}') {
        after.insert(0, '\u{feff}');
    }
    Ok(Some(crate::workflow::Edit {
        path: entry.path,
        before: entry.before,
        after,
    }))
}

pub(crate) fn removal(
    agent: Agent,
    exe: &std::path::Path,
) -> Result<Option<crate::workflow::Edit>> {
    let plan = Registration::for_executable(agent, Some(false), true, exe)?;
    Ok(plan.after.map(|after| crate::workflow::Edit {
        path: plan.path,
        before: plan.before,
        after,
    }))
}

pub(crate) fn run(cmd: &Command) -> Result<Report> {
    let (target, install) = match *cmd {
        Command::Install { agent } => (agent, Some(true)),
        Command::Uninstall { agent } => (agent, Some(false)),
        Command::Status => (None, None),
    };
    let clients = target.as_slice();
    let clients = if clients.is_empty() {
        &CLIENTS[..]
    } else {
        clients
    };
    let mut plans = Vec::new();
    for &client in clients {
        let plan = Registration::load(client, install, target.is_none())
            .with_context(|| client.title())?;
        if install.is_some() && plan.status == Status::Custom {
            bail!(
                "{} already has a different MCP server named ye. Left it unchanged",
                client.title()
            );
        }
        plans.push((client, plan));
    }
    ensure!(
        install != Some(true) || plans.iter().any(|(_, p)| p.status != Status::Missing),
        "No agents detected. Use ye mcp install codex or ye mcp install claude"
    );
    let mut lines = Vec::new();
    let mut changed = false;
    for (agent, plan) in plans {
        let result = match (install, plan.after.is_some()) {
            (Some(true), true) => "Installed",
            (Some(false), true) => "Removed",
            (Some(false), false) => "Not installed",
            _ => plan.status.label(),
        };
        changed |= plan.after.is_some();
        plan.save()
            .with_context(|| format!("{} update failed. Check ye mcp status", agent.title()))?;
        lines.push(format!("{} · {result}", agent.title()));
    }
    if changed {
        lines.push("Restart the agent to reload MCP servers.".into());
    }
    Ok(Report::ok(lines.join("\n")))
}
