pub(crate) mod hooks;
pub(crate) mod rewrite;
use crate::{Report, storage};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(crate) const PARTS: &[&str] = &[
    "status",
    "diff",
    "search",
    "read",
    "logs",
    "navigation",
    "check",
    "test",
    "codex",
    "claude",
    "rtk",
    "brief-log",
];
const OLD: &str =
    "Use `rtk git status` for noisy worktrees and `brief-log <file>` for verbose logs on Windows.";
pub(crate) const HELP: &str = "status, diff, search, read, logs, navigation, check, test, codex, claude, rtk, brief-log. Groups: git, files, checks, agents, shell, all";

#[derive(clap::Args)]
pub struct Change {
    #[arg(value_name="PART",value_delimiter=',',help=HELP)]
    parts: Vec<String>,
    #[arg(long, hide = true)]
    link: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct State {
    #[serde(skip)]
    pub fresh: bool,
    linked: bool,
    disabled: BTreeSet<String>,
}

pub(crate) fn members(name: &str) -> Result<Vec<&'static str>> {
    let parts = match name.to_ascii_lowercase().as_str() {
        "all" => PARTS.to_vec(),
        "git" => vec!["status", "diff"],
        "agents" => vec!["codex", "claude"],
        "shell" | "shortcuts" | "terminal" => vec!["rtk", "brief-log"],
        "files" => vec!["search", "read", "navigation"],
        "checks" | "verify" => vec!["check", "test"],
        "find" | "rg" | "grep" => vec!["search"],
        "log" | "compact" | "errors" => vec!["logs"],
        "cat" | "get-content" => vec!["read"],
        "typescript" | "tsc" => vec!["check"],
        "nav" | "map" | "def" | "refs" => vec!["navigation"],
        "run" | "tests" => vec!["test"],
        value => vec![
            *PARTS
                .iter()
                .find(|p| **p == value)
                .with_context(|| format!("Unknown switch {name:?}. Choose {HELP}"))?,
        ],
    };
    Ok(parts)
}

