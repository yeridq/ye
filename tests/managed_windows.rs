#![cfg(windows)]

use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

fn cli(home: &Path, exe: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .current_dir(home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("LOCALAPPDATA", home.join("Local"))
        .env("YE_HOME", home.join("state"))
        .env("CODEX_HOME", home.join("cx"))
        .env("CLAUDE_CONFIG_DIR", home.join("cl"))
        .env("YE_NO_UPDATE_NOTICES", "1");
    command
}

fn run(home: &Path, exe: &Path, args: &[&str], code: i32) -> String {
    let out = cli(home, exe).args(args).output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn settings_share_the_managed_auto_update_preference() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let portable = Path::new(env!("CARGO_BIN_EXE_ye"));
    let exe = home.join("Local/ye/bin/ye.exe");
    let channel = exe.with_file_name("ye.updates.json");
    let preference = ["settings", "preference", "auto-update", "on", "--apply"];
    assert!(run(home, portable, &["settings"], 0).contains("auto-update unavailable"));
    run(home, portable, &["install"], 0);
    assert!(run(home, &exe, &["settings"], 0).contains("auto-update off"));
    assert!(run(home, &exe, &preference[..4], 0).contains("off -> on"));
    assert!(!channel.exists());
    let feed = "https://example.invalid/latest.json";
    run(home, &exe, &["update", "--auto", "on", "--feed", feed], 0);
    assert!(run(home, &exe, &["settings"], 0).contains("auto-update on"));
    let mut disable = preference;
    disable[3] = "off";
    assert!(run(home, &exe, &disable, 0).contains("on -> off"));
    assert!(run(home, &exe, &preference, 0).contains("off -> on"));
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(channel).unwrap()).unwrap();
    assert_eq!(saved["automatic"], true);
    assert_eq!(saved["feed"], feed);
}

#[test]
fn install_in_use_remove_reinstall_and_repair() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let portable = Path::new(env!("CARGO_BIN_EXE_ye"));
    let exe = home.join("Local/ye/bin/ye.exe");
    run(home, portable, &["install"], 0);
    run(home, &exe, &["setup", "both"], 0);
    run(home, &exe, &["mcp", "install"], 0);
    let hooks = home.join("cx/hooks.json");
    let saved = fs::read(&hooks).unwrap();
    let mut session = cli(home, &exe)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let busy = run(home, &exe, &["uninstall"], 2);
    drop(session.stdin.take());
    session.wait().unwrap();
    assert!(busy.contains("Close Ye"), "{busy}");
    assert_eq!(fs::read(&hooks).unwrap(), saved);
    assert!(run(home, &exe, &["mcp", "status"], 0).contains("Installed"));
    fs::write(&hooks, b"invalid fixture").unwrap();
    run(home, &exe, &["uninstall"], 2);
    assert!(exe.is_file());
    assert_eq!(fs::read(&hooks).unwrap(), b"invalid fixture");
    fs::write(&hooks, saved).unwrap();
    run(home, &exe, &["uninstall"], 0);
    assert!(!exe.exists());
    for p in [
        "cx/hooks.json",
        "cx/config.toml",
        "cl/settings.json",
        "cl/.claude.json",
    ] {
        assert!(!fs::read_to_string(home.join(p)).unwrap().contains("ye.exe"));
    }
    run(home, portable, &["install"], 0);
    let state = run(home, &exe, &["switches"], 0);
    assert!(
        state.contains("Configured, disconnected  codex claude"),
        "{state}"
    );
    assert!(run(home, &exe, &["doctor"], 1).contains("disconnected"));
    run(home, &exe, &["setup", "both"], 0);
    assert!(run(home, &exe, &["doctor"], 0).contains("Managed files verified"));
    let backup = exe.with_file_name("ye.previous.exe");
    fs::write(&backup, b"bad backup").unwrap();
    assert!(run(home, &exe, &["doctor"], 1).contains("ye.previous.exe"));
    run(home, &exe, &["remove"], 2);
    assert!(exe.exists());
    fs::remove_file(backup).unwrap();
    run(home, &exe, &["remove"], 0);
}

