use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
};

fn cli(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ye"));
    c.current_dir(dir)
        .env("USERPROFILE", dir)
        .env("HOME", dir)
        .env("YE_HOME", dir.join("state"))
        .env("CODEX_HOME", dir.join("codex"))
        .env("CLAUDE_CONFIG_DIR", dir.join("claude"))
        .env("CODEX_THREAD_ID", "test")
        .env_remove("YE_SESSION_HOME")
        .env_remove("YE_MENU_STATS")
        .env_remove("YE_NO_STORE");
    c
}

fn run(dir: &Path, args: &[&str]) -> String {
    let out = cli(dir).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?} {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn preview_and_conflicts_leave_no_files_and_mixed_changes_share_one_state() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let plan = run(
        d,
        &["settings", "set", "--on", "codex", "--off", "read,test"],
    );
    assert!(plan.contains("status -> on") && plan.contains("Install hook"));
    assert!(!plan.contains("read -> on"));
    for args in [
        &["settings", "set", "--apply"][..],
        &[
            "settings", "set", "--on", "files", "--off", "cat", "--apply",
        ],
        &["settings", "set", "--on", "codex,invalid", "--apply"],
    ] {
        assert!(!cli(d).args(args).output().unwrap().status.success());
    }
    assert_eq!(fs::read_dir(d).unwrap().count(), 0);
    run(
        d,
        &[
            "settings",
            "set",
            "--on",
            "codex",
            "--off",
            "read,test",
            "--apply",
        ],
    );
    assert!(d.join("codex/hooks.json").is_file());
    let out = run(
        d,
        &[
            "settings",
            "set",
            "--off",
            "git",
            "--on",
            "read,test",
            "--apply",
        ],
    );
    assert!(
        out.contains("Off  status diff claude rtk brief-log"),
        "{out}"
    );
    run(d, &["settings", "set", "--off", "all", "--apply"]);
    assert!(run(d, &["settings"]).starts_with("Ye off"));
    assert!(run(d, &["settings", "set", "--on", "search", "--apply"]).contains("On   search"));
}

#[test]
fn linked_preview_matches_restoration_and_respects_explicit_exclusions() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    run(d, &["off"]);
    let path = d.join("state/workflow.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["linked"] = json!(true);
    fs::write(&path, state.to_string()).unwrap();
    let original = "Use `rtk git status` for noisy worktrees and `brief-log <file>` for verbose logs on Windows.";
    let guidance = d.join(".codex/AGENTS.md");
    let launcher = d.join(".local/bin/brief-log.cmd");
    fs::create_dir_all(guidance.parent().unwrap()).unwrap();
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    fs::write(&guidance, original).unwrap();
    fs::write(&launcher, "original").unwrap();
    let plan = run(d, &["settings", "set", "--on", "logs", "--off", "claude"]);
    assert!(
        plan.contains("codex -> on") && plan.contains("Activate brief-log launcher"),
        "{plan}"
    );
    assert!(!plan.contains("claude -> on") && !plan.contains("Install hook"));
    assert_eq!(fs::read_to_string(&guidance).unwrap(), original);
    assert!(!d.join(".local/bin/brief-log.ye-original.cmd").exists());
    run(
        d,
        &[
            "settings", "set", "--on", "logs", "--off", "claude", "--apply",
        ],
    );
    assert!(
        fs::read_to_string(&guidance)
            .unwrap()
            .contains("ye compact")
    );
    assert!(!d.join("codex/hooks.json").exists());
    run(d, &["off"]);
    assert_eq!(fs::read_to_string(guidance).unwrap(), original);
    assert_eq!(fs::read_to_string(launcher).unwrap(), "original");
}

