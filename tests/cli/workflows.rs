use super::{Project, check, json};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

fn native(p: &Project) -> Command {
    let mut cmd = p.cmd();
    cmd.env("PATH", p.0.path().join("empty"))
        .env_remove("YE_SESSION_HOME")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn run(p: &Project, args: &[&str], code: i32) -> String {
    check(native(p).args(args).output().unwrap(), code)
}

fn append(p: &Project, path: &str, value: &str) {
    let mut f = OpenOptions::new()
        .append(true)
        .open(p.0.path().join("work").join(path))
        .unwrap();
    f.write_all(value.as_bytes()).unwrap();
}

#[test]
fn logs_select_events_failures_and_fields_without_noise() {
    let p = Project::new();
    let input = concat!(
        "{\"event\":\"tick\",\"error\":null}\n",
        "run_start {\"state\":\"running\",\"step\":1}\n",
        "{\"event\":\"progress\",\"state\":\"running\",\"step\":2}\n",
        "{\"event\":\"error\",\"message\":\"compile failed\",\"meta\":{\"id\":14}}\r\n",
        "run_end {\"state\":\"failed\",\"exitCode\":4}\n"
    );
    p.file("job.log", input);
    let out = run(&p, &["logs", "job.log", "--changes"], 0);
    assert!(
        out.contains("run_start") && out.contains("compile failed") && out.contains("run_end"),
        "{out}"
    );
    assert!(!out.contains("progress") && !out.contains("tick"), "{out}");
    let out = run(
        &p,
        &[
            "logs",
            "job.log",
            "--event",
            "error",
            "--fields",
            "meta.id,message",
        ],
        0,
    );
    assert!(
        out.contains("meta.id=14 message=compile failed") && !out.contains("exitCode"),
        "{out}"
    );
    let out = run(&p, &["--raw", "logs", "job.log", "--errors"], 0);
    assert_eq!(out, &input[input.find("{\"event\":\"error\"").unwrap()..]);
    assert_eq!(
        run(
            &p,
            &[
                "--raw", "logs", "job.log", "--match", "RUN_", "-i", "-n", "1"
            ],
            0
        ),
        "run_end {\"state\":\"failed\",\"exitCode\":4}\n"
    );
}

#[test]
fn logs_advance_only_complete_records_and_reset_on_replace_or_truncation() {
    let p = Project::new();
    let args = ["--raw", "logs", "events.log", "--new"];
    p.file("events.log", "first\nsec");
    assert_eq!(run(&p, &args, 0), "first\n");
    assert_eq!(run(&p, &args, 0), "");
    append(&p, "events.log", "ond\n");
    assert_eq!(run(&p, &args, 0), "second\n");
    p.file("events.log", "x\n");
    assert_eq!(run(&p, &args, 0), "x\n");
    let dir = p.0.path().join("work");
    fs::rename(dir.join("events.log"), dir.join("events.old")).unwrap();
    p.file("events.log", "x\nanother\n");
    assert_eq!(run(&p, &args, 0), "x\nanother\n");
    run(&p, &["--no-store", "logs", "events.log", "--new"], 2);
}

#[test]
fn watch_rejects_stale_completion_and_honors_exit_code() {
    let p = Project::new();
    p.file(
        "job.log",
        "run_end {\"success\":true}\nrun_start {\"state\":\"running\"}\n{\"event\":\"run_end\",",
    );
    let mut watcher = native(&p)
        .args(["watch", "job.log", "-t", "6"])
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(200));
    assert!(watcher.try_wait().unwrap().is_none());
    append(&p, "job.log", "\"success\":false,\"exitCode\":7}\n");
    let out = check(watcher.wait_with_output().unwrap(), 7);
    assert!(out.contains("exitCode=7"), "{out}");
    run(
        &p,
        &[
            "watch", "job.log", "--until", "missing", "--fail", "false", "-t", "2",
        ],
        1,
    );
    run(
        &p,
        &[
            "watch",
            "job.log",
            "--from-end",
            "--until",
            "run_end",
            "-t",
            "1",
        ],
        124,
    );
}