#[test]
fn doctor_previews_and_repairs_missing_and_stale_owned_connections() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let exe = Path::new(env!("CARGO_BIN_EXE_ye"));
    run(home, exe, &["setup", "both"], 0);
    run(home, exe, &["mcp", "install"], 0);
    let stale = home.join("missing/ye.exe");
    let codex = home.join("cx/hooks.json");
    fs::remove_file(&codex).unwrap();
    let claude = home.join("cl/settings.json");
    let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&claude).unwrap()).unwrap();
    let groups = doc["hooks"]["PreToolUse"].as_array_mut().unwrap();
    groups[0]["hooks"][0]["command"] =
        serde_json::json!(format!("{} agent-hook claude", stale.display()));
    groups.push(groups[0].clone());
    doc["theme"] = serde_json::json!("dark");
    let damaged = serde_json::to_vec(&doc).unwrap();
    fs::write(&claude, &damaged).unwrap();
    let server = home.join("cl/.claude.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&fs::read(&server).unwrap()).unwrap();
    config["mcpServers"]["ye"]["command"] = serde_json::json!(stale);
    fs::write(&server, serde_json::to_vec(&config).unwrap()).unwrap();
    let codex_config = home.join("cx/config.toml");
    let mut config = fs::read_to_string(&codex_config)
        .unwrap()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    config["mcp_servers"]["ye"]["command"] = toml_edit::value(stale.to_str().unwrap());
    fs::write(&codex_config, config.to_string()).unwrap();
    let preview = run(home, exe, &["doctor", "--fix", "--plan"], 1);
    assert!(
        preview.contains("Repair preview") && preview.contains("claude MCP"),
        "{preview}"
    );
    assert!(!codex.exists());
    assert_eq!(fs::read(&claude).unwrap(), damaged);
    let report = run(home, exe, &["doctor", "--fix"], 0);
    assert!(report.contains("Repaired Ye settings"), "{report}");
    assert!(codex.exists());
    assert_eq!(
        run(home, exe, &["mcp", "status"], 0)
            .matches("Installed")
            .count(),
        2
    );
    let fixed: serde_json::Value = serde_json::from_slice(&fs::read(&claude).unwrap()).unwrap();
    assert_eq!(fixed["theme"], "dark");
    assert_eq!(fixed["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    assert!(run(home, exe, &["doctor", "--fix"], 0).contains("No automatic repairs"));
}

#[test]
fn repair_clears_only_a_missing_verified_rollback_reference() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    run(home, Path::new(env!("CARGO_BIN_EXE_ye")), &["install"], 0);
    let exe = home.join("Local/ye/bin/ye.exe");
    let receipt = exe.with_file_name("ye.install.json");
    let mut record: serde_json::Value =
        serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    record["previous_sha256"] = serde_json::json!("a".repeat(64));
    let stale = serde_json::to_vec(&record).unwrap();
    fs::write(&receipt, &stale).unwrap();
    let preview = run(home, &exe, &["doctor", "--fix", "--plan"], 1);
    assert!(preview.contains("stale rollback record"), "{preview}");
    assert_eq!(fs::read(&receipt).unwrap(), stale);
    assert!(!home.join("state").exists());
    let previous = exe.with_file_name("ye.previous.exe");
    fs::write(&previous, b"unexpected backup").unwrap();
    run(home, &exe, &["doctor", "--fix"], 2);
    assert_eq!(fs::read(&previous).unwrap(), b"unexpected backup");
    assert_eq!(fs::read(&receipt).unwrap(), stale);
    fs::remove_file(previous).unwrap();
    let fixed = run(home, &exe, &["doctor", "--fix"], 0);
    assert!(fixed.contains("Managed files verified"), "{fixed}");
    let after: serde_json::Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    assert_eq!(after["active_sha256"], record["active_sha256"]);
    assert_eq!(after["previous_sha256"], "");
    assert!(run(home, &exe, &["doctor", "--fix"], 0).contains("No automatic repairs"));
}

#[test]
fn repair_preserves_custom_hooks_and_other_installations() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let exe = Path::new(env!("CARGO_BIN_EXE_ye"));
    run(home, exe, &["setup", "both"], 0);
    let settings = home.join("cl/settings.json");
    let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    doc["hooks"]["PreToolUse"][0]["hooks"][0]["timeout"] = serde_json::json!(77);
    let custom = serde_json::to_vec(&doc).unwrap();
    fs::write(&settings, &custom).unwrap();
    let file = home.join("cx/hooks.json");
    let original = fs::read(&file).unwrap();
    run(home, exe, &["install"], 0);
    let managed = home.join("Local/ye/bin/ye.exe");
    run(home, &managed, &["doctor", "--fix"], 1);
    assert_eq!(fs::read(&settings).unwrap(), custom);
    assert_eq!(fs::read(&file).unwrap(), original);
}

#[test]
fn second_copy_cannot_add_a_duplicate_or_disconnect_the_first() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let portable = Path::new(env!("CARGO_BIN_EXE_ye"));
    run(home, portable, &["setup", "codex"], 0);
    run(home, portable, &["mcp", "install", "codex"], 0);
    let hooks = home.join("cx/hooks.json");
    let before = fs::read(&hooks).unwrap();
    run(home, portable, &["install"], 0);
    let exe = home.join("Local/ye/bin/ye.exe");
    assert!(run(home, &exe, &["setup", "codex"], 2).contains("Another Ye copy"));
    run(home, &exe, &["uninstall"], 0);
    assert_eq!(fs::read(hooks).unwrap(), before);
    assert!(run(home, portable, &["mcp", "status"], 0).contains("Installed"));
}
