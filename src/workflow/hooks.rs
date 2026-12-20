use super::{Edit, State};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

fn config(agent: &str) -> Result<PathBuf> {
    let (var, file) = if agent == "codex" {
        ("CODEX_HOME", "hooks.json")
    } else {
        ("CLAUDE_CONFIG_DIR", "settings.json")
    };
    let dir = env::var_os(var)
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE")
                .or_else(|| env::var_os("HOME"))
                .map(|home| PathBuf::from(home).join(format!(".{agent}")))
        })
        .context("Missing agent home")?;
    ensure!(dir.is_absolute(), "Expected absolute {agent} home");
    Ok(dir.join(file))
}

fn load(agent: &str) -> Result<(PathBuf, Option<String>, Value)> {
    let path = config(agent)?;
    let raw = match fs::read_to_string(&path) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let doc = serde_json::from_str(
        raw.as_deref()
            .unwrap_or("{}")
            .trim_start_matches('\u{feff}'),
    )
    .with_context(|| path.display().to_string())?;
    Ok((path, raw, doc))
}

pub(crate) fn program(powershell: bool) -> Result<String> {
    format_program(&env::current_exe()?, powershell)
}

fn format_program(exe: &std::path::Path, powershell: bool) -> Result<String> {
    ensure!(exe.is_absolute(), "expected an absolute Ye executable");
    let path = exe.to_str().context("invalid Ye executable path")?;
    #[cfg(windows)]
    let path = path
        .strip_prefix(r"\\?\")
        .unwrap_or(path)
        .replace('\\', "/");
    ensure!(!path.chars().any(char::is_control), "invalid hook path");
    if path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/:._-".contains(&b))
    {
        return Ok(path.to_owned());
    }
    if powershell {
        ensure!(
            !path.contains(['‘', '’', '“', '”']),
            "unsupported PowerShell path"
        );
        return Ok(format!("& '{}'", path.replace('\'', "''")));
    }
    #[cfg(windows)]
    {
        ensure!(
            !path.contains(['%', '!', '"', '$', '\x60']),
            "unsupported hook path"
        );
        Ok(format!("\"{path}\""))
    }
    #[cfg(not(windows))]
    Ok(shell_words::quote(path).into_owned())
}

fn command(agent: &str) -> Result<String> {
    Ok(format!("{} agent-hook {agent}", program(false)?))
}

fn locate(groups: &[Value], cmd: &str) -> Option<(usize, usize)> {
    groups.iter().enumerate().find_map(|(i, g)| {
        g["hooks"]
            .as_array()?
            .iter()
            .position(|h| h["command"] == cmd)
            .map(|j| (i, j))
    })
}

fn managed(agent: &str, cmd: String) -> Value {
    let matcher = if agent == "codex" {
        "^Bash$"
    } else {
        "^(Bash|PowerShell)$"
    };
    json!({"matcher":matcher,"hooks":[{"type":"command","command":cmd,"timeout":5}]})
}

pub(super) fn remove(agent: &str, exe: &std::path::Path, changes: &mut Vec<Edit>) -> Result<()> {
    let (path, before, mut doc) = load(agent)?;
    let Some(groups) = doc["hooks"]["PreToolUse"].as_array_mut() else {
        return Ok(());
    };
    let cmd = format!("{} agent-hook {agent}", format_program(exe, false)?);
    let expected = managed(agent, cmd.clone());
    let mut keys = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        if *group == expected {
            keys.push(format!("{}:pre_tool_use:{i}:0", path.display()));
        } else {
            ensure!(
                locate(std::slice::from_ref(group), &cmd).is_none(),
                "Custom {agent} hook references this copy. Review {} before removing Ye",
                path.display()
            );
        }
    }
    if keys.is_empty() {
        return Ok(());
    }
    groups.retain(|group| *group != expected);
    if agent == "codex" {
        let config = path.with_file_name("config.toml");
        if config.try_exists()? {
            let existing = changes.iter_mut().find(|edit| edit.path == config);
            let raw = fs::read_to_string(&config)?;
            let source = existing
                .as_ref()
                .map_or(raw.as_str(), |edit| edit.after.as_str());
            let mut settings = source
                .trim_start_matches('\u{feff}')
                .parse::<toml_edit::DocumentMut>()?;
            let hash = hook_hash(&expected, 0)?;
            let mut changed = false;
            if let Some(state) = settings
                .get_mut("hooks")
                .and_then(|h| h.get_mut("state"))
                .and_then(toml_edit::Item::as_table_like_mut)
            {
                for key in keys {
                    if let Some(entry) = state
                        .get_mut(&key)
                        .and_then(toml_edit::Item::as_table_like_mut)
                        && entry.get("trusted_hash").and_then(toml_edit::Item::as_str)
                            == Some(&hash)
                    {
                        entry.remove("trusted_hash");
                        if entry.is_empty() {
                            state.remove(&key);
                        }
                        changed = true;
                    }
                }
            }
            if changed {
                let after = settings.to_string();
                if let Some(edit) = existing {
                    edit.after = after;
                } else {
                    changes.push(Edit {
                        path: config,
                        before: Some(raw),
                        after,
                    });
                }
            }
        }
    }
    changes.push(Edit {
        path,
        before,
        after: serde_json::to_string_pretty(&doc)? + "\n",
    });
    Ok(())
}

