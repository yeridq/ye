use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn cli(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ye"));
    c.current_dir(dir)
        .env("USERPROFILE", dir)
        .env("YE_HOME", dir.join("state"))
        .env("CODEX_HOME", dir.join("cx"))
        .env("CLAUDE_CONFIG_DIR", dir.join("cl"))
        .args(args);
    c
}
fn run(dir: &Path, args: &[&str]) -> String {
    let r = cli(dir, args).output().unwrap();
    assert!(r.status.success(), "{r:?}");
    String::from_utf8(r.stdout).unwrap()
}

fn pinned(text: &str, powershell: bool) -> String {
    let file = env!("CARGO_BIN_EXE_ye").replace('\\', "/");
    let exe = if file.contains(' ') && powershell {
        format!("& '{file}'")
    } else if file.contains(' ') && cfg!(windows) {
        format!("\"{file}\"")
    } else {
        shell_words::quote(&file).into_owned()
    };
    text.replace("ye ", &format!("{exe} "))
}
fn hook(dir: &Path, agent: &str, cmd: &str) -> Value {
    let mut p = cli(dir, &["agent-hook", agent])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        p.stdin.take().unwrap(),
        "{}",
        json!({"tool_name":"Bash","tool_input":{"command":cmd,"timeout":17}})
    )
    .unwrap();
    let r = p.wait_with_output().unwrap();
    assert!(r.status.success());
    if r.stdout.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&r.stdout).unwrap()["hookSpecificOutput"].clone()
    }
}
#[test]
fn install_preserves_settings_and_checks_trust() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let cl = d.join("cl/settings.json");
    fs::create_dir(d.join("cl")).unwrap();
    let other = json!({"matcher":"Agent","hooks":[{"type":"command","command":"custom"}]});
    fs::write(
        &cl,
        json!({"theme":"dark","hooks":{"PreToolUse":[other]}}).to_string(),
    )
    .unwrap();
    assert!(run(d, &["on"]).contains("approval pending"));
    let data = fs::read(&cl).unwrap();
    let doc: Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(doc["theme"], "dark");
    assert_eq!(doc["hooks"]["PreToolUse"][0], other);
    assert_eq!(
        doc["hooks"]["PreToolUse"][1]["hooks"][0]["command"],
        pinned("ye agent-hook claude", false)
    );
    run(d, &["on"]);
    assert_eq!(data, fs::read(&cl).unwrap());
    let path = d.join("cx").join("hooks.json");
    let doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(doc["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    let command = pinned("ye agent-hook codex", false);
    assert_eq!(
        doc["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        command
    );
    let canonical = json!({"event_name":"pre_tool_use","hooks":[{"async":false,"command":command,"timeout":5,"type":"command"}],"matcher":"^Bash$"});
    let hash = Sha256::digest(serde_json::to_vec(&canonical).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    for (hash, expected) in [
        ("old", "approval pending"),
        (hash.as_str(), "codex hook  trusted"),
    ] {
        fs::write(
            d.join("cx/config.toml"),
            format!(
                "[hooks.state.'{}:pre_tool_use:0:0']\ntrusted_hash='sha256:{hash}'",
                path.display()
            ),
        )
        .unwrap();
        let status = run(d, &["switches"]);
        assert!(status.contains(expected), "{status}");
    }
}

#[test]
fn upgrades_only_recognized_relative_hooks_and_requires_review() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("cx")).unwrap();
    let path = d.join("cx/hooks.json");
    let legacy = json!({"matcher":"^Bash$","hooks":[{"type":"command","command":"ye agent-hook codex","timeout":5}]});
    fs::write(&path, json!({"hooks":{"PreToolUse":[legacy]}}).to_string()).unwrap();
    let config = format!(
        "[hooks.state.'{}:pre_tool_use:0:0']\ntrusted_hash='sha256:41cbb4bb8fa8a49f3b5a5f4297846bf76856e165bd3579052f445f2155a5d983'",
        path.display()
    );
    fs::write(d.join("cx/config.toml"), &config).unwrap();
    let earlier = fs::read(&path).unwrap();
    assert!(run(d, &["settings", "pin-hooks"]).contains("Preview only"));
    assert_eq!(fs::read(&path).unwrap(), earlier);
    assert!(run(d, &["settings", "pin-hooks", "--apply"]).contains("/hooks"));
    assert!(!d.join("state/workflow.json").exists());
    assert!(!d.join("cl/settings.json").exists());
    assert!(run(d, &["settings", "pin-hooks", "--apply"]).contains("No relative"));
    assert!(run(d, &["on", "codex"]).contains("approval pending"));
    assert_eq!(
        fs::read_to_string(d.join("cx/config.toml")).unwrap(),
        config
    );
    let groups =
        &serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()["hooks"]["PreToolUse"];
    assert_eq!(groups.as_array().unwrap().len(), 1);
    assert_eq!(
        groups[0]["hooks"][0]["command"],
        pinned("ye agent-hook codex", false)
    );
    let value = hook(d, "codex", "rg 'ye marker' src | head -n 2");
    let exe = pinned("ye ", cfg!(windows));
    assert_eq!(
        value["updatedInput"]["command"],
        format!("{exe}--raw find 'ye marker' src | {exe}head -n 2")
    );
}
#[test]
fn respects_switches_and_preserves_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    run(d, &["on"]);
    run(d, &["off", "diff"]);
    for agent in ["codex", "claude"] {
        let out = hook(d, agent, "git status");
        assert_eq!(
            out["updatedInput"],
            json!({"command":pinned("ye status",cfg!(windows) && agent == "codex"),"timeout":17})
        );
        assert_eq!(
            out["permissionDecision"].as_str(),
            (agent == "codex").then_some("allow")
        );
        for cmd in [
            "git diff",
            "git status | more",
            "cat foo && echo bad",
            "rg --files --unsupported",
            "ye status",
            "git diff --stat",
        ] {
            assert!(hook(d, agent, cmd).is_null());
        }
    }
    run(d, &["off", "codex"]);
    assert!(hook(d, "codex", "git status").is_null());
    assert_eq!(
        hook(d, "claude", "rg name src")["updatedInput"]["command"],
        pinned("ye find name src", false)
    );
    run(d, &["off"]);
    assert!(hook(d, "claude", "cat file").is_null());
    run(d, &["on", "codex"]);
    assert_eq!(
        hook(d, "codex", "git diff --cached")["updatedInput"]["command"],
        pinned("ye diff --staged", cfg!(windows))
    );
    assert!(hook(d, "claude", "git status").is_null());
}
#[test]
fn invalid_settings_leave_other_agent_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("cl")).unwrap();
    fs::write(d.join("cl/settings.json"), "{").unwrap();
    assert!(!cli(d, &["on"]).output().unwrap().status.success());
    assert!(!d.join("cx").join("hooks.json").exists());
    assert_eq!(fs::read_to_string(d.join("cl/settings.json")).unwrap(), "{");
    run(d, &["on", "codex"]);
    assert!(d.join("cx").join("hooks.json").exists());
}

