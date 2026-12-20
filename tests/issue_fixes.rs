use serde_json::Value;
use std::{fs, path::PathBuf, process::Command};

const YE: &str = env!("CARGO_BIN_EXE_ye");

struct Workspace(tempfile::TempDir);

impl Workspace {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("work")).unwrap();
        Self(root)
    }

    fn run(&self, session: bool, args: &[&str], code: i32) -> String {
        let mut cmd = Command::new(YE);
        cmd.current_dir(self.0.path().join("work"))
            .env("YE_HOME", self.0.path().join("home"))
            .env_remove("YE_SESSION_HOME");
        if session {
            cmd.env("YE_SESSION_HOME", self.0.path().join("session"));
        }
        let out = cmd.args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
    }

    fn runs(&self) -> PathBuf {
        fs::read_dir(self.0.path().join("home"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("runs")
    }
}

#[test]
fn switch_estimates_keep_only_local_totals_and_respect_tracking_controls() {
    let ws = Workspace::new();
    let sample = "private-output\n".repeat(100);
    fs::write(ws.0.path().join("work/private.txt"), &sample).unwrap();
    ws.run(false, &["--no-store", "read", "private.txt", "1-2"], 0);
    assert!(!ws.0.path().join("home").exists());
    let read = || ws.run(false, &["read", "private.txt", "1-2"], 0);
    read();
    assert!(!ws.0.path().join("home").exists());
    let global = ws.0.path().join("home/personal-estimates.json");
    fs::create_dir_all(global.parent().unwrap()).unwrap();
    fs::write(&global, "true").unwrap();
    read();
    let profile = ws.runs().with_file_name("switch-impact.json");
    let totals = || {
        let json = fs::read_to_string(&profile).unwrap();
        assert!(!json.contains("private"));
        serde_json::from_str::<Value>(&json).unwrap()["samples"]["read"].clone()
    };
    assert_eq!(totals()["input"], sample.len());
    assert_eq!(totals()["normal"]["runs"], 1);
    let measured = totals();
    assert!(measured.get("raw_read").is_none());
    assert_eq!(measured["timing"]["runs"], 1);
    assert_eq!(measured["timing"]["after_us"], measured["normal"]["micros"]);
    assert!(
        measured["timing"]["before_us"].as_u64().unwrap()
            <= measured["timing"]["after_us"].as_u64().unwrap()
    );
    assert_eq!(totals()["raw"]["runs"], 0);
    fs::write(&global, "false").unwrap();
    read();
    assert_eq!(totals()["normal"]["runs"], 1);
    assert!(
        ws.run(false, &["stats", "--local"], 0)
            .contains("Switch estimates · paused")
    );
    fs::write(&global, "true").unwrap();
    ws.run(false, &["read", "private.txt", "--raw"], 0);
    assert_eq!(totals()["raw"]["runs"], 1);
    assert_eq!(totals()["timing"], measured["timing"]);
    ws.run(false, &["stats", "off"], 0);
    read();
    assert_eq!(totals()["normal"]["runs"], 1);
    ws.run(false, &["stats", "on"], 0);
    read();
    assert_eq!(totals()["normal"]["runs"], 2);
    ws.run(false, &["stats", "reset"], 0);
    assert!(totals().is_null());
}

#[test]
fn stats_estimate_tokens_from_rendered_output_and_reduced_captures() {
    let ws = Workspace::new();
    let input = "checking\n".repeat(1000);
    fs::write(ws.0.path().join("work/build.log"), &input).unwrap();
    ws.run(false, &["stats", "on"], 0);
    let compact = ws.run(false, &["compact", "build.log"], 0);
    let other = ws.run(false, &["runs"], 0);
    let rendered = compact.strip_suffix('\n').unwrap().len();
    let used = (rendered + other.strip_suffix('\n').unwrap().len()) / 4;
    let saved = (input.len() - rendered) / 4;
    assert!(used > 0 && saved > 0);
    for args in [&["stats", "--local"][..], &["stats"]] {
        let stats = ws.run(false, args, 0);
        assert!(stats.contains(&format!("~{used} tokens used")), "{stats}");
        assert!(stats.contains(&format!("~{saved} tokens saved")), "{stats}");
    }
    let reset = ws.run(false, &["stats", "reset"], 0);
    assert!(
        reset.contains("~0 tokens used · ~0 tokens saved"),
        "{reset}"
    );
}

#[test]
fn global_tracking_covers_new_workspaces_and_respects_local_opt_outs() {
    let ws = Workspace::new();
    let other = ws.0.path().join("other");
    fs::create_dir(&other).unwrap();
    let second = |args: &[&str]| {
        let mut command = vec!["-C", other.to_str().unwrap()];
        command.extend_from_slice(args);
        ws.run(false, &command, 0)
    };
    ws.run(false, &["stats", "on", "--global"], 0);
    ws.run(false, &["runs"], 0);
    assert!(second(&["stats", "--local"]).contains("0 commands"));
    second(&["runs"]);
    second(&["--no-store", "runs"]);
    assert!(second(&["stats", "--local"]).contains("1 commands"));
    second(&["stats", "off"]);
    second(&["runs"]);
    assert!(second(&["stats", "--local"]).contains("1 commands"));
    ws.run(false, &["runs"], 0);
    assert!(
        ws.run(false, &["stats", "--local"], 0)
            .contains("2 commands")
    );
    let all = ws.run(false, &["stats"], 0);
    assert_eq!(second(&["stats"]), all);
    assert!(all.contains("2 with saved statistics"), "{all}");
    assert!(
        all.contains("3 commands") && all.contains("runs 3"),
        "{all}"
    );
    assert_eq!(second(&["stats", "--all"]), all);
    ws.run(false, &["stats", "--all", "reset"], 2);
    assert_eq!(ws.run(false, &["stats", "--all"], 0), all);
    ws.run(false, &["stats", "--global", "off"], 0);
    assert!(
        ws.run(false, &["stats", "--local"], 0)
            .contains("Tracking off")
    );
    assert!(second(&["stats", "on"]).contains("Tracking on"));
}

#[test]
fn menu_tracking_is_private_to_each_open_interface() {
    let ws = Workspace::new();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let run = |session: &tempfile::TempDir, args: &[&str]| {
        let out = Command::new(YE)
            .current_dir(ws.0.path().join("work"))
            .env("YE_HOME", ws.0.path().join("home"))
            .env("YE_MENU_STATS", session.path())
            .env_remove("YE_NO_STORE")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(run(&first, &["stats", "--local"]).contains("Tracking on · this session"));
    run(&first, &["runs"]);
    run(&first, &["--no-store", "runs"]);
    assert!(run(&first, &["stats", "--local"]).contains("1 commands"));
    assert!(run(&second, &["stats", "--local"]).contains("0 commands"));
    assert!(
        ws.run(false, &["stats", "--local"], 0)
            .contains("Tracking off")
    );
    assert!(run(&first, &["stats", "reset"]).contains("0 commands"));
    run(&first, &["runs"]);
    drop(first);
    let outside = ws.run(false, &["stats", "--local"], 0);
    assert!(outside.contains("Tracking off") && outside.contains("0 commands"));
    ws.run(false, &["stats", "on"], 0);
    run(&second, &["runs"]);
    assert!(run(&second, &["stats", "--local"]).contains("Tracking on · workspace"));
    assert!(run(&second, &["stats", "off"]).contains("1 commands"));
    run(&second, &["stats", "reset"]);
    drop(second);
    assert!(ws.run(false, &["stats", "on"], 0).contains("1 commands"));
}

#[test]
fn temporary_replay_storage_keeps_workspace_metrics_controls_effective() {
    let ws = Workspace::new();
    ws.run(false, &["stats", "on"], 0);
    ws.run(true, &["--store", "run", "--", YE, "--version"], 0);
    assert!(
        ws.run(true, &["stats", "--local"], 0)
            .contains("1 commands")
    );
    assert!(ws.run(false, &["runs"], 0).contains("No matching"));
    assert!(ws.run(true, &["runs"], 0).contains("run ok"));
    ws.run(true, &["stats", "reset"], 0);
    assert!(
        ws.run(false, &["stats", "--local"], 0)
            .contains("0 commands")
    );
    ws.run(true, &["stats", "off"], 0);
    ws.run(false, &["runs"], 0);
    let stats = ws.run(false, &["stats", "--local"], 0);
    assert!(
        stats.contains("Tracking off") && stats.contains("0 commands"),
        "{stats}"
    );
}

#[test]
fn replay_requires_explicit_consent_and_encrypts_the_whole_record() {
    let ws = Workspace::new();
    let marker = "private-replay-fixture";
    let source = ws.0.path().join("work").join(marker);
    fs::write(source, marker.repeat(1000)).unwrap();
    for args in [
        vec!["run", "--", YE, "--raw", "read", marker],
        vec!["test", "--", YE, "--raw", "read", marker],
        vec!["compact", marker],
        vec!["tool", "--capture", "cat", marker],
        vec!["cat", marker],
        vec![
            "--no-store",
            "run",
            "--",
            YE,
            "--store",
            "run",
            "--",
            YE,
            "--version",
        ],
    ] {
        ws.run(false, &args, 0);
    }
    assert!(ws.run(false, &["runs"], 0).contains("No matching"));
    let output = ws.run(
        false,
        &[
            "run",
            "--remember",
            "--json",
            "--",
            YE,
            "--raw",
            "read",
            marker,
        ],
        0,
    );
    let result: Value = serde_json::from_str(&output).unwrap();
    let id = result["run"].as_str().unwrap();
    let path = ws.runs().join(id);
    let data = fs::read(&path).unwrap();
    assert!(!data.windows(marker.len()).any(|w| w == marker.as_bytes()));
    assert!(ws.run(false, &["history"], 0).contains(marker));
    assert_eq!(
        ws.run(false, &["errors", id, "--raw"], 0),
        marker.repeat(1000)
    );
    let other = "y-aaaaaaaaaaaa";
    fs::copy(&path, ws.runs().join(other)).unwrap();
    ws.run(false, &["errors", other], 2);
    let mut modified = data;
    let last = modified.len() - 1;
    modified[last] ^= 1;
    fs::write(path, modified).unwrap();
    ws.run(false, &["rerun", id], 2);
}

#[test]
fn ordinary_commands_expire_other_workspaces_and_preserve_unrelated_files() {
    use std::time::{Duration, SystemTime};
    let ws = Workspace::new();
    let home = ws.0.path().join("home");
    let dir = home.join("0123456789abcdef/runs");
    fs::create_dir_all(&dir).unwrap();
    let stale = dir.join("y-Ab1234567890");
    let keep = dir.join("notes.txt");
    let outside = home.join("other/runs/y-Ab1234567890");
    fs::create_dir_all(outside.parent().unwrap()).unwrap();
    for file in [&stale, &keep, &outside] {
        fs::File::create(file)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(86460))
            .unwrap();
    }
    ws.run(true, &["ls", "-1"], 0);
    assert!(stale.exists());
    ws.run(false, &["ls", "-1"], 0);
    assert!(!stale.exists());
    assert!(outside.exists() && keep.exists());
}

#[test]
fn scheduled_cleanup_only_removes_expired_replays() {
    use std::time::{Duration, SystemTime};
    let ws = Workspace::new();
    let dir = ws.0.path().join("home/0123456789abcdef/runs");
    fs::create_dir_all(&dir).unwrap();
    let old = dir.join("y-000000000001");
    let active = dir.join("y-000000000002");
    let unrelated = dir.join("note");
    for item in [&old, &unrelated] {
        fs::File::create(item)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(86401))
            .unwrap();
    }
    fs::write(&active, "recent").unwrap();
    assert!(
        ws.run(false, &["--no-store", "cleanup"], 0)
            .contains("Removed 1 expired")
    );
    assert!(!old.exists() && active.exists() && unrelated.exists());
    assert!(ws.run(false, &["cleanup"], 0).contains("Removed 0 expired"));
    assert!(!dir.join(".protected-v1").exists());
}

