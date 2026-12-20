use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::{fs, path::Path};

fn ye(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ye"));
    cmd.current_dir(dir)
        .env("YE_HOME", dir.join("home"))
        .env_remove("YE_SESSION_HOME")
        .env_remove("YE_MENU_STATS")
        .env_remove("YE_ROUTE_POLICY")
        .env_remove("YE_ROUTE_EXCLUDE")
        .env_remove("YE_ROUTE_ALLOW")
        .env_remove("YE_NO_STORE");
    cmd
}

fn stdout(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn session_checks_content_and_never_hides_errors_or_truncated_results() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join("source.rs");
    fs::write(&path, "fn first() {}").unwrap();
    stdout(ye(dir).args(["stats", "on"]));
    let mut child = ye(dir)
        .args(["session", "-b", "256"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut ask = |request: Value| -> Value {
        writeln!(input, "{request}").unwrap();
        let line = lines.next().unwrap().unwrap();
        assert!(line.chars().count() < 256, "{line}");
        serde_json::from_str(&line).unwrap()
    };
    let get = json!(["map", "source.rs"]);
    let first = ask(json!({"args":get}));
    assert!(first["text"].as_str().unwrap().contains("first"));
    let check = json!({"args":get, "if_none_match":first["tag"]});
    let same = ask(check.clone());
    assert_eq!(same["unchanged"], true);
    assert!(same.get("text").is_none());
    fs::write(&path, "fn other() {}").unwrap();
    let new = ask(check.clone());
    assert!(new["text"].as_str().unwrap().contains("other"));
    assert_ne!(new["tag"], first["tag"]);
    fs::write(&path, "a".repeat(1000)).unwrap();
    let cut = ask(json!({"args":["read","source.rs"]}));
    assert_eq!(cut["truncated"], true);
    assert!(cut.get("tag").is_none());
    fs::remove_file(path).unwrap();
    assert_ne!(ask(check)["code"], 0);
    assert_eq!(ask(json!({"args":["run","--","git","status"]}))["code"], 2);
    assert_eq!(ask(json!({"args":["read","x".repeat(70000)]}))["code"], 2);
    assert_eq!(ask(json!({"args":["files"]}))["code"], 0);
    drop(input);
    assert!(child.wait().unwrap().success());
    let stats = stdout(ye(dir).args(["stats", "--local"]));
    assert!(stats.contains("session-unchanged 1"), "{stats}");
}

#[test]
fn agent_routes_honor_policy_and_never_change_machine_output() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let policy = dir.join("policy.json");
    fs::write(&policy, r#"{"version":1,"native":["status"]}"#).unwrap();
    let plan = [
        "route", "--agent", "--plan", "--", "git", "status", "--short",
    ];
    assert_eq!(stdout(ye(dir).args(plan)).trim(), "ye status");
    assert_eq!(
        stdout(ye(dir).env("YE_ROUTE_POLICY", &policy).args(plan)).trim(),
        "native fallback"
    );
    fs::write(&policy, "{}").unwrap();
    assert_eq!(
        stdout(ye(dir).env("YE_ROUTE_POLICY", &policy).args(plan)).trim(),
        "ye status"
    );
    fs::write(dir.join("file name"), "hello\n").unwrap();
    assert_eq!(
        stdout(ye(dir).args(["auto", "Get-Content", "-LiteralPath", "file name"])),
        "hello\n"
    );
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir)
            .status()
            .unwrap()
            .success()
    );
    let args = ["status", "--porcelain=v2", "-z"];
    let expected = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let actual = ye(dir).args(["auto", "git"]).args(args).output().unwrap();
    assert_eq!(actual.stdout, expected.stdout);
    assert_eq!(actual.stderr, expected.stderr);
    assert_eq!(actual.status, expected.status);
}