impl Default for State {
    fn default() -> Self {
        Self {
            fresh: true,
            linked: false,
            disabled: PARTS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

impl State {
    pub fn all_off(&self) -> bool {
        PARTS.iter().all(|part| !self.enabled(part))
    }

    pub fn load() -> Result<Self> {
        let path = storage::base_dir()?.join("workflow.json");
        match fs::read(&path) {
            Ok(data) => {
                Ok(serde_json::from_slice(&data).with_context(|| path.display().to_string())?)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn enabled(&self, part: &str) -> bool {
        !self.disabled.contains(part)
    }

    fn shortcut(&self, name: &str) -> bool {
        self.enabled(name) && self.enabled(if name == "rtk" { "status" } else { "logs" })
    }

    pub(crate) fn report(&self) -> Report {
        let mut on = Vec::new();
        let mut off = Vec::new();
        let mut connections = String::new();
        let mut disconnected = Vec::new();
        for &p in PARTS {
            if matches!(p, "codex" | "claude") {
                let status = if self.enabled(p) {
                    hooks::status(p).unwrap_or_else(|e| format!("disconnected · {e}"))
                } else {
                    "off".into()
                };
                connections += &format!("\n{p} hook  {status}");
                if hooks::disconnected(&status) {
                    disconnected.push(p);
                    continue;
                }
            }
            if self.enabled(p) {
                on.push(p)
            } else {
                off.push(p)
            }
        }
        let mode = if on.is_empty() {
            "off"
        } else if off.is_empty() && disconnected.is_empty() {
            "on"
        } else {
            "mixed"
        };
        if self.fresh {
            return Report::ok(
                "Ye off\nRun ye to set up Codex or Claude Code, or ye on to enable both.",
            );
        }
        let mut text = format!("Ye {mode}");
        if !on.is_empty() {
            text += &format!("\nOn   {}", on.join(" "));
        }
        if !off.is_empty() {
            text += &format!("\nOff  {}", off.join(" "));
        }
        if self.linked {
            let active = ["rtk", "brief-log"]
                .into_iter()
                .filter(|n| self.shortcut(n))
                .collect::<Vec<_>>();
            text += &format!(
                "\nLive shortcuts  {}",
                if active.is_empty() {
                    "none".into()
                } else {
                    active.join(" ")
                }
            );
        } else {
            text += "\nGuidance and shortcut files not linked";
        }
        if !disconnected.is_empty() {
            text += &format!("\nConfigured, disconnected  {}", disconnected.join(" "));
        }
        text += &connections;
        text += "\nGroups  git files checks agents shell all";
        Report::ok(text)
    }

    fn guidance(&self, agent: &str, legacy: bool) -> String {
        if !self.enabled(agent) {
            return OLD.to_owned();
        }
        let mut lines = vec![];
        for (part, line) in [
            (
                "status",
                "Use `ye status` for Git status and `ye review` for change summaries.",
            ),
            (
                "diff",
                "Use `ye diff` or `ye diff --staged` for concise patches.",
            ),
            (
                "read",
                "Use `ye read FILE [START-END]` and `ye slice` for source excerpts.",
            ),
            (
                "search",
                "Use `ye ls -1` for listings, `ye files` for filenames and `ye find [-iFlc] PATTERN PATH...` for searches. Line numbers are automatic. Use `-g` for globs, `--head N` for matches and `ye --raw find -l PATTERN | ye head -n N` for limited paths.",
            ),
            (
                "navigation",
                "Use `ye def`, `ye map`, `ye refs` and `ye batch` for code navigation.",
            ),
            (
                "logs",
                "Use `ye compact FILE` for verbose logs and `ye errors ID` for recorded failures.",
            ),
            (
                "check",
                "Use `ye check` for quick TypeScript feedback. Keep the project compiler for final verification.",
            ),
            (
                "test",
                "Use `ye test -- PROGRAM ARGS` for summarized test results and `ye verify --plan` to discover checks.",
            ),
        ] {
            if self.enabled(part) {
                lines.push(if legacy && part == "search" {
                    "Use `ye find PATTERN PATH` and `ye files` for searches."
                } else {
                    line
                })
            }
        }
        if lines.is_empty() {
            return OLD.to_owned();
        }
        if legacy {
            return format!(
                "Prefer Ye for these tasks when available. {} Use native tools for other tasks, scripts, pipes, exact output or explicit tool requests. Use `--no-store` with sensitive data. Respect `ye switches` when toggles change during a session.",
                lines.join(" ")
            );
        }
        format!(
            "Use Ye directly for every supported operation, including each step of compound commands. Check `ye tools` and `ye NAME --help` for coverage. {} Use native tools when Ye lacks required behavior, for exact script semantics or explicit requests. Use `--no-store` with sensitive data. Respect `ye switches` when toggles change during a session.",
            lines.join(" ")
        )
    }
}

fn replace(path: &Path, contents: &[u8]) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("missing parent")?)?;
    temp.write_all(contents)?;
    temp.flush()?;
    temp.persist(path)?;
    Ok(())
}

fn launcher(name: &str) -> String {
    format!(
        "@echo off\r\n\"%USERPROFILE%\\.cargo\\bin\\ye.exe\" route --agent -- {name} %*\r\nexit /b %errorlevel%\r\n"
    )
}

pub fn original(path: PathBuf) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_ascii_lowercase();
    if let Some(name @ ("rtk" | "brief-log")) = stem.to_str()
        && path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("cmd"))
        && fs::read_to_string(&path).is_ok_and(|s| s == launcher(name))
    {
        return path.with_file_name(format!("{name}.ye-original.cmd"));
    }
    path
}

pub(crate) struct Edit {
    pub(crate) path: PathBuf,
    pub(crate) before: Option<String>,
    pub(crate) after: String,
}

const AGENTS: [(&str, &str); 2] = [
    ("codex", ".codex/AGENTS.md"),
    ("claude", ".claude/CLAUDE.md"),
];

fn edits(before: &State, after: &State) -> Result<Vec<Edit>> {
    let home = PathBuf::from(env::var_os("USERPROFILE").context("USERPROFILE unavailable")?);
    ensure!(home.is_absolute(), "Expected absolute user profile");
    let mut changes = Vec::new();
    for (agent, local) in AGENTS {
        let path = home.join(local);
        let old = if before.linked {
            before.guidance(agent, false)
        } else {
            OLD.to_owned()
        };
        let new = after.guidance(agent, false);
        if old == new {
            continue;
        }
        let content = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        let old = if before.linked && !content.contains(&old) {
            before.guidance(agent, true)
        } else {
            old
        };
        ensure!(
            content.matches(&old).count() == 1,
            "{} guidance changed. No switches applied.",
            path.display()
        );
        let updated = content.replacen(&old, &new, 1);
        changes.push(Edit {
            path,
            before: Some(content),
            after: updated,
        });
    }
    for name in ["rtk", "brief-log"] {
        let path = home.join(format!(".local/bin/{name}.cmd"));
        let backup = path.with_file_name(format!("{name}.ye-original.cmd"));
        let active = before.linked && before.shortcut(name);
        if active == after.shortcut(name) {
            continue;
        }
        let current = fs::read_to_string(&path)?;
        let original = if backup.exists() {
            fs::read_to_string(&backup)?
        } else {
            ensure!(
                !active && current != launcher(name),
                "Missing original {name} launcher"
            );
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&backup)?;
            file.write_all(current.as_bytes())?;
            current.clone()
        };
        let wrapper = launcher(name);
        ensure!(
            current == (if active { &wrapper } else { &original }).as_str(),
            "{} changed. No switches applied.",
            path.display()
        );
        changes.push(Edit {
            path,
            before: Some(current),
            after: if active { original } else { wrapper },
        });
    }
    Ok(changes)
}

pub fn change(options: &Change, on: bool) -> Result<Report> {
    change_inner(options, on, false)
}

fn change_inner(options: &Change, on: bool, setup: bool) -> Result<Report> {
    ensure!(on || !options.link, "Use on to link integrations");
    let parts = if options.parts.is_empty() {
        &["all".to_owned()][..]
    } else {
        &options.parts
    };
    let (enable, disable) = if on {
        (parts, &[][..])
    } else {
        (&[][..], parts)
    };
    update(enable, disable, options.link, setup, true)
}

pub(crate) fn configure(enable: &[String], disable: &[String], apply: bool) -> Result<Report> {
    update(enable, disable, false, false, apply)
}

fn expand(names: &[String]) -> Result<BTreeSet<&'static str>> {
    let mut parts = BTreeSet::new();
    for name in names {
        parts.extend(members(name)?);
    }
    Ok(parts)
}

