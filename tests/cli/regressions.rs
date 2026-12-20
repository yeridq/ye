use super::*;

#[test]
fn failure_summaries_keep_ordered_event_counts_and_raw_replays() {
    let p = Project::new();
    let log = format!(
        "job\n{}{}failed at step 741\n",
        "worker A\nback off 5ms\n".repeat(14),
        "worker B\nback off 8ms\n".repeat(6)
    );
    p.file("job.log", &log);
    let child = [YE, "--raw", "cat", "job.log", "absent"];
    p.file("plan.json", &serde_json::to_string(&[child]).unwrap());
    let verify = |text: &str| {
        let a = text.find("[next 2 lines ×14]\nworker A\nback off 5ms");
        let b = text.find("[next 2 lines ×6]\nworker B\nback off 8ms");
        assert!(a.is_some() && b.is_some() && a < b, "{text}");
        assert!(text.contains("failed at step 741"), "{text}");
        assert_eq!(text.matches("worker A").count(), 1);
    };
    verify(&p.run(&["errors", "job.log"], 0));
    for command in ["run", "test"] {
        verify(&p.run(&[&[command, "--"][..], &child].concat(), 1));
    }
    for command in ["build", "verify"] {
        verify(&p.run(&[command, "-f", "plan.json"], 1));
    }
    let report = json(&p.run(
        &[&["--store", "--json", "test", "--"][..], &child].concat(),
        1,
    ));
    verify(report["text"].as_str().unwrap());
    let id = report["run"].as_str().unwrap();
    verify(&p.run(&["errors", id], 0));
    assert_eq!(
        p.run(&["errors", id, "--raw", "--stream", "stdout"], 0),
        log
    );
    let changed = format!(
        "{}retry 55ms\n{}ERROR: unavailable\n",
        "retry 5ms\n".repeat(4),
        "retry 5ms\n".repeat(3)
    );
    let text = p.input(&["errors", "-"], &changed, 0);
    for s in [
        "1 retry 5ms ×4",
        "5 retry 55ms",
        "6 retry 5ms ×3",
        "ERROR: unavailable",
    ] {
        assert!(text.contains(s), "{text}");
    }
    let progress = format!(
        "scan started\n{}resolved 47 packages\nerror: bundle.py:68:4 missing asset badge.svg\n",
        "waiting for package index\n".repeat(137)
    );
    let result = p.input(&["errors", "-"], &progress, 0);
    for field in [
        "1 scan started",
        "2 waiting for package index ×137",
        "139 resolved 47 packages",
        "140 error: bundle.py:68:4 missing asset badge.svg",
    ] {
        assert!(result.contains(field), "{result}");
    }
    let large = format!(
        "{}fatal: network offline\n",
        (0..300).map(|i| format!("retry {i}\n")).collect::<String>()
    );
    let text = p.input(&["errors", "-"], &large, 0);
    assert!(
        text.len() < 1500 && text.contains("more activity") && text.contains("network offline"),
        "{text}"
    );
}

#[test]
fn compact_stacks_preserve_the_throw_site_before_runtime_frames() {
    let p = Project::new();
    let trace = format!(
        "TypeError: missing color\n    at pine (posters.cjs:8:2)\n    at hills (posters.cjs:20:9)\n{}",
        "    at run (node:internal/modules/cjs/loader:124:3)\n".repeat(8)
    );
    let result = p.input(&["errors", "-"], &trace, 0);
    assert!(
        result.contains("posters.cjs:8:2") && result.contains("posters.cjs:20:9"),
        "{result}"
    );
    assert!(result.contains("partial diagnostics") && result.matches("node:internal").count() <= 3);
}