pub(crate) fn diagnose(agent: &str, enabled: bool) -> Result<(Vec<String>, bool)> {
    let (_, _, doc) = load(agent)?;
    let mut notes = Vec::new();
    let current = command(agent)?;
    let suffix = format!(" agent-hook {agent}");
    let mut count = 0;
    let mut problem = false;
    if let Some(groups) = doc.get("hooks").and_then(|h| h.get("PreToolUse")) {
        for group in groups.as_array().context("Expected PreToolUse array")? {
            for hook in group["hooks"].as_array().context("Expected hooks array")? {
                let Some(cmd) = hook["command"].as_str() else {
                    continue;
                };
                let Some(prefix) = cmd.strip_suffix(&suffix) else {
                    continue;
                };
                if group != &managed(agent, cmd.to_owned()) && cmd != current {
                    continue;
                }
                count += 1;
                let target = std::path::Path::new(prefix.trim_matches(['"', '\'']));
                if cmd != current && target.is_absolute() {
                    let issue = if target.is_file() {
                        "other installation"
                    } else {
                        problem = true;
                        "broken hook"
                    };
                    notes.push(format!("{agent} {issue} · {}", target.display()));
                } else if cmd != current {
                    notes.push(format!(
                        "{agent} relative hook · check ye settings pin-hooks"
                    ));
                }
            }
        }
    }
    if count > 1 {
        problem = true;
        notes.push(format!("{agent} duplicate hooks · {count} registrations"));
    }
    if enabled {
        let status = status(agent)?;
        problem |= disconnected(&status);
        notes.push(format!("{agent} hook · {status}"));
    }
    Ok((notes, problem))
}

pub(super) fn repair(agent: &str) -> Result<Option<Edit>> {
    let (path, before, mut doc) = load(agent)?;
    if doc["disableAllHooks"] == true {
        return Ok(None);
    }
    let Some(groups) = doc
        .get_mut("hooks")
        .and_then(|h| h.get_mut("PreToolUse"))
        .and_then(Value::as_array_mut)
    else {
        return install(agent, false);
    };
    let cmd = command(agent)?;
    let suffix = format!(" agent-hook {agent}");
    let mut owned = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        for hook in group["hooks"].as_array().context("Expected hooks array")? {
            let Some(existing) = hook["command"].as_str() else {
                continue;
            };
            let Some(program) = existing.strip_suffix(&suffix) else {
                continue;
            };
            let target = std::path::Path::new(program.trim_matches(['"', '\'']));
            if *group != managed(agent, existing.into())
                || (existing != cmd && program != "ye" && !super::missing_ye(target)?)
            {
                return Ok(None);
            }
            owned.push(index);
        }
    }
    let Some((&first, duplicates)) = owned.split_first() else {
        return install(agent, false);
    };
    let new = managed(agent, cmd);
    if duplicates.is_empty() && groups[first] == new {
        return Ok(None);
    }
    groups[first] = new;
    for &i in duplicates.iter().rev() {
        groups.remove(i);
    }
    Ok(Some(Edit {
        path,
        before,
        after: serde_json::to_string_pretty(&doc)? + "\n",
    }))
}