#[test]
fn search_policy_covers_both_rg_modes_and_keeps_direct_queries_available() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let policy = dir.join("policy.json");
    fs::write(dir.join("sample.txt"), "needle\n").unwrap();
    let plan = |args: &[&str]| {
        stdout(
            ye(dir)
                .env("YE_ROUTE_POLICY", &policy)
                .args(["route", "--agent", "--plan", "--", "rg"])
                .args(args),
        )
    };
    fs::write(&policy, r#"{"version":1,"native":["search"]}"#).unwrap();
    for args in [
        &["-F", "needle", "sample.txt"][..],
        &["needle", "."],
        &["--files"],
    ] {
        assert_eq!(plan(args).trim(), "native fallback");
    }
    assert!(
        stdout(
            ye(dir)
                .env("YE_ROUTE_POLICY", &policy)
                .args(["find", "needle", "sample.txt"])
        )
        .contains("needle")
    );
    fs::write(&policy, r#"{"version":1,"native":["find"]}"#).unwrap();
    assert_eq!(plan(&["--files"]).trim(), "ye files");
    assert_eq!(plan(&["needle", "."]).trim(), "native fallback");
}

#[test]
fn cumulative_savings_follow_matched_codex_requests_only() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let codex = dir.join("codex");
    let sessions = codex.join("sessions/2026/12/18");
    fs::create_dir_all(&sessions).unwrap();
    let session = sessions.join("rollout-2026-12-18T07-12-00-private-thread.jsonl");
    let run = |args: &[&str], call: &str| {
        stdout(
            ye(dir)
                .env("CODEX_HOME", &codex)
                .env("CODEX_THREAD_ID", "private-thread")
                .env("CODEX_TOOL_CALL_ID", call)
                .args(args),
        )
    };
    let input = "checking\n".repeat(1000);
    fs::write(dir.join("log"), &input).unwrap();
    run(&["stats", "on"], "");
    let output = run(&["compact", "log"], "private-call");
    let delta = input.len() - output.strip_suffix('\n').unwrap().len();
    assert!(delta > 0);
    let old = run(&["compact", "log"], "");
    assert_eq!(output, old);
    let path = fs::read_dir(dir.join("home"))
        .unwrap()
        .flatten()
        .map(|e| e.path().join("metrics.jsonl"))
        .find(|path| path.is_file())
        .unwrap();
    let metrics = fs::read_to_string(&path).unwrap();
    assert!(!metrics.contains("private-") && !metrics.contains("checking"));
    assert_eq!(metrics.matches("\"codex\"").count(), 1);
    assert!(run(&["stats"], "").contains("Cumulative savings unavailable"));
    let request = |id: &str, size: u64| {
        json!({
            "type":"token_usage_record",
            "payload":{"thread_id":"private-thread", "response_id":id, "usage":{"input_tokens":size, "cached_input_tokens":size - 10}}
        })
    };
    let command = json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","id":"private-call"}}});
    let write_session = |events: &[Value]| {
        fs::write(
            &session,
            events.iter().map(|e| format!("{e}\n")).collect::<String>(),
        )
        .unwrap();
    };
    write_session(&[command.clone(), request("first", 100)]);
    assert!(run(&["stats"], "").contains("~0 from reuse"));
    write_session(&[
        request("before", 50),
        command.clone(),
        command,
        request("first", 100),
        request("first", 100),
        json!({"type":"event_msg","payload":{"type":"token_count"}}),
        request("second", 200),
        json!({"type":"token_usage_record","payload":{"thread_id":"other","response_id":"fork","usage":{"input_tokens":250}}}),
        request("third", 300),
        json!({"type":"compacted","payload":{"message":"summary"}}),
        request("after", 400),
    ]);
    for args in [
        &["stats", "--local"][..],
        &["stats", "--all"],
        &["settings", "advise"],
    ] {
        let stats = run(args, "");
        assert!(
            stats.contains(&format!("~{} from reuse", delta * 2 / 4)),
            "{stats}"
        );
        assert!(
            stats.contains(&format!(
                "~{} cumulative tokens saved",
                delta * 2 / 4 + delta * 2 / 4
            )),
            "{stats}"
        );
        assert!(
            stats.contains("Codex matched 1/2 changed captures"),
            "{stats}"
        );
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), metrics);
    assert!(run(&["stats", "reset"], "").contains("Codex matched 0/0"));
}