#[test]
fn watch_handles_creation_and_literal_matches() {
    let p = Project::new();
    let w = native(&p)
        .args(["watch", "new.log", "-iF", "--until", "Ready[1]", "-t", "5"])
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(150));
    p.file("new.log", "ready1\nREADY[1]\n");
    let out = check(w.wait_with_output().unwrap(), 0);
    assert!(out.contains("READY[1]") && !out.contains("ready1"), "{out}");
    run(&p, &["watch", "new.log", "--exists"], 0);
    p.file("new.log", "run_end {\"state\":\"error\"}\n");
    run(
        &p,
        &["watch", "new.log", "--until", "run_end", "-t", "1"],
        1,
    );
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn watch_process_waits_for_exit() {
    let p = Project::new();
    let mut sleeper = native(&p).args(["sleep", "0.8"]).spawn().unwrap();
    let pid = sleeper.id().to_string();
    let out = run(&p, &["watch", "--pid", &pid, "-t", "5"], 0);
    assert!(out.contains(&pid) && out.contains("exited"), "{out}");
    assert!(sleeper.wait().unwrap().success());
}

fn sources(p: &Project) {
    p.file("a.ts", "export const a: number = 1;\n");
    p.file(
        "b.ts",
        "import {a} from './a';\nexport const b: number = a;\n",
    );
    p.file(
        "c.ts",
        "import {b} from './b';\nexport const c: number = b;\n",
    );
    p.file("d.ts", "export const d: number = 1;\n");
}

#[test]
fn check_compact_output_keeps_diagnostics_and_expanded_modes_keep_stats() {
    let p = Project::new();
    p.file("a.ts", "export const a: number = 1;\n");
    assert_eq!(run(&p, &["check"], 0), "ok\n");
    assert_eq!(run(&p, &["check"], 0), "ok\n");
    p.file("a.ts", "export const a: number = 'bad';\n");
    let error = run(&p, &["check", "--full"], 2);
    assert!(
        error.starts_with("a.ts:") && error.contains("TS2322"),
        "{error}"
    );
    let raw = run(&p, &["check", "--raw"], 2);
    assert!(
        raw.starts_with("1 error · ") && raw.contains("0 checked"),
        "{raw}"
    );
    assert_eq!(raw.split_once('\n').unwrap().1, error);
    let report = json(&run(&p, &["check", "--json"], 2));
    assert!(report["text"].as_str().unwrap().contains("1 reused"));
    p.file("b.ts", "export const b: number = 'bad';\n");
    let errors = run(&p, &["check"], 2);
    assert!(errors.starts_with("2 errors\n"), "{errors}");
    assert!(
        errors.contains("a.ts:") && errors.contains("b.ts:"),
        "{errors}"
    );
}

#[test]
fn check_preserves_other_errors_and_invalidates_importers_and_globals() {
    let p = Project::new();
    sources(&p);
    let first = run(&p, &["check", "--detail"], 0);
    assert!(first.contains("4 checked"), "{first}");
    let warm = run(&p, &["check", "--detail"], 0);
    assert!(
        warm.contains("0 checked") && warm.contains("0 parsed"),
        "{warm}"
    );
    p.file("a.ts", "export const a: number = 'bad';\n");
    let out = run(&p, &["check", "--detail"], 2);
    assert!(
        out.contains("3 checked") && out.contains("checked c.ts") && out.contains("TS2322"),
        "{out}"
    );
    p.file("d.ts", "export const d: number = 2;\n");
    let other = run(&p, &["check", "--detail"], 2);
    assert!(
        other.contains("1 checked") && other.contains("TS2322"),
        "{other}"
    );
    p.file("a.ts", "export const a: number = 1;\n");
    run(&p, &["check"], 0);
    p.file("d.ts", "const d: number = 2;\n");
    assert!(run(&p, &["check", "--detail"], 0).contains("4 checked"));
    assert!(run(&p, &["check", "--full", "--detail"], 0).contains("4 checked"));
    assert!(run(&p, &["--no-store", "check", "--detail"], 0).contains("4 checked"));
}

#[test]
fn check_tracks_changed_types_across_file_boundaries() {
    let p = Project::new();
    sources(&p);
    run(&p, &["check"], 0);
    p.file("a.ts", "export const a: string = 'changed';\n");
    let changed = run(&p, &["check"], 2);
    assert!(
        changed.contains("b.ts:") && changed.contains("TS2322"),
        "{changed}"
    );
    let full = run(&p, &["check", "--full"], 2);
    assert_eq!(changed, full);
}