#[test]
fn concurrent_migration_keeps_legacy_runs_readable() {
    let ws = Workspace::new();
    let home = ws.0.path().join("home");
    let folder = home.join("0123456789abcdef/runs");
    fs::create_dir_all(&folder).unwrap();
    let legacy = b"[{\"code\":0,\"elapsed\":1,\"state\":\"ok\",\"incomplete\":false},5]\nhello";
    for i in 0..16 {
        fs::write(folder.join(format!("y-{i:012}")), legacy).unwrap();
    }
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                assert!(
                    !ws.run(false, &["ls", "-1"], 0)
                        .contains("cleanup incomplete")
                );
            });
        }
    });
    for i in 0..16 {
        assert!(
            fs::read(folder.join(format!("y-{i:012}")))
                .unwrap()
                .starts_with(b"YE-RUN\x01")
        );
    }
    let newer = folder.join("y-ZZ1234567890");
    fs::write(&newer, legacy).unwrap();
    ws.run(false, &["ls", "-1"], 0);
    assert!(fs::read(newer).unwrap().starts_with(b"YE-RUN\x01"));
}

#[test]
fn sensitive_replays_skip_both_output_and_remembered_arguments() {
    let ws = Workspace::new();
    fs::write(
        ws.0.path().join("work/example.txt"),
        "Cookie: session=fixture",
    )
    .unwrap();
    let output = ws.run(
        false,
        &["--store", "run", "--", YE, "--raw", "read", "example.txt"],
        0,
    );
    assert!(output.contains("replay skipped"));
    let name = "sk-synthetic-example-fixture";
    fs::write(ws.0.path().join("work").join(name), "ordinary output").unwrap();
    let args = ws.run(
        false,
        &["run", "--remember", "--", YE, "--raw", "read", name],
        0,
    );
    assert!(args.contains("replay skipped"));
    assert!(ws.run(false, &["runs"], 0).contains("No matching"));
}