#[test]
fn presets_diagnose_and_detach_only_this_installation() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    run(d, &["setup", "standalone"]);
    assert!(!d.join("cx/hooks.json").exists());
    run(d, &["setup", "codex"]);
    assert!(!d.join("cl/settings.json").exists());
    assert!(run(d, &["doctor"]).contains("approval pending"));
    run(d, &["setup", "claude"]);
    assert!(hook(d, "codex", "git status").is_null());
    assert!(!hook(d, "claude", "git status").is_null());
    run(d, &["setup", "both"]);
    run(d, &["mcp", "install"]);
    let path = d.join("cx/hooks.json");
    let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut stale = doc["hooks"]["PreToolUse"][0].clone();
    stale["hooks"][0]["command"] =
        json!(format!("{}/missing/ye.exe agent-hook codex", d.display()));
    doc["hooks"]["PreToolUse"]
        .as_array_mut()
        .unwrap()
        .push(stale.clone());
    doc["theme"] = json!("dark");
    fs::write(&path, doc.to_string()).unwrap();
    let result = cli(d, &["doctor"]).output().unwrap();
    assert_eq!(result.status.code(), Some(1));
    let report = String::from_utf8(result.stdout).unwrap();
    assert!(
        report.contains("broken hook") && report.contains("duplicate hooks"),
        "{report}"
    );
    run(d, &["off"]);
    run(d, &["detach"]);
    let cleaned: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(cleaned["theme"], "dark");
    assert_eq!(cleaned["hooks"]["PreToolUse"], json!([stale]));
    for file in ["cx/config.toml", "cl/settings.json", "cl/.claude.json"] {
        assert!(
            !fs::read_to_string(d.join(file))
                .unwrap()
                .contains("agent-hook")
        );
    }
    assert!(!run(d, &["mcp", "status"]).contains("Installed"));
    assert!(run(d, &["detach"]).contains("0 files updated"));
}