fn update(
    enable: &[String],
    disable: &[String],
    link: bool,
    setup: bool,
    apply: bool,
) -> Result<Report> {
    let mut selected = expand(enable)?;
    let disabled = expand(disable)?;
    ensure!(
        !selected.is_empty() || !disabled.is_empty(),
        "Specify at least one switch"
    );
    if let Some(part) = selected.intersection(&disabled).next() {
        bail!("Cannot both enable and disable {part}")
    }
    let root = storage::base_dir()?;
    let _lock = if apply {
        storage::create(&root)?;
        let lock = fs::File::create(root.join("workflow.lock"))?;
        lock.lock()?;
        Some(lock)
    } else {
        None
    };
    let old = State::load()?;
    let mut next = old.clone();
    next.fresh = false;
    next.linked |= link;
    if !selected.is_empty() && old.all_off() {
        let channels = ["codex", "claude", "rtk", "brief-log"];
        if selected.iter().all(|p| channels.contains(p)) {
            if selected.contains("codex") || selected.contains("claude") {
                selected.extend(PARTS.iter().copied().filter(|p| !channels.contains(p)));
            }
            if selected.contains("rtk") {
                selected.insert("status");
            }
            if selected.contains("brief-log") {
                selected.insert("logs");
            }
        } else if old.linked && !setup && selected.iter().all(|p| !channels.contains(p)) {
            for agent in ["codex", "claude"] {
                next.disabled.remove(agent);
            }
            for (task, shortcut) in [("status", "rtk"), ("logs", "brief-log")] {
                if selected.contains(task) {
                    next.disabled.remove(shortcut);
                }
            }
        }
    }
    if setup {
        for agent in ["codex", "claude"] {
            if !selected.contains(agent) {
                next.disabled.insert(agent.into());
            }
        }
    }
    for &part in &selected {
        next.disabled.remove(part);
    }
    next.disabled
        .extend(disabled.into_iter().map(str::to_owned));
    let mut changes = Vec::new();
    for agent in ["codex", "claude"] {
        if selected.contains(agent)
            && let Some(edit) =
                hooks::install(agent, false).with_context(|| format!("Installing {agent} hook"))?
        {
            changes.push(edit);
        }
    }
    if !apply {
        let mut preview = String::from("Preview · global workflow switches");
        for &part in PARTS {
            if old.enabled(part) != next.enabled(part) {
                let value = if next.enabled(part) { "on" } else { "off" };
                preview.push_str(&format!("\n{part} -> {value}"));
            }
        }
        for edit in changes {
            preview.push_str(&format!("\nInstall hook in {}", edit.path.display()));
        }
        if next.linked {
            for agent in ["codex", "claude"] {
                if old.guidance(agent, false) != next.guidance(agent, false) {
                    preview.push_str(&format!("\nUpdate {agent} guidance"));
                }
            }
            for name in ["rtk", "brief-log"] {
                if old.shortcut(name) != next.shortcut(name) {
                    let action = if next.shortcut(name) {
                        "Activate"
                    } else {
                        "Restore"
                    };
                    preview.push_str(&format!("\n{action} {name} launcher"));
                }
            }
        }
        if next.all_off() && (old.fresh || !old.all_off()) {
            preview.push_str("\nYe will be off for agent commands");
        }
        if !preview.contains('\n') {
            preview.push_str("\nNo changes");
        }
        return Ok(Report::ok(preview));
    }
    if next.linked {
        changes.extend(edits(&old, &next)?);
    }
    apply_edits(&changes, || {
        storage::put_json(&root.join("workflow.json"), &next, true)
    })?;
    Ok(next.report())
}