#[test]
fn replay_rejects_truncated_or_extended_stderr() {
    let ws = Workspace::new();
    let output = ws.run(
        false,
        &["--store", "--json", "run", "--", YE, "read", "missing"],
        2,
    );
    let report: Value = serde_json::from_str(&output).unwrap();
    let id = report["run"].as_str().unwrap();
    let file = ws.runs().join(id);
    let original = fs::read(&file).unwrap();
    assert!(
        ws.run(false, &["last", "--raw", "--stream", "stderr"], 0)
            .contains("missing")
    );
    fs::write(&file, &original[..original.len() - 1]).unwrap();
    ws.run(false, &["errors", id, "--raw"], 2);
    assert!(ws.run(false, &["last"], 2).contains("unreadable"));
    fs::write(&file, [original.as_slice(), b"extra"].concat()).unwrap();
    ws.run(false, &["errors", id], 2);
    assert!(ws.run(false, &["runs"], 0).contains("unreadable"));
}

#[test]
fn runs_distinguishes_missing_directory_from_invalid_storage() {
    let ws = Workspace::new();
    ws.run(false, &["stats", "on"], 0);
    assert!(ws.run(false, &["runs"], 0).contains("No matching"));
    fs::write(ws.runs(), b"occupied").unwrap();
    ws.run(false, &["runs"], 2);
    ws.run(false, &["purge"], 2);
    assert_eq!(fs::read(ws.runs()).unwrap(), b"occupied");
}