#[test]
fn replay_omits_live_source_newer_than_the_recorded_failure() {
    let p = Project::new();
    p.file("current.py", "original_source()\n");
    p.file("example.log", "current.py:1: error: invalid value\n");
    let saved = json(&p.run(
        &[
            "--store",
            "--json",
            "run",
            "--",
            YE,
            "--raw",
            "read",
            "example.log",
        ],
        0,
    ));
    let id = saved["run"].as_str().unwrap();
    assert!(p.run(&["errors", id], 0).contains("original_source()"));
    p.file("current.py", "unrelated_after_edit()\n");
    fs::File::options()
        .write(true)
        .open(p.0.path().join("work/current.py"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
    let shown = p.run(&["errors", id], 0);
    assert!(
        shown.contains("invalid value") && !shown.contains("unrelated_after_edit"),
        "{shown}"
    );
    assert!(
        p.run(&["errors", id, "--raw"], 0)
            .contains("current.py:1: error: invalid value")
    );
}

#[test]
fn python_tracebacks_keep_the_last_frame_and_bare_exception() {
    let p = Project::new();
    let trace = "Traceback (most recent call last):\n  File \"<string>\", line 1, in <module>\n    run()\n    ~~~^^\n  File \"lib/solve.py\", line 63, in run\n    assert expected == sum(\n    ^^^^^^^^^^^^^^^^^^^^^^^\n        n for n in values\n        ^^^^^^^^^^^^^^^^^\n    )\n    ^\nAssertionError\n";
    let result = p.input(&["errors", "-"], trace, 0);
    assert!(
        result.contains("1 AssertionError") && result.contains("lib/solve.py:63, in run"),
        "{result}"
    );
    assert!(
        !result.contains("^^") && !result.starts_with(" ·"),
        "{result}"
    );
    let more = trace.replace(
        "AssertionError",
        "mylib.MissingError\nerror: independent failure",
    );
    let result = p.input(&["errors", "-", "--detail"], &more, 0);
    assert!(
        result.contains("mylib.MissingError")
            && result.contains("lib/solve.py")
            && result.contains("independent failure"),
        "{result}"
    );
    let source = "Traceback (most recent call last):\n  File \"worker.py\", line 9, in open_it\n    raise ValueError('error: invalid input')\nValueError: invalid input\n";
    let result = p.input(&["errors", "-"], source, 0);
    assert!(result.contains("1 ValueError: invalid input"), "{result}");
}

#[test]
fn nested_reports_preserve_measurements_in_capture_and_replay() {
    let p = Project::new();
    let out = json(&p.run(
        &[
            "--store",
            "--json",
            "run",
            "--",
            YE,
            "--store",
            "run",
            "--",
            YE,
            "--version",
        ],
        0,
    ));
    let id = out["run"].as_str().unwrap();
    let captured = out["text"].as_str().unwrap();
    assert!(captured.contains(env!("CARGO_PKG_VERSION")), "{captured}");
    let replay = p.run(&["errors", id], 0);
    assert!(replay.contains(env!("CARGO_PKG_VERSION")), "{replay}");
    let raw = p.run(&["errors", id, "--raw"], 0);
    assert!(raw.starts_with("exit 0 ") && raw.contains("ye errors y-"));
    assert_eq!(p.run(&["last", "--raw"], 0), raw);
    for header in [
        "exit 0 4ms ye errors y-Ab1234567890",
        "ok · exit 0 · 4 ms ye errors y-Ab1234567890",
    ] {
        let original = format!("{header}\nh264 150 frames\naudio peak -2.3 dB\n");
        assert_eq!(p.input(&["errors", "-"], &original, 0), original);
        let log = format!(
            "{header}\n{}error: invalid frame\n",
            "progress\n".repeat(40)
        );
        let result = p.input(&["errors", "-"], &log, 0);
        assert!(result.contains("invalid frame") && !result.contains("ye errors y-"));
    }
}

#[test]
fn output_mode_conflicts_stop_before_dispatch() {
    let p = Project::new();
    p.file("big.txt", &"secret fixture ".repeat(100));
    for (a, b) in [("--raw", "--json"), ("--raw", "--detail")] {
        for (left, right) in [(a, b), (b, a)] {
            for args in [
                vec![left, "read", "big.txt", right],
                vec![left, "run", right, "--", YE, "read", "big.txt"],
                vec![left, "stats", right, "on"],
            ] {
                let out = p.cmd().args(&args).output().unwrap();
                assert!(out.stdout.is_empty(), "{args:?}");
                assert!(check(out, 2).contains("cannot be used"), "{args:?}");
            }
        }
    }
    assert!(!p.0.path().join("state").exists());
    let result = p.run(
        &[
            "--json",
            "run",
            "--no-store",
            "--",
            YE,
            "read",
            "big.txt",
            "--raw",
        ],
        0,
    );
    assert!(
        json(&result)["text"]
            .as_str()
            .unwrap()
            .contains("secret fixture")
    );
}

#[test]
fn routing_requires_clear_scope_and_matching_counts() {
    let p = Project::new();
    p.file("checks.json", r#"[["git","init"]]"#);
    p.file("src/mod.ts", "export const x=0");
    p.file("ignored.ts", "export const y=1");
    p.file(".gitignore", "ignored.ts");
    let route = |task: &str| p.run(&["codex", "--dry-run", "--trust-project", task], 0);
    for task in [
        "Run only lint checks",
        "Run tests without lint",
        "Run checks except tests",
        "Run checks after I approve",
        "Run all checks only if I say yes",
        "Run checks in checks.json and absent.json",
        "Run all checks; skip build",
        "Run all checks in checks.json. Wait for approval.",
        "Run all three checks in checks.json",
        "Run the checks but skip tests",
        "Run checks and deploy",
    ] {
        let result = route(task);
        assert!(
            result.starts_with("ye brief") || result.starts_with("ye verify --plan"),
            "{task}: {result}"
        );
    }
    for task in [
        "Which tests import src/mod.ts and missing.ts?",
        "Which tests import src/mod.ts and ignored.ts?",
        "List recent failed runs in the past 24 hours",
        "List runs since 2026-01-01",
        "List failed runs with exit code 3",
    ] {
        assert_eq!(route(task).trim(), "ye brief", "{task}");
    }
    for (task, expected) in [
        ("Run all checks", "ye verify"),
        (
            "Please run the checks in checks.json",
            "ye verify --file checks.json",
        ),
        (
            "List the two most recent failed runs",
            "ye runs --failed --limit 2",
        ),
        ("Show my latest run", "ye runs --limit 1"),
        (
            "List the last 3 runs including successes",
            "ye runs --limit 3",
        ),
    ] {
        assert_eq!(route(task).trim(), expected, "{task}");
    }
    assert!(!p.0.path().join("state").exists());
}

#[test]
fn parent_imports_stay_inside_the_allowed_listing() {
    let p = Project::new();
    p.file(
        "src/entry.ts",
        "import '../util'; import '../ignored'; import '../../outside'; import './next';",
    );
    p.file("util.ts", "import './src/entry'; export const visible=1;");
    p.file("src/next.ts", "export const sibling=1");
    p.file("ignored.ts", "export const invisible=1");
    p.file(".ignore", "ignored.ts\n");
    fs::write(p.0.path().join("outside.ts"), "export const invisible=2").unwrap();
    let result = p.run(&["brief", "Explain src/entry.ts"], 0);
    assert_eq!(result.matches("visible=1").count(), 1, "{result}");
    assert!(
        !result.contains("invisible") && result.contains("sibling=1"),
        "{result}"
    );
    assert_eq!(result.matches("src/entry.ts\n").count(), 1);
}

fn run_folder(p: &Project) -> std::path::PathBuf {
    fs::read_dir(p.0.path().join("state"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("runs")
}

#[test]
fn last_skips_corrupt_and_expired_runs_and_preserves_legacy_headers() {
    use std::time::{Duration, SystemTime};
    let p = Project::new();
    assert!(p.run(&["last", "--failed"], 2).contains("No matching"));
    p.run(&["--store", "run", "--", YE, "--version"], 0);
    let logs = run_folder(&p);
    let write = |id: &str, code: i32, age: u64| {
        let path = logs.join(id);
        fs::write(&path,format!("[{{\"code\":{code},\"elapsed\":2,\"state\":\"failed\",\"incomplete\":false}},5]\nhelloerr\n")).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    };
    let id = "y-Ab1234567890";
    write(id, 6, 60);
    write("y-Ab1234567891", 7, 90000);
    fs::write(logs.join("y-Ab1234567892"), "invalid").unwrap();
    let list = p.run(&["runs", "--failed", "--limit", "1"], 0);
    assert!(!logs.join("y-Ab1234567891").exists());
    assert!(fs::read(logs.join(id)).unwrap().starts_with(b"YE-RUN\x01"));
    assert!(
        list.contains(id) && list.contains("exit 6") && list.contains("Skipped 1"),
        "{list}"
    );
    let result = json(&p.run(&["--json", "last", "--failed"], 0));
    assert_eq!(result["run"], id);
    assert_eq!(result["code"], 0);
    assert!(result["text"].as_str().unwrap().contains("exit 6"));
    assert_eq!(result["truncated"], true);
    assert_eq!(
        p.run(&["last", "--failed", "--raw", "--stream", "stderr"], 0),
        "err\n"
    );
    assert_eq!(
        p.run(&["last", "--failed", "--raw", "--stream", "stdout"], 0),
        "hello"
    );
    assert_eq!(
        p.run(&["last", "--failed", "--raw", "--lines", "1-2"], 0),
        "hello\nerr\n"
    );
    assert!(
        p.run(&["last", "--failed", "--lines", "2"], 0)
            .contains("2 | err")
    );
    assert!(p.run(&["last", "--raw"], 0).starts_with("ye "));
    fs::remove_file(logs.join(id)).unwrap();
    assert!(p.run(&["last", "--failed"], 2).contains("unreadable"));
    p.run(&["purge"], 0);
    fs::write(logs.join("y-Ab1234567893"), "[").unwrap();
    let list = p.run(&["runs"], 0);
    assert!(list.contains("No matching") && list.contains("unreadable"));
}

#[test]
fn replay_ranges_count_progress_and_stream_exact_bytes() {
    let p = Project::new();
    let bytes =
        b"\xef\xbb\xbfone\r\nprogress 1\rprogress 2\r\x1b[31mERROR:\x1b[0m end\nbad:\xff\n\nfinal";
    fs::write(p.0.path().join("work/log"), bytes).unwrap();
    let selected = p.run(&["errors", "log", "--lines", "2-7"], 0);
    assert_eq!(
        selected,
        "2 | progress 1\n3 | progress 2\n4 | ERROR: end\n5 | bad:�\n6 | \n7 | final\n"
    );
    let raw = p
        .cmd()
        .args(["errors", "log", "--raw", "--lines", "2-3"])
        .output()
        .unwrap();
    assert!(raw.status.success());
    assert_eq!(
        raw.stdout,
        b"progress 1\rprogress 2\r\x1b[31mERROR:\x1b[0m end\nbad:\xff\n"
    );
    assert_eq!(
        p.input(&["errors", "-", "--lines", "1-2"], "a\r\nb\nc", 0),
        "1 | a\n2 | b\n"
    );
    p.file(
        "ansi",
        &format!("{}\x1b[31m字\x1b[0m\r\n✓\tTwo\n", " ".repeat(16382)),
    );
    assert_eq!(p.run(&["errors", "ansi", "-L", "2"], 0), "2 | ✓\tTwo\n");
    p.file(
        "long",
        &format!("{}\nfind me\n", "x".repeat(2 * 1024 * 1024)),
    );
    assert_eq!(
        p.run(&["errors", "long", "--lines", "2"], 0),
        "2 | find me\n"
    );
    let clipped = json(&p.run(&["--json", "-b", "256", "errors", "long", "-L", "1"], 0));
    assert_eq!(clipped["truncated"], true);
}

#[test]
fn passing_test_names_do_not_displace_errors() {
    let p = Project::new();
    let mut log = String::from("order.ts(7,3): error TS2322: type mismatch\n");
    for n in 0..600 {
        log.push_str(&format!(
            "PASS checkout-{n}.spec.ts renders error message\n"
        ));
    }
    log.push_str(
        "  \x1b[32mPASS\x1b[0m\tshows failed payment\nPASS: handles exception\nPASSED catches panic\n--- PASS: TestError (0.01s)\ntest rejects error ... ok\nok 12 - expected failure\nFAIL checkout: missing receipt\nPASS.ts(9,2): error TS2345: missing item\norder.ts(7,3): error TS2322: type mismatch\n",
    );
    p.file("ci.log", &log);
    let report = json(&p.run(&["--json", "errors", "ci.log"], 0));
    let text = report["text"].as_str().unwrap();
    assert_eq!(report["truncated"], false);
    assert!(text.contains("3 distinct diagnostics"), "{text}");
    assert!(text.contains("TS2322: type mismatch (×2)"), "{text}");
    assert!(text.contains("FAIL checkout: missing receipt"), "{text}");
    assert!(text.contains("PASS.ts(9,2): error TS2345"), "{text}");
    assert_eq!(p.run(&["--raw", "errors", "ci.log"], 0), log);
}

#[test]
fn actionable_errors_and_partial_diagnostics_survive_all_views() {
    let p = Project::new();
    let raw = "{\"reason\":\"failed\",\"message\":\"ERROR file missing\"}\nError building forms: 0 failed\n{\"reason\":\"compiler-artifact\",\"target\":{},\"filenames\":[\"error.txt\"]}\n0 errors, 0 failed\n";
    let log = format!("{raw}{}", "success\n".repeat(10));
    let r = p.input(&["--json", "errors", "-"], &log, 0);
    assert!(
        r.contains("file missing")
            && r.contains("Error building forms")
            && !r.contains("error.txt")
            && !r.contains("0 errors"),
        "{r}"
    );
    p.file(
        "totals.log",
        "=== 12 passed, 1 skipped in 0.6s ===\nFinished in 0.6 seconds\n",
    );
    let r = p.run(
        &[
            "test",
            "--no-store",
            "--",
            YE,
            "read",
            "totals.log",
            "--raw",
        ],
        0,
    );
    assert!(r.contains("12 passed, 1 skipped"), "{r}");
    let msg = format!("ERROR: {}\n", "x".repeat(700));
    p.file("part.log", &msg);
    let run = json(&p.run(
        &[
            "--store", "--json", "run", "--", YE, "read", "part.log", "--raw",
        ],
        0,
    ));
    let id = run["run"].as_str().unwrap();
    assert_eq!(run["truncated"], true);
    for args in [
        vec!["errors", id],
        vec!["last"],
        vec!["brief", "explain part.log"],
        vec!["context", "xyz", "part.log", "--run", id],
        vec!["test", "--no-store", "--", YE, "read", "part.log", "--raw"],
    ] {
        let mut argv = vec!["--json"];
        argv.extend(args);
        let output = json(&p.run(&argv, 0));
        assert_eq!(output["truncated"], true, "{argv:?}");
    }
    let batch = json(&p.input(
        &["--json", "batch"],
        &serde_json::json!([["context", "xyz", "part.log", "--run", id]]).to_string(),
        0,
    ));
    assert_eq!(batch["items"][0]["truncated"], true);
    let cap = (0..513)
        .map(|n| format!("ERROR: item {n}\n"))
        .collect::<String>();
    assert_eq!(
        json(&p.input(&["--json", "-b", "50000", "errors", "-"], &cap, 0))["truncated"],
        true
    );
    assert_eq!(
        json(&p.input(
            &["--json", "errors", "-"],
            &format!("ERROR: {}", "a".repeat(493)),
            0
        ))["truncated"],
        false
    );
    assert_eq!(
        json(&p.input(
            &["--json", "errors", "-"],
            &format!("error: issue\nnote: {}", "a".repeat(310)),
            0
        ))["truncated"],
        true
    );
}

#[test]
fn verify_budget_keeps_every_step_and_complete_replay_handle() {
    let p = Project::new();
    p.file("verbose", &"body\n".repeat(120));
    let cmd = serde_json::json!([YE, "read", "verbose", "--raw"]);
    for (n, limit, json_mode) in [
        (1, 256, false),
        (10, 884, false),
        (48, 4000, false),
        (64, 8256, true),
    ] {
        let mut spec = vec![cmd.clone(); n];
        if n > 1 {
            spec[1] = serde_json::json!([YE, "read", "missing.txt"]);
        }
        p.file("steps.json", &serde_json::to_string(&spec).unwrap());
        let budget = limit.to_string();
        let mut args = vec!["--store", "verify", "-f", "steps.json", "-b", &budget];
        if json_mode {
            args.push("--json");
        }
        let out = p.run(&args, if n == 1 { 0 } else { 2 });
        assert!(
            out.chars().count() <= limit,
            "{limit} < {}",
            out.chars().count()
        );
        if json_mode {
            let report = json(&out);
            assert_eq!(report["items"].as_array().unwrap().len(), n);
            assert_eq!(report["items"][1]["code"], 2);
            assert_eq!(report["truncated"], true);
        }
        let ids: Vec<_> = out.split("ye errors ").skip(1).map(|s| &s[..14]).collect();
        assert_eq!(ids.len(), n, "{out}");
        for (i, id) in ids.iter().enumerate() {
            assert!(out.contains(&format!("step {}/{n}", i + 1)), "{i}: {out}");
            assert!(run_folder(&p).join(id).is_file(), "{i}: {id}");
        }
        if n > 1 {
            assert!(out.contains("missing.txt"), "{out}");
        }
        p.run(&["purge"], 0);
    }
    let spec = vec![cmd; 64];
    p.file("steps.json", &serde_json::to_string(&spec).unwrap());
    assert!(p.run(&["verify", "-f", "steps.json"], 2).contains("5312"));
    assert!(p.run(&["runs"], 0).contains("No matching"));
    p.file("steps.json", &serde_json::to_string(&spec[..8]).unwrap());
    let out = p.run(
        &["verify", "-f", "steps.json", "--no-store", "-b", "720"],
        0,
    );
    assert!(!out.contains("ye errors") && out.contains("step 8/8"));
}

#[test]
fn ordinary_child_exit_130_does_not_cancel_verification() {
    let p = Project::new();
    let spec = serde_json::json!([
        ["node", "-e", "process.exit(3)"],
        ["node", "-e", "process.exit(130)"],
        ["node", "-e", "console.log('final step')"]
    ]);
    p.file("steps.json", &spec.to_string());
    let result = json(&p.run(&["--json", "--no-store", "verify", "-f", "steps.json"], 3));
    assert_eq!(result["items"].as_array().unwrap().len(), 3);
    assert_eq!(result["items"][1]["code"], 130);
    assert!(
        result["items"][2]["text"]
            .as_str()
            .unwrap()
            .contains("final step")
    );
}

#[test]
fn context_handles_whitespace_and_prefers_late_definitions() {
    let p = Project::new();
    p.file(
        "long.txt",
        &format!(
            "    search{}\n{}終わり  \n",
            "x".repeat(275),
            "😊".repeat(278)
        ),
    );
    for term in [" search", "終わり "] {
        let output = json(&p.run(&["--json", "context", term, "long.txt"], 0));
        assert!(
            output["text"].as_str().unwrap().contains(term.trim()),
            "{output}"
        );
    }
    p.file(
        "a.txt",
        &(1..5000)
            .map(|i| format!("call widget: {i}\n"))
            .collect::<String>(),
    );
    for i in 0..40 {
        p.file(&format!("m{i}.txt"), "other\n");
    }
    p.file("z.py", "def widget():\n  pass\n");
    let out = p.run(&["-b", "256", "context", "widget"], 0);
    assert!(
        out.starts_with("def z.py:1 def widget") && out.contains("truncated"),
        "{out}"
    );
    let batch = json(&p.input(
        &["--json", "batch"],
        r#"[["context"," search","long.txt"],["read","z.py","2"]]"#,
        0,
    ));
    assert_eq!(batch["items"][1]["text"], "2 |   pass");
}

#[test]
fn find_budgets_visible_hits_across_waves() {
    let p = Project::new();
    let colors = "\x1b[31m\x1b[0m".repeat(140);
    p.file("src/000.txt", &format!("hit {colors}\nhit later\n"));
    for i in 1..75 {
        p.file(&format!("src/{i:03}.txt"), "other");
    }
    p.file("src/zzz.txt", "hit final");
    let out = json(&p.run(&["--json", "-b", "256", "find", "hit", "src"], 0));
    assert_eq!(out["truncated"], false);
    let text = out["text"].as_str().unwrap();
    assert!(
        text.contains("hit later") && text.contains("hit final"),
        "{text}"
    );
    p.file("src/zzz.txt", &"hit long\n".repeat(60));
    let out = json(&p.input(
        &["--json", "-b", "256", "batch"],
        r#"[["find","hit","src"]]"#,
        0,
    ));
    assert_eq!(out["truncated"], true);
    assert_eq!(out["items"][0]["truncated"], true);
}

#[test]
fn slice_matches_batch_and_stops_before_bad_input() {
    let p = Project::new();
    p.file("a b.txt", "a\n猫\nc\nd\ne");
    let spec = r#"[["read","a b.txt","3-5"],["read","a b.txt","1-3"],["read","a b.txt","8"],["read","a b.txt","3-5"]]"#;
    for mode in [vec![], vec!["--json"], vec!["--raw"], vec!["-d"]] {
        let mut args = mode.clone();
        args.push("batch");
        let batch = p.input(&args, spec, 1);
        let mut args = mode;
        args.extend(["slice", "a b.txt", "3-5", "1-3", "8", "3-5"]);
        assert_eq!(p.run(&args, 1), batch);
    }
    let mut file = b"1\n2\n".to_vec();
    file.extend(vec![b'x'; 530000]);
    file.extend(b"\n\xff");
    fs::write(p.0.path().join("work/big"), file).unwrap();
    let r = json(&p.run(&["slice", "big", "2", "1-2", "4", "--json"], 1));
    assert_eq!(r["items"][0]["code"], 0);
    assert_eq!(r["items"][1]["text"], "1 | 1\n2 | 2");
    assert_eq!(r["items"][2]["code"], 2);
    let mut args = vec!["slice", "big"];
    args.extend(["1"; 65]);
    assert!(p.run(&args, 2).contains("1–64"));
}

#[test]
fn locate_keeps_candidates_and_reports_damaged_syntax() {
    let p = Project::new();
    p.file(
        "a.ts",
        "class First {\n  run() { return 41; }\n}\nclass Second {\n  run() { return 42; }\n}\n",
    );
    p.file("b.ts", "export function run() {\n");
    let text = p.run(&["locate", "run", "a.ts"], 0);
    assert!(
        text.contains("a.ts:2-2 First.run")
            && text.contains("a.ts:5-5 Second.run")
            && !text.contains("return"),
        "{text}"
    );
    let out = json(&p.run(&["--json", "locate", "run"], 0));
    assert_eq!(out["truncated"], true);
    assert!(out["text"].as_str().unwrap().contains("syntax errors"));
    let batch=json(&p.input(&["--json","batch"],r#"[["locate","Second.run","a.ts"],["read","a.ts","-s","run"],["read","a.ts","-s","First.run"],["read","a.ts","1"],["read","b.ts","-s","run"],["locate","run","b.ts"]]"#,1));
    let items = batch["items"].as_array().unwrap();
    assert!(items[0]["text"].as_str().unwrap().contains("Second.run"));
    assert!(items[1]["text"].as_str().unwrap().contains("ambiguous"));
    assert!(items[2]["text"].as_str().unwrap().contains("return 41"));
    assert_eq!(items[3]["code"], 0);
    assert_eq!(items[4]["code"], 2);
    assert_eq!(items[5]["truncated"], true);
    assert!(
        p.run(&["locate", "missing", "a.ts"], 0)
            .contains("No matches")
    );
}

#[test]
fn map_preserves_late_read_errors() {
    let p = Project::new();
    for i in 0..45 {
        p.file(
            &format!("m{i:02}.ts"),
            "export function anything() {return 1}\n",
        );
    }
    let short = p.run(&["-b", "256", "map"], 0);
    assert!(short.contains("truncated"));
    fs::write(p.0.path().join("work/zzz.ts"), b"\xff").unwrap();
    assert!(p.run(&["-b", "256", "map"], 2).contains("zzz.ts"));
}

#[test]
fn affected_recognizes_actual_case_and_compound_imports() {
    let p = Project::new();
    p.file("unit.ts", "export const x=1");
    p.file("unit.test.ts", "import { x } from './unit.js';");
    p.file("spin.py", "def example(): pass");
    p.file("tests/test_main.py", "import config as conf, spin as s\n");
    let result = p.run(&["affected", "--tests", "spin.py"], 0);
    assert!(result.contains("tests/test_main.py:1"), "{result}");
    assert_eq!(
        p.run(&["affected", "--paths-only", "--tests", "spin.py"], 0),
        "tests/test_main.py\n"
    );
    assert_eq!(
        p.run(&["affected", "--paths-only", "spin.py"], 0),
        "spin.py\ntests/test_main.py\n"
    );
    let alt = p.0.path().join("work/Unit.ts");
    if alt.exists() {
        let result = p.run(&["affected", "--tests", "Unit.ts"], 0);
        assert!(result.contains("unit.test.ts"), "{result}");
    } else {
        p.file("Unit.ts", "export const x=2");
        assert!(
            !p.run(&["affected", "--tests", "Unit.ts"], 0)
                .contains("unit.test.ts")
        );
    }
}

#[test]
fn focused_patch_excludes_untracked_bodies_and_other_hunks() {
    let p = Project::new();
    let git = |args: &[&str]| {
        check(
            Command::new("git")
                .current_dir(p.0.path().join("work"))
                .args(args)
                .output()
                .unwrap(),
            0,
        )
    };
    git(&["init", "-q"]);
    p.file("a file.txt", "first stage\n");
    p.file("other", "second stage\n");
    git(&["add", "--", "a file.txt", "other"]);
    p.file("a file.txt", "first edited\n");
    p.file("other", "second edited\n");
    p.file("unknown.txt", "never include this body");
    let plain = p.run(&["review"], 0);
    assert!(!plain.contains("first stage"));
    let full = p.run(&["review", "--patch"], 0);
    assert!(
        full.contains("second edited")
            && full.contains("first stage")
            && !full.contains("never include"),
        "{full}"
    );
    let patch = json(&p.run(&["--json", "review", "--patch", "a file.txt"], 0));
    let items = &patch["items"];
    assert!(items[0]["text"].as_str().unwrap().contains("unknown.txt"));
    assert_eq!(items[1]["op"], "staged");
    assert_eq!(items[2]["op"], "unstaged");
    assert!(items[1]["text"].as_str().unwrap().contains("+first stage"));
    assert!(items[2]["text"].as_str().unwrap().contains("+first edited"));
    assert!(
        !patch.to_string().contains("second edited")
            && !patch.to_string().contains("never include")
    );
    p.run(
        &[
            "codex",
            "--dry-run",
            "review",
            "--with",
            "review",
            "--patch",
        ],
        2,
    );
}

#[test]
fn multi_refs_uses_one_session_and_retains_partial_results() {
    let p = Project::new();
    p.file(
        "file.ts",
        "export function first() {}\nexport function next() {}\n\"  😊abc\";\n",
    );
    p.file("server.cjs", include_str!("lsp.cjs"));
    let query = |mode: &str, args: &[&str], code: i32| {
        p.file("server.log", "");
        let arg = format!("--server-arg={mode}");
        let mut req = vec![
            "--json",
            "refs",
            "file.ts",
            "first",
            "--server",
            "node",
            "--server-arg=server.cjs",
            &arg,
            "-t",
            "1",
        ];
        req.extend(args);
        let value = json(&p.run(&req, code));
        let trace = fs::read_to_string(p.0.path().join("work/server.log")).unwrap();
        assert_eq!(
            trace.lines().filter(|line| *line == "initialize").count(),
            1
        );
        assert_eq!(trace.matches("didOpen").count(), 1);
        check(Command::new("node").current_dir(p.0.path().join("work")).args(["-e",r#"const pid=Number(require('fs').readFileSync("server.pid"));try{process.kill(pid,0);process.exit(1)}catch(e){if(e.code!=="ESRCH")throw e}"#]).output().unwrap(),0);
        (value, trace)
    };
    let (ok, trace) = query(
        "linger",
        &[
            "--also", "missing", "--also", "next", "--also", "1:17", "--also", "3:6", "--also",
            "3:5",
        ],
        1,
    );
    assert_eq!(
        trace.matches("textDocument/references").count(),
        3,
        "{trace}"
    );
    assert!(
        trace.contains("2:5") && trace.contains("shutdown"),
        "{trace}"
    );
    let rows = ok["items"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|i| i["code"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [0, 2, 0, 0, 0, 2]
    );
    assert!(rows[0]["text"].as_str().unwrap().contains("file.ts:1:17"));
    assert!(rows[2]["text"].as_str().unwrap().contains("file.ts:2:17"));
    assert!(rows[5]["text"].as_str().unwrap().contains("UTF-16"));
    let (stalled, _) = query("stall", &["--also", "next"], 1);
    assert_eq!(stalled["items"][0]["code"], 0);
    assert!(
        stalled["items"][1]["text"]
            .as_str()
            .unwrap()
            .contains("timed out")
    );
    let (rejected, _) = query("reject", &["--also", "next", "--also", "3:6"], 1);
    assert_eq!(rejected["items"][2]["code"], 0);
    assert!(
        rejected["items"][1]["text"]
            .as_str()
            .unwrap()
            .contains("unsupported lookup")
    );
    let (early, _) = query("exit", &[], 2);
    assert!(early["text"].as_str().unwrap().contains("exited"));
    let (valid, _) = query("linger", &[], 0);
    assert!(valid["text"].as_str().unwrap().contains("file.ts:1:17"));
    p.file(
        "file.ts",
        "export function first() { return 1337 }\nexport function next() {}\n",
    );
    let (changed, _) = query("ok", &["--callers", "--also", "next"], 0);
    assert!(
        changed["items"][0]["text"]
            .as_str()
            .unwrap()
            .contains("1337")
    );
    assert!(
        changed["items"][1]["text"]
            .as_str()
            .unwrap()
            .contains("invoke")
    );
    let unavailable = json(&p.run(
        &[
            "--json",
            "refs",
            "file.ts",
            "first",
            "--also",
            "missing",
            "--server",
            "ye-no-such-server-xyz",
        ],
        1,
    ));
    assert!(
        unavailable["items"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unavailable")
    );
    assert!(
        unavailable["items"][1]["text"]
            .as_str()
            .unwrap()
            .contains("not found")
    );
}

#[test]
fn explicit_file_resolution_and_lexical_deletions() {
    let p = Project::new();
    p.file("unit.ts", "export const value=0");
    p.file("unit.test.ts", "import { value } from './unit'");
    p.file("checks.json", r#"[["git","init"]]"#);
    for request in [
        "Which tests import unit.ts and other/unit.ts?",
        "Which tests import unit.ts and unit.ts.bak?",
        "Which tests import unit.ts and ./missing.ts?",
    ] {
        assert_eq!(
            p.run(&["codex", "--dry-run", request], 0).trim(),
            "ye brief",
            "{request}"
        );
    }
    let plan = p.run(
        &[
            "codex",
            "--dry-run",
            "--trust-project",
            "Run all checks in ./checks.json.",
        ],
        0,
    );
    assert_eq!(plan.trim(), "ye verify --file checks.json");
    let path = p.0.path().join("work/unit.ts");
    fs::remove_file(&path).unwrap();
    for target in ["unit.ts", path.to_str().unwrap()] {
        let result = p.run(&["affected", "--tests", target], 0);
        assert!(result.contains("unit.test.ts"), "{result}");
    }
}

#[test]
fn map_clipping_does_not_depend_on_later_chunks() {
    let p = Project::new();
    p.file(
        "src/a.ts",
        &(0..32)
            .map(|i| format!("export function task{i}() {{return {i};}}\n"))
            .collect::<String>(),
    );
    let before = p.run(&["--json", "-b", "256", "map", "src/a.ts"], 0);
    for i in 0..50 {
        p.file(&format!("src/z{i}.ts"), "export function tail() {}\n");
    }
    let after = p.run(&["--json", "-b", "256", "map", "src"], 0);
    assert_eq!(before, after);
    assert_eq!(json(&after)["truncated"], true);
}