fn apply_edits(changes: &[Edit], finish: impl FnOnce() -> Result<()>) -> Result<()> {
    let mut applied = 0;
    let result = (|| -> Result<()> {
        for edit in changes {
            if let Some(before) = &edit.before {
                ensure!(
                    !fs::symlink_metadata(&edit.path)?.is_symlink()
                        && fs::read_to_string(&edit.path)? == *before,
                    "{} changed during update",
                    edit.path.display()
                );
                replace(&edit.path, edit.after.as_bytes())?;
            } else {
                let dir = edit.path.parent().context("Missing parent")?;
                fs::create_dir_all(dir)?;
                let mut temp = tempfile::NamedTempFile::new_in(dir)?;
                temp.write_all(edit.after.as_bytes())?;
                temp.persist_noclobber(&edit.path)?;
            }
            applied += 1;
        }
        finish()
    })();
    if let Err(error) = result {
        for edit in changes[..applied].iter().rev() {
            if let Some(before) = &edit.before {
                replace(&edit.path, before.as_bytes())
            } else {
                fs::remove_file(&edit.path).map_err(Into::into)
            }
            .with_context(|| format!("rollback failed for {}", edit.path.display()))?;
        }
        bail!(error)
    }
    Ok(())
}

pub(crate) fn missing_ye(path: &Path) -> Result<bool> {
    Ok(path.is_absolute()
        && path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("ye.exe"))
        && !path.try_exists()?)
}

pub(crate) fn repair(plan: bool) -> Result<Vec<String>> {
    let _lock = if plan {
        None
    } else {
        let root = storage::base_dir()?;
        storage::create(&root)?;
        let lock = fs::File::create(root.join("workflow.lock"))?;
        lock.lock()?;
        Some(lock)
    };
    let state = State::load()?;
    let mut edits = Vec::new();
    let mut notes = Vec::new();
    for (name, client) in ["codex", "claude"]
        .into_iter()
        .zip(crate::mcp::install::CLIENTS)
    {
        if state.enabled(name)
            && let Some(edit) = hooks::repair(name)?
        {
            notes.push(format!("{name} hook · {}", edit.path.display()));
            edits.push(edit);
        }
        if let Some(edit) = crate::mcp::install::repair(client)? {
            notes.push(format!("{name} MCP · {}", edit.path.display()));
            edits.push(edit);
        }
    }
    let _installation = crate::updates::manage::prepare_repair(plan, &mut edits, &mut notes)?;
    let mut path = false;
    if plan {
        path = crate::updates::manage::repair_path(true)?;
    } else {
        apply_edits(&edits, || {
            path = crate::updates::manage::repair_path(false)?;
            Ok(())
        })?;
    }
    if path {
        notes.push("Managed user PATH · put this Ye first for new terminals".into());
    }
    if notes.is_empty() {
        notes.push("No automatic repairs available".into());
    } else if plan {
        notes.insert(0, "Repair preview · no changes written".into());
    } else {
        notes.insert(
            0,
            "Repaired Ye settings · restart connected agents and review pending hooks".into(),
        );
    }
    Ok(notes)
}