#[test]
fn history_estimate_uses_older_changes_and_workspace_reuse_only_on_request() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let codex = dir.join("codex");
    let sessions = codex.join("archived_sessions");
    fs::create_dir_all(&sessions).unwrap();
    let run = |args: &[&str]| stdout(ye(dir).env("CODEX_HOME", &codex).args(args));
    run(&["stats", "on"]);
    fs::write(dir.join("log"), "checking\n".repeat(50)).unwrap();
    run(&["compact", "log"]);
    let path = fs::read_dir(dir.join("home"))
        .unwrap()
        .flatten()
        .map(|e| e.path().join("metrics.jsonl"))
        .find(|path| path.is_file())
        .unwrap();
    let mut event: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    event.as_object_mut().unwrap().remove("source");
    event["bytes"] = json!(440);
    event["returned"] = json!(40);
    let legacy = event.to_string();
    event["source"] = json!("local");
    let original = format!("{legacy}\n{event}\n");
    fs::write(&path, &original).unwrap();
    let cwd = url::Url::from_directory_path(dir).unwrap().to_string();
    #[cfg(windows)]
    let cwd = cwd.to_ascii_lowercase();
    let mut log = String::new();
    for id in 1..=4 {
        let script = if id == 4 {
            "ye --no-store test"
        } else {
            "ye test"
        };
        let command = json!({"type":"event_msg","payload":{
            "type":"item_completed", "started_at_ms":0, "completed_at_ms":u64::MAX,
            "item":{"type":"CommandExecution","id":format!("exec-{id}"), "cwd":cwd, "command":["pwsh","-Command",script]}
        }});
        let usage = json!({"type":"token_usage_record","payload":{"response_id":format!("rsp-{id}"), "usage":{"input_tokens":id * 100}}});
        log.push_str(&format!("{command}\n{usage}\n"));
    }
    fs::write(
        sessions.join("rollout-2026-12-18T01-02-03-archived.jsonl"),
        log,
    )
    .unwrap();
    let normal = run(&["stats"]);
    assert!(normal.contains("~200 tokens saved net") && !normal.contains("projected"));
    for args in [
        &["stats", "--estimate-history"][..],
        &["stats", "--local", "--estimate-history"],
    ] {
        let stats = run(args);
        assert!(
            stats.contains("~400 projected total tokens saved"),
            "{stats}"
        );
        assert!(
            stats.contains("~200 extra from older context reuse"),
            "{stats}"
        );
        assert!(stats.contains("3 Ye calls"), "{stats}");
    }
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    assert_eq!(run(&["stats"]), normal);
}

#[test]
fn signed_capture_totals_include_expansions_and_exclude_unknown_baselines() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("tiny"), "x").unwrap();
    stdout(ye(dir).args(["stats", "on"]));
    let out = stdout(ye(dir).args(["--json", "compact", "tiny"]));
    stdout(ye(dir).arg("runs"));
    let stats = stdout(ye(dir).args(["stats", "--local"]));
    let delta = (1 - out.trim_end().len() as i64) / 4;
    assert!(delta < 0);
    assert!(
        stats.contains(&format!("~{delta} tokens saved net")),
        "{stats}"
    );
    assert!(
        stats.contains("1 comparable captures · 1 expanded"),
        "{stats}"
    );
    assert!(stats.contains("across 1 timed commands"), "{stats}");
}

#[test]
fn adaptive_keeps_short_logs_and_obeys_explicit_limits() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let log: String = (0..112)
        .map(|i| format!("queue {i} depth={}\n", i * 3))
        .collect();
    fs::write(dir.join("log"), &log).unwrap();
    assert!((1200..3500).contains(&log.len()));
    let full = stdout(ye(dir).args(["compact", "log"]));
    assert_eq!(full.trim_end(), log.trim_end());
    let tight = stdout(ye(dir).args(["compact", "log", "-b", "256"]));
    assert!(
        tight.chars().count() <= 256 && tight.contains("truncated") && tight.contains("--raw"),
        "{tight}"
    );
    let json = stdout(ye(dir).args(["--json", "compact", "log"]));
    let report: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["truncated"], false);
    assert_eq!(report["text"].as_str().unwrap().trim_end(), log.trim_end());
}