pub(super) fn install(agent: &str, upgrade_only: bool) -> Result<Option<Edit>> {
    let (path, before, mut doc) = load(agent)?;
    let mut field = &mut doc;
    for (key, default) in [("hooks", json!({})), ("PreToolUse", json!([]))] {
        field = field
            .as_object_mut()
            .context("Expected agent settings object")?
            .entry(key)
            .or_insert(default);
    }
    let groups = field.as_array_mut().context("Expected PreToolUse array")?;
    let cmd = command(agent)?;
    let suffix = format!(" agent-hook {agent}");
    for group in groups.iter() {
        let Some(existing) = group["hooks"][0]["command"].as_str() else {
            continue;
        };
        if existing != cmd
            && let Some(program) = existing.strip_suffix(&suffix)
            && std::path::Path::new(program.trim_matches(['"', '\''])).is_absolute()
            && *group == managed(agent, existing.into())
        {
            anyhow::bail!(
                "Another Ye copy owns the {agent} hook. Run detach from {program} before setup here. If that copy is gone, review {}",
                path.display()
            );
        }
    }
    if locate(groups, &cmd).is_some() {
        return Ok(None);
    }
    let group = |cmd: String| managed(agent, cmd);
    let new = group(cmd);
    let unpinned = format!("ye agent-hook {agent}");
    let legacy = env::var("USERPROFILE").ok().map(|home| {
        group(format!(
            "node \"{}/.local/bin/ye-route.cjs\" {agent}",
            home.replace('\\', "/")
        ))
    });
    if let Some((i, j)) = locate(groups, &unpinned) {
        ensure!(
            groups[i] == group(unpinned),
            "custom Ye hook needs manual review"
        );
        groups[i]["hooks"][j]["command"] = new["hooks"][0]["command"].clone();
    } else if let Some(old) = groups.iter_mut().find(|g| Some(&**g) == legacy.as_ref()) {
        *old = new;
    } else if upgrade_only {
        return Ok(None);
    } else {
        groups.push(new);
    }
    let after = serde_json::to_string_pretty(&doc)? + "\n";
    Ok(Some(Edit {
        path,
        before,
        after,
    }))
}

pub(crate) fn disconnected(status: &str) -> bool {
    status.starts_with("disconnected") || status.starts_with("disabled in ")
}