pub(crate) fn pin_hooks(apply: bool) -> Result<Report> {
    let mut edits = Vec::new();
    let mut result = Vec::new();
    for agent in ["codex", "claude"] {
        if let Some(edit) = hooks::install(agent, true)? {
            result.push(format!("{agent} · {}", hooks::program(false)?));
            edits.push(edit);
        }
    }
    if edits.is_empty() {
        return Ok(Report::ok("No relative Ye hooks found"));
    }
    if apply {
        apply_edits(&edits, || Ok(()))?;
        if result.iter().any(|s| s.starts_with("codex")) {
            result.push("Review the changed command in Codex /hooks".into());
        }
    } else {
        result.push("Preview only · use --apply to pin these hooks".into());
    }
    Ok(Report::ok(result.join("\n")))
}

#[derive(Clone, Copy, Debug, clap::ValueEnum, PartialEq, Eq)]
pub enum Preset {
    Standalone,
    Codex,
    Claude,
    Both,
}

impl Preset {
    pub(crate) const ALL: [Self; 4] = [Self::Standalone, Self::Codex, Self::Claude, Self::Both];

    pub(crate) fn agents(self) -> [bool; 2] {
        [
            matches!(self, Self::Codex | Self::Both),
            matches!(self, Self::Claude | Self::Both),
        ]
    }
}

pub(crate) fn preset(value: Option<Preset>) -> Result<Report> {
    match value {
        None => Ok(Report::ok(
            "Choose ye setup standalone, codex, claude or both. Run ye setup in a terminal for the menu.",
        )),
        Some(value) => Ok(setup(&value.agents())?.report()),
    }
}

pub(crate) fn detach(managed_directory: Option<&Path>) -> Result<Report> {
    let exe = match managed_directory {
        Some(dir) => crate::updates::managed_executable(dir)?,
        None => env::current_exe()?,
    };
    disconnect(exe)
}

pub(crate) fn disconnect(exe: PathBuf) -> Result<Report> {
    let root = storage::base_dir()?;
    storage::create(&root)?;
    let lock = fs::File::create(root.join("workflow.lock"))?;
    lock.lock()?;
    let mut changes = Vec::new();
    for client in crate::mcp::install::CLIENTS {
        if let Some(edit) = crate::mcp::install::removal(client, &exe)? {
            changes.push(edit);
        }
    }
    for agent in ["codex", "claude"] {
        hooks::remove(agent, &exe, &mut changes)?;
    }
    let old = State::load()?;
    let cargo_copy = env::var_os("USERPROFILE").is_some_and(|home| {
        fs::canonicalize(PathBuf::from(home).join(".cargo/bin/ye.exe"))
            .is_ok_and(|path| fs::canonicalize(&exe).is_ok_and(|exe| exe == path))
    });
    let reset = old.linked && cargo_copy;
    let next = State {
        fresh: false,
        ..State::default()
    };
    if reset {
        changes.extend(edits(&old, &next)?);
    }
    apply_edits(&changes, || {
        if reset {
            storage::put_json(&root.join("workflow.json"), &next, true)?;
        }
        Ok(())
    })?;
    Ok(Report::ok(format!(
        "Disconnected this copy · {} files updated. Restart connected agents.",
        changes.len()
    )))
}

pub(crate) fn setup(agents: &[bool; 2]) -> Result<State> {
    if !agents.contains(&true) {
        return toggle("all", false);
    }
    let mut parts: Vec<_> = PARTS
        .iter()
        .copied()
        .filter(|p| !matches!(*p, "codex" | "claude" | "rtk" | "brief-log"))
        .map(str::to_owned)
        .collect();
    for (name, enabled) in ["codex", "claude"].into_iter().zip(agents) {
        if *enabled {
            parts.push(name.to_owned());
        }
    }
    change_inner(&Change { parts, link: false }, true, true)?;
    State::load()
}

pub(crate) fn toggle(part: &str, on: bool) -> Result<State> {
    change(
        &Change {
            parts: vec![part.to_owned()],
            link: false,
        },
        on,
    )?;
    State::load()
}

pub fn show() -> Result<Report> {
    Ok(State::load()?.report())
}