#[test]
fn check_resolves_project_aliases_and_tracks_inherited_options() {
    let p = Project::new();
    p.file("base.json",r#"{"compilerOptions":{"strict":true,"paths":{"model":["./src/model.ts"]},"skipLibCheck":true}}"#);
    p.file(
        "tsconfig.json",
        r#"{"extends":"./base.json","include":["src/**/*.ts"]}"#,
    );
    p.file("src/model.ts", "export const value = 1;\n");
    p.file(
        "src/use.ts",
        "import {value} from 'model'; export const result: number = value;\n",
    );
    p.file(
        "src/other.ts",
        "export const ids = new Set<number>([1,2]);\n",
    );
    run(&p, &["check"], 0);
    p.file("src/model.ts", "export const value = 'changed';\n");
    let errors = run(&p, &["check", "--detail"], 2);
    assert!(
        errors.contains("2 checked") && errors.contains("src/use.ts:") && errors.contains("TS2322"),
        "{errors}"
    );
    p.file(
        "base.json",
        r#"{"compilerOptions":{"strict":true,"skipLibCheck":true}}"#,
    );
    let missing = run(&p, &["check", "--detail"], 2);
    assert!(
        missing.contains("3 checked") && missing.contains("TS2307"),
        "{missing}"
    );
}

#[test]
fn check_rechecks_deferred_errors_after_syntax_repair() {
    let p = Project::new();
    p.file(
        "tsconfig.json",
        r#"{"compilerOptions":{"skipLibCheck":true}}"#,
    );
    p.file("a.ts", "export const a = ;\n");
    p.file("b.ts", "export const b: number = 'error';\n");
    let invalid = run(&p, &["check"], 2);
    assert!(invalid.contains("a.ts:"), "{invalid}");
    p.file("a.ts", "export const a = 0;\n");
    let fixed = run(&p, &["check"], 2);
    assert!(
        fixed.contains("b.ts:") && fixed.contains("TS2322"),
        "{fixed}"
    );
}

#[test]
fn check_loads_many_modules_and_reuses_them_without_external_tools() {
    let p = Project::new();
    p.file("tsconfig.json",r#"{"compilerOptions":{"strict":true,"target":"ES2022","skipLibCheck":true},"include":["src/**/*.ts"]}"#);
    p.file(
        "src/shared.ts",
        "export const ids = new Map<number, string>();\n",
    );
    for i in 0..256 {
        p.file(&format!("src/mod{i}.ts"),"import {ids} from './shared.js'; export const entry: string | undefined = ids.get(1);\n");
    }
    assert!(run(&p, &["check", "--raw"], 0).contains("257 checked"));
    assert!(run(&p, &["check", "--raw"], 0).contains("257 reused"));
    p.file(
        "src/shared.ts",
        "export const ids = new Map<number, boolean>();\n",
    );
    let result = run(&p, &["check", "--raw"], 2);
    assert!(
        result.contains("256 errors")
            && result.contains("257 checked")
            && result.contains("TS2322"),
        "{result}"
    );
    let compact = run(&p, &["check", "-b", "256"], 2);
    assert!(
        compact.starts_with("256 errors\n") && compact.contains("truncated"),
        "{compact}"
    );
}

#[test]
fn check_watch_reparses_only_modified_modules() {
    let p = Project::new();
    sources(&p);
    let mut watcher = native(&p)
        .args(["check", "--watch", "--max-runs", "2", "-t", "8"])
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(watcher.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("4 checked"), "{line}");
    p.file("a.ts", "export const a: number = 'oops';\n");
    line.clear();
    reader.read_line(&mut line).unwrap();
    assert!(
        line.contains("3 checked") && line.contains("1 parsed"),
        "{line}"
    );
    assert_eq!(watcher.wait().unwrap().code(), Some(2));
}

#[test]
fn named_tasks_accept_literal_and_numeric_parameters() {
    let p = Project::new();
    p.file("a file;no.txt", "one\ntwo\nthree\n");
    run(
        &p,
        &[
            "task", "save", "latest", "--", "filter", "{1}", "--tail", "{2}",
        ],
        0,
    );
    assert!(run(&p, &["task", "list"], 0).contains("latest"));
    assert!(run(&p, &["task", "show", "latest"], 0).contains("{2}"));
    let out = run(&p, &["task", "latest", "a file;no.txt", "2"], 0);
    assert!(
        out.contains("two") && out.contains("three") && !out.contains("one"),
        "{out}"
    );
    run(&p, &["task", "run", "latest", "file"], 2);
    run(&p, &["task", "remove", "latest"], 0);
    run(&p, &["task", "latest"], 2);
}

#[test]
fn task_prevalidates_every_step_and_rejects_external_execution() {
    let p = Project::new();
    p.file("ye.tasks.json",r#"{"bad":[["mkdir","side_effect"],["run","--","cmd"]],"spawn":["Start-Process","cmd"],"nested":["task","bad"],"mutate":["mkdir","side_effect"]}"#);
    for name in ["bad", "spawn", "nested"] {
        run(&p, &["task", name], 2);
    }
    run(&p, &["task", "--parallel", "mutate"], 2);
    run(&p, &["task", "save", "external", "--", "verify"], 2);
    assert!(!p.0.path().join("work/side_effect").exists());
}

#[test]
fn independent_checks_overlap_preserve_order_and_stop_after_failed_groups() {
    let p = Project::new();
    let child = super::YE;
    let checks = serde_json::json!([
        [child, "watch", "ready", "--exists", "-t", "5"],
        [child, "append", "ready", "yes"],
        [child, "cat", "missing"],
        [child, "echo", "fourth"],
        [child, "append", "late", "sentinel"]
    ]);
    p.file("checks.json", &checks.to_string());
    let work = p.0.path().join("work");
    let args = ["-f", "checks.json", "-j", "2"];
    let plan = p.run(&[&["build", "--plan"][..], &args].concat(), 0);
    assert!(plan.contains("groups of 2"), "{plan}");
    assert!(!work.join("ready").exists());
    let result = json(&p.run(&[&["--json", "build"][..], &args].concat(), 1));
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 4, "{result}");
    assert!(items[0]["text"].as_str().unwrap().contains("ready"));
    assert_eq!(items[0]["code"], 0);
    assert_eq!(items[1]["code"], 0);
    assert_eq!(items[2]["code"], 1);
    assert!(items[3]["text"].as_str().unwrap().contains("fourth"));
    assert!(!work.join("late").exists());
    let result = p.run(&[&["verify"][..], &args].concat(), 1);
    assert!(result.contains("step 5/5"), "{result}");
    assert!(work.join("late").is_file());
    p.run(&["verify", "--jobs", "2"], 2);
    p.run(&["--raw", "build", "-f", "checks.json", "-j", "2"], 2);
}

#[test]
fn task_runs_readers_in_order_and_stops_after_an_error() {
    let p = Project::new();
    p.file("plan.json", r#"[["echo","first"],["echo","second"]]"#);
    run(&p, &["task", "save", "report", "--steps", "plan.json"], 0);
    let out = run(&p, &["task", "--parallel", "report"], 0);
    assert!(out.find("first").unwrap() < out.find("second").unwrap());
    let result = json(&run(&p, &["--json", "task", "report"], 0));
    assert_eq!(result["items"].as_array().unwrap().len(), 2);
    p.file(
        "stops.json",
        r#"{"fail":[["logs","missing.log"],["echo","never"]]}"#,
    );
    let out = run(&p, &["task", "-f", "stops.json", "fail"], 2);
    assert!(!out.contains("never"), "{out}");
}

#[test]
fn tight_limits_retain_late_filtered_errors_and_bound_task_metadata() {
    let p = Project::new();
    p.file(
        "trace.log",
        &format!(
            "{}ERROR: fell behind\n{}complete\n",
            "waiting\n".repeat(14000),
            "remaining\n".repeat(40)
        ),
    );
    let result = run(&p, &["-b", "256", "filter", "trace.log"], 0);
    assert!(
        result.chars().count() <= 256
            && result.contains("ERROR: fell behind")
            && result.contains("complete"),
        "{result}"
    );
    let plan = serde_json::json!({"group":vec![["echo","tick"];12]});
    p.file("ye.tasks.json", &plan.to_string());
    let out = run(&p, &["--store", "-b", "256", "--json", "task", "group"], 0);
    let doc = json(&out);
    assert!(
        out.chars().count() <= 256 && doc["truncated"] == true,
        "{out}"
    );
    let replay = run(&p, &["errors", doc["run"].as_str().unwrap(), "--raw"], 0);
    assert_eq!(replay.lines().count(), 12);
}

#[test]
fn compact_short_logs_count_exact_repeats_and_preserve_interruptions() {
    let p = Project::new();
    let block = "poll α\nwait 30ms\n";
    let log = format!(
        "start\n{}ERROR: retry 12\n{}end\n",
        block.repeat(12),
        block.repeat(9)
    );
    p.file("short.log", &log);
    let text = run(&p, &["compact", "short.log"], 0);
    assert!(text.starts_with("start\n[next 2 lines ×12]\npoll α\nwait 30ms\nERROR: retry 12\n[next 2 lines ×9]\npoll α\nwait 30ms\nend\n"));
    assert!(text.len() < log.len() / 2);
    for args in [
        &["--raw", "compact", "short.log"][..],
        &["--detail", "compact", "short.log"],
        &["--store", "compact", "short.log"],
        &["compact", "short.log", "-b", "1200"],
    ] {
        assert_eq!(run(&p, args, 0).trim_end(), log.trim_end());
    }
    let report = json(&run(&p, &["--json", "compact", "short.log"], 0));
    assert_eq!(report["truncated"], false);
    assert_eq!(report["text"].as_str().unwrap().trim_end(), log.trim_end());
    p.file("small.log", "a\nb\nb\nc\n");
    assert_eq!(
        run(&p, &["compact", "small.log"], 0).trim_end(),
        "a\nb\nb\nc"
    );
}

#[test]
fn compact_counts_wider_blocks_only_when_each_line_matches() {
    let p = Project::new();
    let block = "connect\nresolve\nopen\nsend\nwait\nretry\n";
    let log = format!(
        "start\n{}connect\nresolve\nopen\nsend\nwait\nfailed\n{}end\n",
        block.repeat(80),
        block.repeat(90)
    );
    p.file("wide.log", &log);
    let text = run(&p, &["compact", "wide.log"], 0);
    assert!(text.contains(&format!("[next 6 lines ×80]\n{block}connect\nresolve\nopen\nsend\nwait\nfailed\n[next 6 lines ×90]\n{block}end")), "{text}");
    assert!(!text.contains("truncated"));
    assert_eq!(run(&p, &["--raw", "compact", "wide.log"], 0), log);
}

#[test]
fn compact_keeps_late_single_line_failures_and_collapses_repeats() {
    let p = Project::new();
    p.file(
        "long.txt",
        &format!("{} ERROR: bad name 🎧", "a".repeat(5800)),
    );
    let late = run(&p, &["-b", "256", "compact", "long.txt"], 0);
    assert!(
        late.contains("ERROR: bad name 🎧") && late.chars().count() <= 256,
        "{late}"
    );
    p.file("repeat.txt", &format!("{}done\n", "waiting\n".repeat(2000)));
    let out = run(&p, &["compact", "repeat.txt"], 0);
    assert!(
        out.contains("waiting ×2000") && out.contains("done"),
        "{out}"
    );
}

#[test]
fn compact_keeps_failure_and_completion_and_replays_original_bytes() {
    let p = Project::new();
    let input = format!(
        "start\r\n{}ERROR: wanted a number\r\n{}run_end status=failed\r\n",
        "noise\r\n".repeat(600),
        "tick\r\n".repeat(700)
    );
    p.file("debug.log", &input);
    for args in [
        ["--store", "compact", "debug.log"],
        ["--store", "cat", "debug.log"],
    ] {
        let out = run(&p, &args, 0);
        assert!(
            out.chars().count() <= 1200 && out.contains("ERROR: wanted") && out.contains("run_end"),
            "{out}"
        );
        let id = out
            .split("ye errors ")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap();
        assert_eq!(run(&p, &["errors", id, "--raw"], 0), input);
    }
    let out = run(&p, &["--no-store", "-b", "256", "adaptive", "debug.log"], 0);
    assert!(
        out.chars().count() <= 256
            && out.contains("no replay saved")
            && out.contains("repeats counted")
            && !out.contains("--raw")
            && out.contains("ERROR: wanted"),
        "{out}"
    );
    assert_eq!(run(&p, &["--raw", "compact", "debug.log"], 0), input);
    let result = run(&p, &["--json", "compact", "debug.log"], 0);
    assert!(
        result.chars().count() <= 1200 && json(&result)["truncated"] == true,
        "{result}"
    );
}
#[test]
fn diagnostic_locations_use_one_based_lines_and_utf16_columns_including_cache_hits() {
    let p = Project::new();
    for (prefix, expected) in [
        ("export const tax: number = 1;\n", "2:14"),
        ("export const longerTax: number = 1;\r\n\r\n", "3:14"),
        ("export const label = '🦉雪';\n", "2:14"),
        ("'🦉'; ", "1:20"),
        ("\u{2028}", "2:14"),
    ] {
        p.file(
            "invalid.ts",
            &format!("{prefix}export const result: number = 'invalid';\n"),
        );
        for args in [
            &["check", "--full", "invalid.ts"][..],
            &["check", "invalid.ts"][..],
            &["check", "--detail", "invalid.ts"][..],
        ] {
            let text = p.run(args, 2);
            assert!(
                text.contains(&format!("invalid.ts:{expected} TS2322")),
                "{text}"
            );
        }
    }
}