#[test]
fn custom_hook_blocks_detach_without_partial_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    run(d, &["setup", "both"]);
    run(d, &["mcp", "install"]);
    let path = d.join("cl/settings.json");
    let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    doc["hooks"]["PreToolUse"][0]["hooks"][0]["timeout"] = json!(30);
    fs::write(&path, doc.to_string()).unwrap();
    let before = fs::read(d.join("cx/hooks.json")).unwrap();
    let result = cli(d, &["detach"]).output().unwrap();
    assert!(!result.status.success());
    assert_eq!(before, fs::read(d.join("cx/hooks.json")).unwrap());
    assert_eq!(doc.to_string(), fs::read_to_string(path).unwrap());
    assert!(run(d, &["mcp", "status"]).contains("Installed"));
}

#[test]
fn fresh_profile_is_off_until_setup() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    assert!(run(d, &["switches"]).starts_with("Ye off"));
    assert!(hook(d, "codex", "git status").is_null());
    assert!(hook(d, "claude", "git status").is_null());
    assert!(!d.join("state/workflow.json").exists());
    run(d, &["on", "read"]);
    assert!(!d.join("cx/hooks.json").exists());
    assert!(!d.join("cl/settings.json").exists());
}

#[test]
fn routes_compound_inspection_and_preserves_shell_boundaries() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    run(d, &["on", "codex"]);
    for (cmd, expected) in [
        (
            "Get-ChildItem -Name; rtk git status; rg -il 'skycrab' -g '*.json*' | Select-Object -First 40",
            "ye ls -1; ye status; ye --raw find -i -l -g '*.json*' 'skycrab' | ye head -n 40",
        ),
        (
            r#"rg -in "sky|gold" src -g '*.js' 2>$null; rg -n '17:[0-5]\d|17m' a b"#,
            r#"ye find -i -g '*.js' "sky|gold" src 2>$null; ye find '17:[0-5]\d|17m' a b"#,
        ),
        (
            "$m=Get-Content src/map.js; $m[165..171]; $m[1725..1746]",
            "ye slice src/map.js 166-172 1726-1747",
        ),
        (
            "Get-ChildItem 'Merged Replays' recordings -Name | Select-Object -Last 5",
            "ye --raw ls 'Merged Replays' recordings -1 | ye tail -n 5",
        ),
        ("Get-Content 'my file.txt'", "ye read 'my file.txt'"),
        ("brief-log build.log", "ye compact build.log"),
        ("git diff --stat", "ye git diff --stat"),
        (
            "Get-Content Cargo.toml -Tail 5",
            "ye Get-Content Cargo.toml -Tail 5",
        ),
        ("wc -l Cargo.toml", "ye wc -l Cargo.toml"),
        ("rg --files", "ye files"),
        ("rg x -g '!foo'", "ye find -g '!foo' x"),
        ("Get-FileHash -LiteralPath file.bin", "ye hash file.bin"),
        ("git log --oneline -n 3", "ye git log --oneline -n 3"),
    ] {
        assert_eq!(
            hook(d, "codex", cmd)["updatedInput"]["command"],
            pinned(expected, cfg!(windows)),
            "{cmd}"
        );
    }
    for cmd in [
        "rg -P x",
        "rg --files -e needle",
        "rg --regexp needle --files",
        "rg 'abc' | more",
        "cat foo; echo test",
        "rg x > output",
        "rg $(echo x)",
        "rg x; git diff --unsupported",
        "rg x | head -n 2 | tail -n 1",
        "$m=Get-Content a; $n[1..2]",
        "rg x -g '!'",
        "rg 'bad",
        "rg -n \"$name\" src",
    ] {
        assert!(hook(d, "codex", cmd).is_null(), "{cmd}");
    }
    run(d, &["off", "search"]);
    assert!(hook(d, "codex", "git status; rg -in foo src").is_null());
}