#[test]
fn measurements_and_stats_are_independent_and_advice_is_read_only() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let advice = run(d, &["settings", "advise"]);
    assert!(advice.contains("Personal estimates paused") && advice.contains("Try ye "));
    assert!(!advice.contains('%') && !advice.to_lowercase().contains("bench"));
    let plan = run(d, &["settings", "preference", "estimates", "on"]);
    assert!(plan.contains("Preview"));
    assert!(!d.join("state").exists());
    run(
        d,
        &[
            "settings",
            "preference",
            "workspace-estimates",
            "off",
            "--apply",
        ],
    );
    run(d, &["settings", "preference", "stats", "on", "--apply"]);
    let out = run(d, &["settings"]);
    assert!(
        out.contains("workspace-estimates off") && out.contains("stats on"),
        "{out}"
    );
    run(d, &["settings", "preference", "estimates", "on", "--apply"]);
    run(
        d,
        &[
            "settings",
            "preference",
            "workspace-estimates",
            "on",
            "--apply",
        ],
    );
    fs::write(d.join("sample.txt"), "some text\n".repeat(100)).unwrap();
    for _ in 0..2 {
        run(d, &["read", "sample.txt", "1"]);
    }
    let early = run(d, &["settings", "advise"]);
    assert!(early.contains("3+ runs") && !early.contains('%'), "{early}");
    run(d, &["read", "sample.txt", "1"]);
    let out = run(d, &["settings", "advise"]);
    assert!(
        out.contains("3 workspace commands") && out.contains("3 local runs"),
        "{out}"
    );
    assert!(out.contains("read · -") && !out.to_lowercase().contains("bench"));
    assert_eq!(out, run(d, &["settings", "advise"]));
    let private = run(d, &["--no-store", "settings", "advise"]);
    assert!(private.contains("skipped by no-store") && !private.contains('%'));
    assert!(!private.contains("3 local runs") && !private.to_lowercase().contains("bench"));
    run(d, &["settings", "preference", "stats", "off", "--apply"]);
    run(
        d,
        &["settings", "preference", "default-stats", "on", "--apply"],
    );
    assert!(run(d, &["settings"]).contains("workspace-estimates on · stats off"));
    fs::create_dir(d.join("other")).unwrap();
    assert!(run(d, &["-C", "other", "settings"]).contains("workspace-estimates on · stats on"));
    assert!(
        !cli(d)
            .args([
                "--no-store",
                "settings",
                "preference",
                "stats",
                "on",
                "--apply"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn skill_install_is_idempotent_and_preserves_customizations() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    for (agent, path) in [("codex", ".agents"), ("claude", "claude")] {
        let args = ["settings", "install", agent];
        assert!(run(d, &args).contains("Installed"));
        let skill = d.join(path).join("skills/ye-settings/SKILL.md");
        assert!(
            fs::read_to_string(&skill)
                .unwrap()
                .contains("name: ye-settings")
        );
        assert!(run(d, &args).contains("Already installed"));
        fs::write(&skill, "custom").unwrap();
        assert!(!cli(d).args(args).output().unwrap().status.success());
        assert_eq!(fs::read_to_string(skill).unwrap(), "custom");
    }
    assert!(!d.join("state").exists());
}

#[test]
fn mcp_install_detects_clients_preserves_settings_and_uninstalls_only_ye() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let cx = d.join("codex/config.toml");
    let cl = d.join("claude/.claude.json");
    fs::create_dir(d.join("codex")).unwrap();
    fs::create_dir(d.join("claude")).unwrap();
    fs::write(
        &cx,
        "model = 'keep'\n[mcp_servers.other]\ncommand = 'keep'\n",
    )
    .unwrap();
    let original = json!({"theme":"dark","mcpServers":{"other":{"url":"https://example.com"}}});
    fs::write(&cl, original.to_string()).unwrap();
    assert!(run(d, &["mcp", "status"]).contains("Codex · Ready"));
    let output = run(d, &["mcp", "install"]);
    assert!(
        output.contains("Codex · Installed") && output.contains("Claude Code · Installed"),
        "{output}"
    );
    let codex = fs::read_to_string(&cx).unwrap();
    let claude = fs::read_to_string(&cl).unwrap();
    let doc: toml::Value = toml::from_str(&codex).unwrap();
    let json: Value = serde_json::from_str(&claude).unwrap();
    let server = &json["mcpServers"]["ye"];
    assert_eq!(server["args"], json!(["mcp"]));
    assert_eq!(server["type"], "stdio");
    let executable = Path::new(server["command"].as_str().unwrap());
    assert_eq!(
        executable.canonicalize().unwrap(),
        Path::new(env!("CARGO_BIN_EXE_ye")).canonicalize().unwrap()
    );
    assert_eq!(
        doc["mcp_servers"]["ye"]["command"].as_str(),
        executable.to_str()
    );
    assert_eq!(doc["mcp_servers"]["ye"]["args"][0].as_str(), Some("mcp"));
    run(d, &["mcp", "install"]);
    assert_eq!(fs::read_to_string(&cx).unwrap(), codex);
    assert_eq!(fs::read_to_string(&cl).unwrap(), claude);
    run(d, &["mcp", "uninstall", "codex"]);
    let doc: toml::Value = toml::from_str(&fs::read_to_string(&cx).unwrap()).unwrap();
    assert!(doc["mcp_servers"].get("ye").is_none());
    assert_eq!(
        doc["mcp_servers"]["other"]["command"].as_str(),
        Some("keep")
    );
    assert_eq!(doc["model"].as_str(), Some("keep"));
    assert_eq!(fs::read_to_string(&cl).unwrap(), claude);
    run(d, &["mcp", "uninstall"]);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&cl).unwrap()).unwrap(),
        original
    );
    assert!(!d.join("state").exists());
}