pub(crate) fn status(agent: &str) -> Result<String> {
    let (path, _, doc) = load(agent)?;
    let Some((i, j)) = locate(
        doc["hooks"]["PreToolUse"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
        &command(agent)?,
    ) else {
        return Ok(format!("disconnected · run ye on {agent} to reconnect"));
    };
    if doc["disableAllHooks"] == true {
        return Ok("disabled in agent settings".into());
    }
    if agent == "claude" {
        return Ok("installed".into());
    }
    let cfg = fs::read_to_string(path.with_file_name("config.toml")).unwrap_or_default();
    let config = cfg.parse::<toml::Table>()?;
    let key = format!("{}:pre_tool_use:{i}:{j}", path.display());
    let record = config
        .get("hooks")
        .and_then(|h| h.get("state"))
        .and_then(|s| s.get(&key));
    if record
        .and_then(|r| r.get("enabled"))
        .and_then(toml::Value::as_bool)
        == Some(false)
    {
        return Ok("disabled in Codex /hooks".into());
    }
    let group = &doc["hooks"]["PreToolUse"][i];
    let hash = hook_hash(group, j)?;
    if record
        .and_then(|r| r.get("trusted_hash"))
        .and_then(toml::Value::as_str)
        == Some(hash.as_str())
    {
        return Ok("trusted".into());
    }
    Ok("approval pending, run codex and open /hooks to review Ye".into())
}

fn hook_hash(group: &Value, j: usize) -> Result<String> {
    let mut handler = group["hooks"][j].clone();
    handler
        .as_object_mut()
        .context("Invalid command hook")?
        .entry("async")
        .or_insert(json!(false));
    let mut identity =
        json!({"event_name":"pre_tool_use","matcher":group["matcher"],"hooks":[handler]});
    identity.sort_all_objects();
    let hash = format!(
        "sha256:{}",
        Sha256::digest(serde_json::to_vec(&identity)?)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );

    Ok(hash)
}

pub(crate) fn approve_codex() -> Result<()> {
    let (path, original, doc) = load("codex")?;
    let groups = doc["hooks"]["PreToolUse"]
        .as_array()
        .context("Missing Codex hooks")?;
    let cmd = command("codex")?;
    let (i, j) = locate(groups, &cmd).context("Ye hook missing")?;
    let group = &groups[i];
    ensure!(
        *group
            == json!({"matcher":"^Bash$","hooks":[{"type":"command","command":cmd,"timeout":5}]}),
        "Hook changed. Review in Codex /hooks"
    );
    let key = format!("{}:pre_tool_use:{i}:{j}", path.display());
    let config = path.with_file_name("config.toml");
    let before = match fs::read_to_string(&config) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let mut settings = before
        .as_deref()
        .unwrap_or_default()
        .parse::<toml_edit::DocumentMut>()?;
    let mut table = settings.as_table_mut();
    for field in ["hooks", "state", key.as_str()] {
        table = table
            .entry(field)
            .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_mut()
            .context("Review settings in Codex /hooks")?;
    }
    ensure!(
        table.get("enabled").and_then(toml_edit::Item::as_bool) != Some(false),
        "Hook disabled in Codex"
    );
    table.insert("trusted_hash", toml_edit::value(hook_hash(group, j)?));
    ensure!(
        Some(fs::read_to_string(&path)?) == original,
        "Hook changed. Refresh with F5"
    );
    let contents = settings.to_string();
    if let Some(before) = before {
        ensure!(
            !fs::symlink_metadata(&config)?.is_symlink() && fs::read_to_string(&config)? == before,
            "Config changed. Refresh with F5"
        );
        super::replace(&config, contents.as_bytes())?;
    } else {
        use std::io::Write;
        let mut file =
            tempfile::NamedTempFile::new_in(config.parent().context("Missing Codex home")?)?;
        file.write_all(contents.as_bytes())?;
        file.persist_noclobber(&config)?;
    }
    Ok(())
}

pub(crate) fn run(agent: &str) -> Option<()> {
    #[derive(serde::Deserialize)]
    struct Event {
        tool_name: String,
        tool_input: Value,
    }

    if !matches!(agent, "codex" | "claude") {
        return None;
    }
    use std::io::Read;
    let mut data = Vec::with_capacity(1024);
    std::io::stdin().lock().read_to_end(&mut data).ok()?;
    let event: Event = serde_json::from_slice(&data).ok()?;
    let powershell = match event.tool_name.as_str() {
        "PowerShell" => true,
        "Bash" => cfg!(windows) && agent == "codex",
        _ => return None,
    };
    let mut input = event.tool_input;
    let cmd = input["command"].as_str()?;
    if cmd.trim_start().starts_with("ye ") {
        return None;
    }
    let state = State::load().ok()?;
    if !state.enabled(agent) {
        return None;
    }
    input["command"] = Value::String(super::rewrite::rewrite(
        cmd,
        &state,
        &program(powershell).ok()?,
    )?);
    let decision = if agent == "codex" {
        r#","permissionDecision":"allow""#
    } else {
        ""
    };
    println!(
        r#"{{"hookSpecificOutput":{{"hookEventName":"PreToolUse","updatedInput":{input}{decision}}}}}"#
    );
    Some(())
}