#[test]
fn adaptive_counts_exact_blocks_and_preserves_interruptions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let burst = "ERROR: connection pending\n  waiting\n";
    let log = format!(
        "begin\n{}ERROR: connection pending\n  waiting for λ\n{}end\n",
        burst.repeat(73),
        burst.repeat(89)
    );
    fs::write(dir.join("log"), &log).unwrap();
    let out = stdout(ye(dir).args(["compact", "log"]));
    for s in [
        "[next 2 lines ×73]",
        "waiting for λ",
        "[next 2 lines ×89]",
        "end",
    ] {
        assert!(out.contains(s), "{out}");
    }
    assert!(
        !out.contains("truncated") && out.chars().count() < 300,
        "{out}"
    );
    assert_eq!(stdout(ye(dir).args(["--raw", "compact", "log"])), log);
}

#[test]
fn adaptive_unknown_failure_keeps_the_middle_when_repetitions_fit() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let noise = "dispatch\nwaiting\nidle\n".repeat(240);
    let log = format!("begin\n{noise}state mismatch at block 734\n{noise}closed\n");
    fs::write(dir.join("log"), log).unwrap();
    let out = ye(dir)
        .args(["test", "--", "cmd.exe", "/d", "/c", "type log & exit /b 3"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("exit 3 ") && text.contains("state mismatch at block 734"),
        "{text}"
    );
    assert_eq!(text.matches("[next 3 lines ×240]").count(), 2, "{text}");
    assert!(text.chars().count() < 300, "{text}");
}

#[test]
fn unrecognized_failures_keep_early_output_and_report_gaps() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for (lines, truncated) in [(8, false), (500, true)] {
        let log = format!("ENOENT config.toml\n{}closed\n", "cleanup\n".repeat(lines));
        fs::write(dir.join("log"), &log).unwrap();
        let out = ye(dir)
            .args([
                "--json",
                "test",
                "--",
                "cmd.exe",
                "/d",
                "/c",
                "type log & exit /b 3",
            ])
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let text = report["text"].as_str().unwrap();
        assert_eq!(report["code"], 3, "{report}");
        assert_eq!(report["truncated"], truncated, "{report}");
        assert!(
            text.contains("ENOENT config.toml") && text.contains("closed"),
            "{text}"
        );
        if truncated {
            assert!(text.contains("493 lines omitted"), "{text}");
        } else {
            assert!(text.contains(log.trim_end()), "{text}");
        }
    }
}

#[test]
fn compact_groups_retries_without_hiding_different_causes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let noise = "progress\n".repeat(350);
    let retries = "ERROR: retrying connection\nwaiting\n".repeat(10);
    let log = format!(
        "start\n{noise}{retries}ERROR: migration failed\n  --> db/schema.sql:42:7\n  expected: version 10\n  actual: version 9\n{noise}ERROR: migration failed\n  --> db/other.sql:8:2\n{noise}ERROR: job aborted\ncleanup\nexit 1\n"
    );
    fs::write(dir.join("log"), &log).unwrap();
    for args in [
        vec!["compact", "log"],
        vec!["--json", "compact", "log", "-b", "700"],
    ] {
        let out = stdout(ye(dir).args(&args));
        let text = if args.contains(&"--json") {
            assert!(out.chars().count() <= 700, "{out}");
            let report: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(report["truncated"], true);
            report["text"].as_str().unwrap().to_owned()
        } else {
            out
        };
        assert_eq!(text.matches("retrying connection").count(), 1, "{text}");
        assert_eq!(text.matches("migration failed").count(), 2, "{text}");
        for part in [
            "×10",
            "db/schema.sql:42:7",
            "expected: version 10",
            "actual: version 9",
            "db/other.sql:8:2",
            "job aborted",
            "exit 1",
        ] {
            assert!(text.contains(part), "{text}");
        }
    }
    assert_eq!(stdout(ye(dir).args(["--raw", "compact", "log"])), log);
}

#[test]
fn compact_spends_remaining_space_on_assertion_details_before_progress() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let noise = "routine update\n".repeat(350);
    let log = format!(
        "{noise}ERROR: migration failed\n  --> db/schema.sql:42:7\n  expected: version 10\n  actual: version 9\n{noise}ERROR: job aborted\ncleanup\nexit 1\n"
    );
    fs::write(dir.join("log"), log).unwrap();
    let text = stdout(ye(dir).args(["--no-store", "compact", "log", "-b", "256"]));
    assert!(text.chars().count() <= 256, "{text}");
    for part in [
        "db/schema.sql:42:7",
        "expected: version 10",
        "actual: version 9",
        "job aborted",
        "exit 1",
    ] {
        assert!(text.contains(part), "{text}");
    }
}