#[test]
fn mcp_install_avoids_conflicts_and_handles_missing_clients() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let cx = d.join("codex/config.toml");
    let cl = d.join("claude/.claude.json");
    let out = cli(d)
        .env("PATH", "")
        .args(["mcp", "install"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!cx.exists() && !cl.exists());
    run(d, &["mcp", "install", "claude"]);
    assert!(cl.is_file() && !cx.exists());
    fs::create_dir(d.join("codex")).unwrap();
    for value in [
        "{".to_owned(),
        json!({"mcpServers":{"ye":{"command":"custom"}}}).to_string(),
    ] {
        fs::write(&cl, &value).unwrap();
        for op in ["install", "uninstall"] {
            assert!(!cli(d).args(["mcp", op]).output().unwrap().status.success());
            assert_eq!(fs::read_to_string(&cl).unwrap(), value);
            assert!(!cx.exists());
        }
    }
    let custom = "[mcp_servers.ye]\ncommand = 'custom'\nargs = ['mcp']\n";
    fs::write(&cx, custom).unwrap();
    assert!(
        !cli(d)
            .args(["mcp", "install", "codex"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(fs::read_to_string(cx).unwrap(), custom);
}

#[test]
fn mcp_stdio_lists_only_settings_tools_and_shares_state_with_cli() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let mut child = cli(d)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut send = |msg: Value| {
        writeln!(child.stdin.as_mut().unwrap(), "{msg}").unwrap();
        if msg.get("id").is_none() {
            return Value::Null;
        }
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], msg["id"], "{response}");
        response
    };
    let init = send(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
    );
    assert!(
        init["result"]["capabilities"]["tools"].is_object(),
        "{init}"
    );
    send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let list = send(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}));
    let mut names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["ye_preference", "ye_savings", "ye_settings", "ye_switches"]
    );
    let mut call = |id, name, arguments| {
        send(
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        )
    };
    let text = |r: Value| {
        r["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    assert!(text(call(3, "ye_settings", json!({}))).contains("Ye off"));
    let advice = text(call(4, "ye_savings", json!({})));
    assert!(advice.contains("General tips") && !advice.contains('%'));
    assert!(!advice.to_lowercase().contains("bench"));
    assert!(text(call(5, "ye_switches", json!({"enable":["git"]}))).contains("Preview"));
    let error = call(
        6,
        "ye_switches",
        json!({"enable":["git"],"disable":["status"],"apply":true}),
    );
    assert_eq!(error["result"]["isError"], true, "{error}");
    let invalid = call(
        7,
        "ye_switches",
        json!({"enable":["git"],"apply":true,"extra":true}),
    );
    assert!(
        invalid["error"].is_object() || invalid["result"]["isError"] == true,
        "{invalid}"
    );
    assert!(!d.join("state").exists());
    assert!(
        text(call(
            8,
            "ye_switches",
            json!({"enable":["git"],"apply":true})
        ))
        .contains("On   status diff")
    );
    assert!(
        text(call(
            9,
            "ye_preference",
            json!({"name":"stats","enabled":true,"apply":true})
        ))
        .contains("Saved")
    );
    run(d, &["off", "diff"]);
    let current = text(call(10, "ye_settings", json!({})));
    assert!(
        current.contains("Off  diff") && current.contains("stats on"),
        "{current}"
    );
    assert!(child.wait().unwrap().success());
}