#[test]
fn numbered_logs_preserve_values_and_irregular_rows_never_inherit_counts() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut log = String::from("boot\n");
    let mut values = Vec::new();
    for n in 0..14 {
        let id = format!("{:03}", n % 7);
        let value = 400 - n;
        values.push(format!("{id},{value}"));
        log += &format!("WARN worker {id} backlog={value}\npoll\npoll\n");
    }
    log += "finished\n";
    let read = |input: &str| {
        fs::write(dir.join("log"), input).unwrap();
        let text = stdout(ye(dir).args(["--no-store", "compact", "log", "-b", "256"]));
        assert!(text.chars().count() <= 256);
        text
    };
    let text = read(&log);
    assert!(
        text.contains(&format!(
            "boot\nWARN worker,backlog\n{}\nafter each row · poll ×2\nfinished",
            values.join("\n")
        )),
        "{text}"
    );
    assert!(!text.contains("--raw"));
    assert_eq!(stdout(ye(dir).args(["--raw", "compact", "log"])), log);
    for changed in [
        log.replacen("poll\npoll", "poll", 1),
        log.replacen("backlog=397", "latency=397", 1),
        log.replacen("backlog=398", "backlog=missing", 1),
        log.replacen("poll", "other", 1),
    ] {
        let output = read(&changed);
        assert!(
            output.contains("--raw") && !output.contains("worker,backlog"),
            "{output}"
        );
    }
}

#[test]
fn compact_keeps_distinct_failures_that_fit_and_marks_any_omitted() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut log = "begin\n".to_owned();
    for n in 0..16 {
        log += &format!("error: issue [{n}]\n{}", "progress\n".repeat(50));
    }
    log += "end\n";
    fs::write(dir.join("log"), &log).unwrap();
    let roomy = stdout(ye(dir).args(["compact", "log", "-b", "640"]));
    assert!(roomy.chars().count() <= 640, "{roomy}");
    for n in 0..16 {
        assert!(roomy.contains(&format!("issue [{n}]")), "{roomy}");
    }
    assert!(!roomy.contains("failures omitted"), "{roomy}");
    let tight = stdout(ye(dir).args(["compact", "log", "-b", "256"]));
    assert!(tight.chars().count() <= 256, "{tight}");
    assert!(tight.contains("failures omitted"), "{tight}");
    assert!(
        tight.contains("issue [0]") && tight.contains("issue [15]"),
        "{tight}"
    );
}

#[test]
fn compact_preserves_first_and_last_failure_inside_a_noisy_log() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut log = "begin\n".to_string();
    for n in 0..40 {
        log += &format!("error: distinct problem {n}\n");
    }
    log += &"progress\n".repeat(500);
    log += "end\n";
    fs::write(dir.join("log"), &log).unwrap();
    for args in [
        vec!["compact", "log", "-b", "256"],
        vec!["--json", "compact", "log", "-b", "512"],
    ] {
        let out = stdout(ye(dir).args(&args));
        assert!(out.chars().count() <= args.last().unwrap().parse::<usize>().unwrap());
        assert!(
            out.contains("problem 0") && out.contains("problem 39") && out.contains("end"),
            "{out}"
        );
    }
    assert_eq!(stdout(ye(dir).args(["--raw", "compact", "log"])), log);
}

#[cfg(windows)]
#[test]
fn completed_command_does_not_wait_for_a_detached_helper() {
    let tmp = tempfile::tempdir().unwrap();
    let script = "import subprocess as s,sys; s.Popen([sys.executable,'-c','import time;time.sleep(4)'],stdin=s.DEVNULL,stdout=s.DEVNULL,stderr=s.DEVNULL,creationflags=s.CREATE_NO_WINDOW);print('finished')";
    let text = stdout(ye(tmp.path()).args(["run", "-t", "2", "--", "python", "-c", script]));
    assert!(text.contains("finished"), "{text}");
}
