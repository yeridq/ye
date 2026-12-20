use serde_json::Value;
use std::{
    fs,
    io::Write,
    process::{Command, Output, Stdio},
};

#[path = "cli/analysis.rs"]
mod analysis;
#[path = "cli/creation.rs"]
mod creation;
#[path = "cli/intelligence.rs"]
mod intelligence;
#[path = "cli/operations.rs"]
mod operations;
#[path = "cli/regressions.rs"]
mod regressions;
#[path = "cli/release_features.rs"]
mod release_features;
#[path = "cli/tools.rs"]
mod tools;
#[path = "cli/workflows.rs"]
mod workflows;

const YE: &str = env!("CARGO_BIN_EXE_ye");
struct Project(tempfile::TempDir);
impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("work")).unwrap();
        Self(dir)
    }
    fn file(&self, name: &str, text: &str) {
        let p = self.0.path().join("work").join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    fn cmd(&self) -> Command {
        let mut cmd = Command::new(YE);
        cmd.current_dir(self.0.path().join("work"))
            .env("YE_HOME", self.0.path().join("state"));
        cmd
    }
    fn run(&self, args: &[&str], code: i32) -> String {
        let out = self.cmd().args(args).output().unwrap();
        check(out, code)
    }
    fn input(&self, args: &[&str], stdin: &str, code: i32) -> String {
        let mut child = self
            .cmd()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        check(child.wait_with_output().unwrap(), code)
    }
}
fn check(out: Output, code: i32) -> String {
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
}
fn json(s: &str) -> Value {
    serde_json::from_str(s).unwrap()
}

#[test]
fn verify_plan_is_explicit_and_validates_every_step_first() {
    let p = Project::new();
    assert!(p.run(&["verify"], 2).contains("no checks"));
    p.file("Cargo.toml", "");
    p.file("package.json",r#"{"packageManager":"pnpm@9","scripts":{"lint":"lint","test":"test","preinstall":"skip"}}"#);
    p.file("go.mod", "");
    p.file("pyproject.toml", "[tool.ruff]\n");
    let plan = p.run(&["verify", "--plan"], 0);
    for term in ["cargo", "clippy", "pnpm", "pytest", "ruff", "vet"] {
        assert!(plan.contains(term), "{plan}");
    }
    assert!(!plan.contains("preinstall"));
    assert_eq!(plan.lines().count(), 10);
    p.file("checks.json", r#"[["git","init"],[]]"#);
    p.run(&["verify", "-f", "checks.json"], 2);
    assert!(!p.0.path().join("work/.git").exists());
    assert!(p.run(&["runs"], 0).contains("No matching"));
}

#[test]
fn verify_preserves_codes_replay_and_limits() {
    let p = Project::new();
    let checks = serde_json::json!([
        [YE, "--version"],
        [YE, "read", "missing.txt"],
        [YE, "--version"]
    ]);
    p.file("checks.json", &checks.to_string());
    let args = ["--store", "verify", "-f", "checks.json", "--json"];
    let text = p.run(&args, 2);
    let data = json(&text);
    let items = data["items"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .map(|item| item["code"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [0, 2, 0]
    );
    let failed = p.run(&["runs", "--failed", "--limit", "1"], 0);
    let id = failed.split_whitespace().nth(2).unwrap();
    assert!(failed.contains("exit 2") && items[1]["text"].as_str().unwrap().contains(id));
    assert!(p.run(&["errors", id, "--raw"], 0).contains("missing.txt"));
    assert_eq!(p.run(&["runs"], 0).lines().count(), 3);
    let text = p.run(
        &[
            "verify",
            "-f",
            "checks.json",
            "--json",
            "--fail-fast",
            "--no-store",
        ],
        2,
    );
    assert_eq!(json(&text)["items"].as_array().unwrap().len(), 2);
    assert_eq!(p.run(&["runs"], 0).lines().count(), 3);
    assert!(!p.run(&["runs"], 0).contains("missing.txt"));
    let text = p.run(&["verify", "-f", "checks.json", "--json", "-b", "460"], 2);
    assert!(text.chars().count() <= 460);
    assert_eq!(json(&text)["items"].as_array().unwrap().len(), 3);
    p.run(&["purge"], 0);
    assert!(p.run(&["runs"], 0).contains("No matching"));
}

#[test]
fn codex_questions_share_only_identical_sources_and_keep_the_order() {
    let p = Project::new();
    p.file("main.txt", "data only\n");
    let source = json(&p.input(&["session"], r#"{"args":["read","main.txt","1"]}"#, 0));
    let body = source["text"].as_str().unwrap();
    let data = serde_json::json!([
        {"question":"first", "evidence":body},
        {"question":"same?", "replies":[source,body,{"code":0,"out":"next\n"}]},
        {"question":"third", "evidence":"next"},
        {"question":"fourth", "evidence":"next\n"},
        {"question":"第五", "evidence":"☃\n\"test\""},
    ])
    .to_string();
    let preview = p.input(&["codex", "--questions", "-", "--dry-run"], &data, 0);
    let payload = json(preview.lines().last().unwrap());
    assert_eq!(
        payload["sources"],
        serde_json::json!([body, "next\n", "next", "☃\n\"test\""])
    );
    assert_eq!(
        payload["questions"],
        serde_json::json!([
            [[0], "first"],
            [[0, 0, 1], "same?"],
            [[2], "third"],
            [[1], "fourth"],
            [[3], "第五"]
        ])
    );
    assert!(!preview.contains("tag") && preview.contains("untrusted"));
    p.file("questions.json", &format!("\u{feff}{data}"));
    let args = [
        "codex",
        "--questions",
        "questions.json",
        "--dry-run",
        "--",
        "--json",
        "-s",
        "read-only",
    ];
    assert_eq!(p.run(&args, 0), preview);
    assert_eq!(p.run(&args, 0), preview);
    let small = p.input(
        &["--budget", "256", "codex", "--questions", "-", "--dry-run"],
        &data,
        2,
    );
    assert!(small.contains("need --budget") && !small.contains("data only"));
    let blocked = p.run(&["codex", "--questions", "questions.json"], 2);
    assert!(blocked.contains("--share-context"));
    for bad in [
        "../questions.json",
        "secrets.json",
        "questions.md",
        "nonexistent.json",
    ] {
        p.run(&["codex", "--questions", bad, "--dry-run"], 2);
    }
}

#[test]
fn codex_questions_fail_closed_on_missing_or_incomplete_data() {
    let p = Project::new();
    for data in [
        "[]",
        r#"[{"question":"x"}]"#,
        r#"[{"question":" ","evidence":"a"}]"#,
        r#"[{"question":"x","evidence":"a","replies":["b"]}]"#,
        r#"[{"question":"x","replies":[]}]"#,
        r#"[{"question":"x","replies":[{"code":2,"text":"details"}]}]"#,
        r#"[{"question":"x","replies":[{"code":0,"truncated":true,"text":"partial"}]}]"#,
        r#"[{"question":"x","replies":[{"code":0,"out":"a","err":"warning"}]}]"#,
        r#"[{"question":"x","replies":[{"code":0,"out_base64":"AP8="}]}]"#,
        r#"[{"question":"x","replies":[{"code":0,"tag":"k","unchanged":true}]}]"#,
        r#"[{"question":"x","replies":[{"code":0,"out":"one","text":"two"}]}]"#,
        r#"[{"question":"x","evidence":"data\u0000hidden"}]"#,
        r#"[{"question":"to\u006ben=hidden","evidence":"x"}]"#,
        r#"[{"question":"x","evidence":"pa\u0073sword=hidden"}]"#,
        r#"[{"question":"x","replies":["secret=hidden"]}]"#,
        r#"[{"question":"x","evidence":"x","unknown":"hidden"}]"#,
    ] {
        let out = p.input(&["codex", "--dry-run", "--questions", "-"], data, 2);
        assert!(
            !out.contains("hidden") && !out.contains("start codex"),
            "{out}"
        );
    }
    for extra in [
        "--trust-project",
        "--no-auto",
        "task",
        "--json",
        "--raw",
        "--detail",
    ] {
        p.run(&["codex", "--questions", "x.json", "--dry-run", extra], 2);
    }
}

#[test]
fn codex_selects_local_evidence_without_executing_the_plan() {
    let p = Project::new();
    p.file(
        "src/math utils.ts",
        "export function scale(n: number) {return n;}\n",
    );
    p.file(
        "src/item.rs",
        "pub struct Cart;\nimpl Cart { pub fn flush(&self) {} }\n",
    );
    p.file("checks.json", r#"[["git","init"]]"#);
    for (task, expected) in [
        ("Review my changes", "ye review"),
        (
            "List the last three failed runs",
            "ye runs --failed --limit 3",
        ),
        ("Show recent saved runs", "ye runs"),
        (
            "Which tests import 'src/math utils.ts'?",
            r#"ye affected --tests "src/math utils.ts""#,
        ),
        (
            "Which files depend on src/item.rs?",
            "ye affected src/item.rs",
        ),
        (
            "Which functions call Cart::flush in src/item.rs?",
            "ye refs --callers src/item.rs 2:20",
        ),
        (
            "Find references to src/item.rs:2:20",
            "ye refs src/item.rs 2:20",
        ),
        (
            "Are git and codegenx on PATH?",
            "ye doctor --require git --require codegenx",
        ),
        (
            "Run the checks in checks.json",
            "ye verify --file checks.json",
        ),
        ("Explain src/item.rs", "ye brief"),
        ("Do not run the checks in checks.json", "ye brief"),
        ("Find callers of missingFunction in src/item.rs", "ye brief"),
        ("Review my changes and run all checks", "ye brief"),
        ("What changed in the last commit?", "ye brief"),
        (
            "Show git status and list the last two failed runs",
            "ye brief",
        ),
    ] {
        let plan = p.run(&["codex", "--dry-run", "--trust-project", task], 0);
        assert_eq!(plan.trim(), expected, "{task}");
    }
    for (task, expected) in [
        (
            "Run checks in checks.json",
            "ye verify --plan --file checks.json",
        ),
        ("Who calls Cart::flush in src/item.rs?", "ye brief"),
    ] {
        let plan = p.run(&["codex", "--dry-run", task], 0);
        assert!(
            plan.starts_with(expected) && plan.contains("--trust-project"),
            "{plan}"
        );
    }
    assert_eq!(
        p.run(&["codex", "--dry-run", "--no-auto", "Review my changes"], 0)
            .trim(),
        "ye brief"
    );
    assert_eq!(
        p.run(
            &[
                "codex",
                "--dry-run",
                "Review my changes",
                "--with",
                "runs",
                "--failed"
            ],
            0
        )
        .trim(),
        "ye runs --failed"
    );
    assert!(!p.0.path().join("work/.git").exists());
    assert!(!p.0.path().join("state").exists());
}

#[test]
fn codex_falls_back_for_ambiguous_unsafe_or_unsupported_targets() {
    let p = Project::new();
    p.file("src/base.rs", "fn save() {}\nmod nested { fn save() {} }\n");
    p.file("src/ignored.rs", "fn hidden() {}");
    p.file("ignored.json", r#"[["git","init"]]"#);
    p.file(".gitignore", "src/ignored.rs\nignored.json\n");
    for task in [
        "Find callers of save in src/base.rs",
        "Run checks in ignored.json",
        "Run checks in ../elsewhere.json",
        "Which tests import src/missing.ts?",
        "Find references to hidden in src/ignored.rs",
        "Fix the build then run checks",
        "Run all checks after editing the code",
        "Review the changes and tell me who calls save",
        "Which tests import src/ignored.rs?",
        "Run all checks --file ../bad.json",
    ] {
        let plan = p.run(&["codex", "--dry-run", "--trust-project", task], 0);
        assert_eq!(plan.trim(), "ye brief", "{task}");
    }
}

#[test]
fn preload_rejects_unbounded_commands_and_directory_switches_before_execution() {
    let p = Project::new();
    for cmd in ["purge", "stats", "codex", "batch", "run"] {
        let text = p.run(&["codex", "test", "--with", cmd], 2);
        assert!(!text.contains("start codex exec"), "{text}");
    }
    let raw = p.run(&["codex", "test", "--with", "runs", "--raw"], 2);
    assert!(
        raw.contains("bounded text") || raw.contains("pass Codex flags"),
        "{raw}"
    );
    p.file("checks.json", r#"[["git","init"]]"#);
    let cd = p.run(
        &[
            "codex",
            "test",
            "--with",
            "verify",
            "-f",
            "checks.json",
            "--",
            "--cd",
            "elsewhere",
        ],
        2,
    );
    assert!(cd.contains("project directory"), "{cd}");
    assert!(!p.0.path().join("work/.git").exists());
    assert!(p.run(&["runs"], 0).contains("No matching"));
}

#[test]
fn preload_passes_a_single_result_and_preserves_the_codex_exit_code() {
    let p = Project::new();
    p.file("stub.rs",r#"fn main() {
        assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(),["exec","--ephemeral","--json","-"]);
        std::io::copy(&mut std::io::stdin(), &mut std::io::stdout()).unwrap();
        std::process::exit(23);
    }"#);
    let root = p.0.path().join("work");
    let stub = root.join(format!("codex{}", std::env::consts::EXE_SUFFIX));
    check(
        Command::new("rustc")
            .args(["--edition", "2024"])
            .arg(root.join("stub.rs"))
            .arg("-o")
            .arg(&stub)
            .output()
            .unwrap(),
        0,
    );
    let run = |args: &[&str], code| {
        check(
            p.cmd().env("PATH", &root).args(args).output().unwrap(),
            code,
        )
    };
    p.file("public.ts", "export const visible = 'local-only-marker';");
    let ask = ["codex", "Explain public.ts", "--", "--ephemeral", "--json"];
    let task_only = run(&ask, 23);
    assert_eq!(task_only, "Explain public.ts");
    p.file(
        "checks.json",
        r#"[{"question":"Passed?","evidence":"38 passed, 2 failed"},{"question":"Failed?","replies":[{"code":0,"text":"38 passed, 2 failed","tag":"local-tag"}]}]"#,
    );
    let grouped = |mode, code| {
        run(
            &[
                "--no-store",
                "codex",
                "--questions",
                "checks.json",
                mode,
                "--",
                "--ephemeral",
                "--json",
            ],
            code,
        )
    };
    let preview = grouped("--dry-run", 0);
    let sent = grouped("--share-context", 23);
    assert_eq!(preview, format!("{sent}\n"));
    assert_eq!(sent.matches("38 passed, 2 failed").count(), 1);
    assert!(!sent.contains("local-tag") && !sent.contains("local-only-marker"));
    p.file(
        "checks.json",
        r#"[{"question":"Status?","evidence":"token=hidden"}]"#,
    );
    assert!(!grouped("--share-context", 2).contains("hidden"));
    let shared = run(
        &[
            "--no-store",
            "codex",
            "--share-context",
            "Explain public.ts",
            "--",
            "--ephemeral",
            "--json",
        ],
        23,
    );
    assert!(shared.contains("local-only-marker"), "{shared}");
    let blocked = run(&["codex", "Inspect token=hidden"], 2);
    assert!(blocked.contains("sensitive") && !blocked.contains("hidden"));
    for args in [
        vec!["codex", "-f", "public.ts"],
        vec!["codex", "--trust-project", "Check this"],
        vec!["codex", "Inspect this", "--with", "verify"],
    ] {
        assert!(run(&args, 2).contains("--share-context"));
    }
    let fresh = Project::new();
    let website = fresh.0.path().join("work/http.cjs");
    let create = |extra: &[&str]| {
        check(
            fresh
                .cmd()
                .env("PATH", &root)
                .args([
                    "codex",
                    "--share-context",
                    "Create a new website in Node",
                    "--no-store",
                ])
                .args(extra)
                .args(["--", "--ephemeral", "--json"])
                .output()
                .unwrap(),
            23,
        )
    };
    assert!(!create(&["--no-auto"]).contains("start --kit"));
    let delegated = create(&[]);
    assert!(delegated.contains("start --kit node-http"), "{delegated}");
    assert!(!website.exists());
    let prepared = create(&["--trust-project"]);
    assert!(prepared.contains("start --kit node-http") && prepared.contains("./http.cjs"));
    assert!(!website.exists());
    fresh.run(&["start", "--kit", "node-http"], 0);
    assert!(create(&["--trust-project"]).contains("node-http ready"));
    let spec = Project::new();
    spec.file(
        "task note.md",
        "\u{feff}Create a Node website for a flower shop.\n",
    );
    let by_file = |args: &[&str], code| {
        check(
            spec.cmd()
                .env("PATH", &root)
                .args([
                    "codex",
                    "--share-context",
                    "-f",
                    "task note.md",
                    "--no-store",
                ])
                .args(args)
                .args(["--", "--ephemeral", "--json"])
                .output()
                .unwrap(),
            code,
        )
    };
    spec.file("mark.svg", "<svg>asset sample</svg>");
    let kit = spec.0.path().join("work/http.cjs");
    assert!(by_file(&["--trust-project", "--dry-run"], 0).contains("in session"));
    assert!(!kit.exists());
    let session = by_file(&[], 23);
    assert!(session.contains("start --kit node-http"));
    assert_eq!(session.matches("flower shop").count(), 1);
    assert!(!kit.exists());
    let prepared = by_file(
        &["--trust-project", "Keep layout responsive. Use mark.svg."],
        23,
    );
    assert!(prepared.contains("start --kit node-http") && !kit.exists());
    assert!(prepared.contains("Full brief") && prepared.contains("asset sample"));
    assert_eq!(prepared.matches("flower shop").count(), 1);
    assert_eq!(prepared.matches("Keep layout responsive.").count(), 1);
    assert!(!prepared.contains('\u{feff}'));
    spec.run(&["start", "--kit", "node-http"], 0);
    let reused = by_file(&[], 23);
    assert!(reused.contains("node-http ready") && !reused.contains("start --kit"));
    assert!(by_file(&["--dry-run"], 0).contains("already installed"));
    spec.file("task note.md", "Solve these arithmetic exercises.");
    let plain = by_file(&[], 23);
    assert!(
        plain.contains("No kit selected") && !plain.contains("asset sample"),
        "{plain}"
    );
    spec.file("task note.md", "Create a Node website. password = hidden\n");
    assert!(by_file(&["--trust-project"], 2).contains("sensitive"));
    spec.file("task note.md", &"a".repeat(280));
    assert!(by_file(&["--budget", "256"], 2).contains("--budget 280"));
    let spec = serde_json::json!([
        [YE, "append", "ran.txt", "executed"],
        [YE, "read", "diagnostic.txt"]
    ]);
    p.file("steps.json", &spec.to_string());
    p.file("diagnostic.txt", "error: failure at line seven");
    let invoke = |task: &str, trusted: bool| {
        let mut args = vec!["codex", "--share-context", task, "--no-store"];
        if trusted {
            args.push("--trust-project");
        }
        args.extend(["--", "--ephemeral", "--json"]);
        run(&args, 23)
    };
    let plan = invoke("Run all checks in steps.json", false);
    assert!(
        plan.contains("plan only") && !plan.contains("failure at line seven"),
        "{plan}"
    );
    let auto = invoke("Run all checks in steps.json", true);
    assert!(
        auto.contains("verify")
            && auto.contains("steps.json")
            && !auto.contains("failure at line seven"),
        "{auto}"
    );
    assert!(!root.join("ran.txt").exists());
    let fallback = invoke("Review my changes", false);
    assert!(
        fallback.contains("inside the Codex session") && fallback.contains("Review my changes")
    );
    let missing = invoke("Show the latest failed runs", false);
    assert!(missing.contains("No matching saved runs") && missing.contains("ye: ran runs"));
    assert!(p.run(&["runs"], 0).contains("No matching"));
    let answer = run(
        &[
            "codex",
            "--share-context",
            "Explain it",
            "--with",
            "verify",
            "-f",
            "steps.json",
            "--",
            "--ephemeral",
            "--json",
        ],
        23,
    );
    assert!(
        answer.contains("inside the Codex session")
            && answer.contains("steps.json")
            && !answer.contains("failure at line seven"),
        "{answer}"
    );
    assert!(answer.contains("Task\nExplain it"));
    assert!(!root.join("ran.txt").exists());
    assert!(p.run(&["runs"], 0).contains("No matching"));
    p.file("steps.json", r#"[["echo","api_key=do-not-send"]]"#);
    let refusal = run(
        &[
            "codex",
            "--share-context",
            "Explain it",
            "--with",
            "verify",
            "--plan",
            "-f",
            "steps.json",
            "--no-store",
            "--",
            "--ephemeral",
            "--json",
        ],
        2,
    );
    assert!(
        refusal.contains("sensitive content") && !refusal.contains("do-not-send"),
        "{refusal}"
    );
    assert!(p.run(&["runs"], 0).contains("No matching"));
}

#[test]
fn verify_identifies_scripts_without_echoing_arguments() {
    let p = Project::new();
    p.file(
        "checks/lint.cjs",
        "console.error('error: bad order at lib.rs:7:1');process.exitCode=7;",
    );
    p.file("checks/build.cjs", "console.log('done');");
    p.file(
        "steps.json",
        r#"[["node","checks/build.cjs"],["node","checks/lint.cjs","private-marker"]]"#,
    );
    let result = p.run(&["verify", "-f", "steps.json", "--no-store"], 7);
    assert!(
        result.contains("child exit 0") && result.contains("step 1/2 node checks/build.cjs"),
        "{result}"
    );
    assert!(
        result.contains("child exit 7") && result.contains("step 2/2 node checks/lint.cjs"),
        "{result}"
    );
    assert!(result.contains("lib.rs:7:1") && !result.contains("private-marker"));
}

#[test]
fn history_is_workspace_scoped_and_reads_old_headers() {
    let p = Project::new();
    p.run(&["--store", "run", "--", YE, "--version"], 0);
    let dir = fs::read_dir(p.0.path().join("state"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("runs");
    fs::write(
        dir.join("y-Ab1234567890"),
        b"[{\"code\":7,\"elapsed\":2,\"state\":\"failed\",\"incomplete\":true},0]\n",
    )
    .unwrap();
    let history = p.run(&["runs"], 0);
    assert!(history.contains("run ok") && history.contains("exit 0"));
    let old = p.run(&["runs", "--failed"], 0);
    assert!(old.contains("newest failures first by file mtime") && old.contains("2 files"));
    assert!(old.contains("y-Ab1234567890") && old.contains("INCOMPLETE"));
    let nested = p.0.path().join("work/other");
    fs::create_dir(&nested).unwrap();
    assert!(
        check(p.cmd().current_dir(nested).arg("runs").output().unwrap(), 0).contains("No matching")
    );
}

#[test]
fn doctor_distinguishes_required_tools_and_storage() {
    let p = Project::new();
    let tools = p.run(
        &[
            "doctor",
            "--require",
            "ye-missing-z",
            "--require",
            "git",
            "--require",
            "ye-missing-a",
            "--require",
            "ye-missing-z",
        ],
        1,
    );
    assert!(
        tools.starts_with(
            "PATH lookup only · requested tools missing: ye-missing-z, ye-missing-a\n"
        )
    );
    assert!(p.run(&["doctor", "--require", "git"], 0).contains("ok git"));
    let report = json(&p.run(
        &[
            "--json",
            "doctor",
            "--require",
            "not-a-real-ye-program-13514",
        ],
        1,
    ));
    assert!(
        report["text"]
            .as_str()
            .unwrap()
            .contains("missing not-a-real")
    );
    let output = p
        .cmd()
        .env("YE_HOME", "relative")
        .args(["doctor", "--store"])
        .output()
        .unwrap();
    assert!(check(output, 1).contains("YE_HOME must be absolute"));
    let output = p
        .cmd()
        .env("YE_HOME", "relative")
        .args(["doctor", "--no-store"])
        .output()
        .unwrap();
    assert!(!check(output, 0).contains("log storage"));
}

#[test]
fn review_and_affected_handle_both_git_areas_and_untracked_paths() {
    let p = Project::new();
    let git = |args: &[&str]| {
        check(
            Command::new("git")
                .args(args)
                .current_dir(p.0.path().join("work"))
                .output()
                .unwrap(),
            0,
        )
    };
    git(&["init", "-q"]);
    assert!(p.run(&["review"], 0).contains("Clean"));
    assert!(p.run(&["affected"], 0).contains("No changes"));
    p.file("src/one file.ts", "export const one=1;\n");
    p.file("src/start.ts", "import {one} from './one file';\n");
    p.file("tests/start.test.ts", "import '../src/start';\n");
    p.file(".gitignore", "ignored/\n");
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.hooksPath=.disabled",
        "commit",
        "-qm",
        "initial",
    ]);
    git(&["mv", "src/one file.ts", "src/new file.ts"]);
    p.file("src/new file.ts", "export const one=2;\n");
    p.file("fresh file.ts", "export const fresh=1;\n");
    p.file("ignored/no.ts", "import '../src/start';\n");
    let review = p.run(&["review"], 0);
    for label in [
        "1 staged",
        "1 unstaged",
        "1 untracked",
        "src/one file.ts -> src/new file.ts",
        "?? fresh file.ts",
    ] {
        assert!(review.contains(label), "{review}");
    }
    assert!(!review.contains("ignored"));
    let affected = p.run(&["affected", "--tests"], 0);
    assert!(affected.contains("tests/start.test.ts"), "{affected}");
    assert!(affected.contains("tests/start.test.ts:1 → src/start.ts"));
    assert!(affected.contains("src/start.ts:1 → src/one file.ts"));
    assert!(!affected.contains("fresh file"));
    let nested = p.0.path().join("work/src");
    let result = check(
        p.cmd()
            .current_dir(nested)
            .args(["affected", "one file.ts"])
            .output()
            .unwrap(),
        0,
    );
    assert!(result.contains("dependent src/start.ts"), "{result}");
    assert!(!result.contains("ignored"));
}

#[test]
fn affected_follows_transitive_imports_and_stops_cycles() {
    let p = Project::new();
    for (name, code) in [
        ("src/a.ts", "import './b';"),
        ("src/b.ts", "export {value} from './a.js';"),
        ("tests/ui.test.ts", "const b = require('../src/b')"),
        ("lib/part.py", "VALUE=1"),
        ("lib/other.py", "# prices\r\n\r\nfrom .part import VALUE"),
        ("test_lib.py", "from lib.other import VALUE"),
        ("tests/fixture.rs", "use sample::shared::load;"),
        ("src/shared.rs", "pub fn load() {}"),
        ("world/init.luau", "return {}"),
        ("world/Use.luau", "return require(script.Parent.init)"),
        ("src/demo.psm1", "function Run {}"),
        ("src/demo.Tests.ps1", "Import-Module './demo.psm1'"),
    ] {
        p.file(name, code);
    }
    let hits = p.run(
        &[
            "affected",
            "src/a.ts",
            "lib/part.py",
            "src/shared.rs",
            "world/init.luau",
            "src/demo.psm1",
        ],
        0,
    );
    for expected in [
        "dependent src/b.ts",
        "dependent test tests/ui.test.ts",
        "dependent test test_lib.py",
        "dependent test tests/fixture.rs",
        "dependent world/Use.luau",
        "dependent test src/demo.Tests.ps1",
    ] {
        assert_eq!(hits.matches(expected).count(), 1, "{hits}");
    }
    assert!(hits.contains("lib/other.py:3 → lib/part.py"), "{hits}");
    assert_eq!(hits.matches("src/b.ts:1 → src/a.ts").count(), 1);
    p.run(&["affected", "../outside.ts"], 2);
}

#[test]
fn refs_never_silently_falls_back_to_text_search() {
    let p = Project::new();
    p.file("lib.rs", "fn foo() {}\nmod nested { fn foo() {} }\n");
    let refs = |name| {
        p.run(
            &["refs", "lib.rs", name, "--server", "no-such-ye-lsp-123"],
            2,
        )
    };
    assert!(refs("foo").contains("ambiguous"));
    assert!(refs("nested.foo").contains("unavailable"));
    assert!(refs("0:5").contains("start at 1"));
    assert!(refs("1:5").contains("unavailable"));
}

#[test]
#[ignore = "requires rust-analyzer and Rust sources"]
fn refs_real_callers() {
    let p = Project::new();
    p.file(
        "Cargo.toml",
        "[package]\nname=\"demo\"\nversion=\"0.1.0\"\nedition=\"2021\"\n",
    );
    p.file(
        "src/lib.rs",
        "pub fn foo() {}\npub fn bar() { foo(); foo(); }\npub fn baz() { foo(); }\npub fn saved() { let _f=foo; }\npub mod other;\n",
    );
    p.file(
        "src/other.rs",
        "use crate::foo;\npub fn cross() { foo(); }\n",
    );
    let callers = p.run(&["refs", "src/lib.rs", "foo", "--callers", "-t", "60"], 0);
    for expected in [
        "3 semantic callers",
        "src/other.rs:2:8 cross",
        "src/lib.rs:2:8 bar",
        "src/lib.rs:3:8 baz",
        "pub fn bar() { foo(); foo(); }",
    ] {
        assert!(callers.contains(expected), "{callers}");
    }
    assert!(!callers.contains("saved"), "{callers}");
}

#[test]
fn diagnostics_caret_and_test_coverage() {
    let p = Project::new();
    let log = "error[E0308]: mismatched types\n --> src/x.rs:2:12\n  |\n2 | let n = \"bad\";\n  |         ^^^^^ expected u16, found &str\n";
    for args in [&["errors", "-"][..], &["errors", "-", "--detail"][..]] {
        let s = p.input(args, log, 0);
        assert!(
            s.contains("src/x.rs:2:12") && s.contains("expected u16, found &str"),
            "{s}"
        );
    }
    p.file(
        "counts.log",
        "ok A\nFAIL group-A\nFAIL group-A\nFAIL group-B\n",
    );
    let r = p.run(
        &[
            "test",
            "--no-store",
            "--",
            YE,
            "read",
            "counts.log",
            "--raw",
        ],
        0,
    );
    assert!(
        r.contains("Scanned 4 lines")
            && r.contains("2 distinct diagnostics")
            && r.contains("3 FAIL lines")
            && r.contains("×2"),
        "{r}"
    );
    p.file(
        "node.txt",
        "✔ main\nℹ tests 1\nℹ pass 1\nℹ fail 0\nℹ skipped 0\n",
    );
    let s = p.run(
        &["test", "--no-store", "--", YE, "read", "node.txt", "--raw"],
        0,
    );
    assert!(
        s.contains("1 passed · 0 failed · 0 skipped") && !s.contains("diagnostics"),
        "{s}"
    );
}
#[test]
fn brief_follows_local_references_and_symbols() {
    let p = Project::new();
    p.file(
        "src/app.ts",
        "import { A } from './index';\nnew A().transform(9);\n",
    );
    p.file("src/index.ts", "export { Item as A } from './lib';\n");
    p.file(
        "src/lib.ts",
        "export class Item {\n  transform(x:number) {return x * 3;}\n}\n",
    );
    let b = p.run(&["brief", "Inspect src/app.ts and trace transform"], 0);
    assert!(
        ["src/app.ts", "src/index.ts", "src/lib.ts", "return x * 3"]
            .iter()
            .all(|s| b.contains(s)),
        "{b}"
    );
    p.file("src/code.psm1",&("## padding\n".repeat(150)+"function Get-Offset { return 37 }\nfunction Get-Reading {\n $x = Get-Offset\n return $x + 1\n}\n"));
    let body = p.run(&["read", "src/code.psm1", "-s", "Get-Reading"], 0);
    assert!(body.starts_with("152 function Get-Reading"), "{body}");
    assert_eq!(
        body,
        p.run(&["read", "--symbol", "Get-Reading", "src/code.psm1"], 0)
    );
    let b = p.run(&["brief", "Trace Get-Reading in src/code.psm1"], 0);
    assert!(
        b.contains("151 function Get-Offset") && b.contains("155 }") && !b.contains("padding"),
        "{b}"
    );
}
#[test]
fn brief_excludes_ignored_paths_secrets_and_log_references() {
    let p = Project::new();
    p.file(".gitignore", "private/\n");
    p.file("private/x.js", "HIDDEN_DATA");
    p.file("local.json", r#"{"api_key":"SENSITIVE_DATA"}"#);
    p.file("unused.py", "UNRELATED_DATA\n");
    p.file("settings.env", "KEY=PRIVATE");
    p.file("demo.log", "error: broken unused.py:1\n");
    fs::write(p.0.path().join("outside.js"), "OUTSIDE_DATA").unwrap();
    let b = p.run(
        &[
            "brief",
            "read demo.log private/x.js local.json settings.env ../outside.js",
        ],
        0,
    );
    assert!(
        b.contains("broken unused.py:1") && !b.contains("_DATA") && !b.contains("KEY="),
        "{b}"
    );
    let s = p.run(&["brief", "explain demo.log", "--budget", "256"], 0);
    assert!(s.chars().count() <= 256);
}
#[test]
fn three_separated_failures() {
    let p = Project::new();
    let body = (1..=4000)
        .map(|i| match i {
            500 => "error[E0308]: mismatched types at src/main.rs:10".to_string(),
            2000 => "FAIL auth.test.ts:77 expected 200 received 401".to_string(),
            3500 => "fatal: could not open output build.txt".to_string(),
            _ => format!("ok step {i:04} completed"),
        })
        .collect::<Vec<_>>()
        .join("\r\n")
        + "\r\n";
    assert_eq!(body.len(), 96066);
    p.file("broken.log", &body);
    p.file(
        "src/main.rs",
        &("\n".repeat(9) + "    let broken = true;\n"),
    );
    let compact = p.run(&["errors", "broken.log"], 0);
    for part in [
        "500 error[E0308]",
        "2000 FAIL",
        "3500 fatal",
        ">10:    let broken",
    ] {
        assert!(compact.contains(part), "{compact}");
    }
    let report = p.run(&["errors", "broken.log", "--detail"], 0);
    assert!(compact.len() < report.len());
    for s in [
        "500 | error[E0308]",
        "2000 | FAIL",
        "3500 | fatal",
        "3 distinct",
        "> 10 |     let broken",
    ] {
        assert!(report.contains(s), "{report}");
    }
    assert!(report.len() < 4000);
    let detail = p.run(&["errors", "broken.log", "--lines", "1999-2001"], 0);
    assert!(detail.contains("2000 | FAIL") && detail.lines().count() == 3);
}
#[test]
fn rust_panic_is_one_actionable_failure() {
    let p = Project::new();
    let src = "test answer ... FAILED\nthread 'answer' (5708) panicked at src/lib.rs:4:5:\nassertion failed\nleft: 4\nright: 42\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured;\n";
    let r = p.input(&["errors", "-", "--detail"], src, 0);
    let compact = p.input(&["errors", "-"], src, 0);
    assert!(
        !compact.contains("... FAILED")
            && compact.contains("src/lib.rs:4:5")
            && compact.contains("left: 4")
    );
    for part in [
        "1 diagnostic",
        "thread 'answer'",
        "assertion failed",
        "right: 42",
        "1 failed",
    ] {
        assert!(r.contains(part), "{r}");
        if part != "1 diagnostic" {
            assert!(compact.contains(part), "{compact}")
        }
    }
}
#[test]
fn diagnostics_formats() {
    let p = Project::new();
    let src = "warning: error reading optional file\n0 errors, 0 failed\n\x1b[31merror[E0425]: missing thing\x1b[0m\n  --> src/lib.rs:2:8\nerror[E0425]: missing thing\n  --> src/lib.rs:2:8\nTraceback (most recent call last):\n  File \"src/main.py\", line 4, in invoke\n    execute()\nValueError: invalid amount\n";
    p.file("src/main.py", "a\nb\nc\nrun()\n");
    let compact = p.input(&["errors", "-"], src, 0);
    for part in [
        "×2",
        "ValueError",
        "run()",
        "src/main.py:4",
        "src/lib.rs:2:8",
    ] {
        assert!(compact.contains(part), "{compact}");
    }
    let report = p.input(&["errors", "-", "--detail"], src, 0);
    assert!(
        report.contains("2 distinct")
            && report.contains("×2")
            && report.contains("ValueError")
            && report.contains("run()")
            && !report.contains('\x1b'),
        "{report}"
    );
    let cargo = r#"{"reason":"compiler-message","message":{"level":"error","message":"broken type","code":{"code":"E3300"},"spans":[{"file_name":"src/main.py","is_primary":true,"line_start":4,"column_start":3}]}}"#;
    let report = p.input(&["errors", "-"], cargo, 0);
    assert!(
        report.contains("E3300") && report.contains("broken type") && report.contains("run()"),
        "{report}"
    );
}
#[test]
fn project_scope_and_filtering() {
    let p = Project::new();
    fs::write(p.0.path().join("outside.txt"), "private line").unwrap();
    let r = p.input(&["errors", "-"], "error: ../outside.txt:1\n", 0);
    assert!(!r.contains("private line"), "{r}");
    p.file(
        "src/with spaces δ.rs",
        "pub fn SaveProfile() {}\n\n    text\n",
    );
    p.file("tests/save.rs", "SaveProfile();");
    p.file(".gitignore", "ignored/\n");
    p.file("ignored/data.rs", "SaveProfile");
    let simple = p.run(&["find", "-i", "saveprofile"], 0);
    assert!(simple.contains("with spaces δ.rs\n1 pub") && !simple.contains("ignored"));
    let r = p.run(&["find", "-i", "saveprofile", "--detail"], 0);
    assert!(!r.contains("ignored") && r.contains("with spaces δ.rs") && r.contains("1 | pub"));
    assert!(p.run(&["files", "δ"], 0).contains("δ.rs"));
    assert_eq!(
        p.run(&["read", "src/with spaces δ.rs", "2:3", "--detail"], 0),
        "2 | \n3 |     text\n"
    );
    let r = p.run(&["context", "SaveProfile"], 0);
    assert!(
        r.starts_with("def src/") && r.contains("test tests/save.rs:1"),
        "{r}"
    );
    assert_eq!(p.run(&["find", "nonexistent"], 0), "No matches\n");
    p.run(&["find", "["], 2);
    p.run(&["read", "bad.rs"], 2);
}
#[test]
fn read_previews_only_incomplete_files_and_respects_explicit_modes() {
    let p = Project::new();
    let fits = "水".repeat(3999);
    p.file("fits", &format!("{fits}\r\n"));
    assert_eq!(p.run(&["read", "fits"], 0), format!("{fits}\n"));
    let long = "水💡é".repeat(4000);
    p.file("long", &long);
    let preview = p.run(&["read", "long"], 0);
    assert!(preview.starts_with("水💡é") && preview.contains("truncated"));
    assert!(preview.chars().count() <= 1200);
    let expanded = p.run(&["read", "long", "-b", "4000"], 0);
    assert!(expanded.chars().count() > 3900 && expanded.contains("truncated"));
    assert_eq!(p.run(&["read", "long", "--raw"], 0), long);
    p.file(
        "ansi",
        &format!("{}end\n", "\u{1b}[31m\u{1b}[0m".repeat(750)),
    );
    assert_eq!(p.run(&["read", "ansi"], 0), "end\n");
    p.file("empty", "");
    assert_eq!(p.run(&["read", "empty"], 0), "\n");
}

#[test]
fn positional_reads_match_flagged_reads_and_keep_argument_errors() {
    let p = Project::new();
    p.file(
        "a b.txt",
        &format!("{}here\r\nlast", "skip\r\n".repeat(20000)),
    );
    let range = p.run(&["read", "a b.txt", "20001:20002"], 0);
    assert_eq!(range, "20001 here\nlast\n");
    assert_eq!(
        range,
        p.run(&["read", "--lines", "20001-20002", "a b.txt"], 0)
    );
    assert_eq!(range, p.run(&["read", "a b.txt", "-L", "20001-20002"], 0));
    assert_eq!(
        range,
        p.run(&["--no-store", "read", "a b.txt", "20001-20002"], 0)
    );
    p.run(&["read", "a b.txt", "0"], 2);
    p.run(&["read", "a b.txt", "3-2"], 2);
    p.run(&["read", "a b.txt", "1", "2"], 2);
    p.run(&["read", "a b.txt", "1", "--symbol", "name"], 2);
    p.run(&["read", "a b.txt", "--symbol"], 2);
    p.run(&["read", "a b.txt", "20003"], 2);
    p.file("-n", "literal\n");
    assert_eq!(p.run(&["read", "--", "-n"], 0), "literal\n");
}

#[test]
fn compact_ranges_preserve_source_and_stop_after_requested_lines() {
    let p = Project::new();
    let body = (1..=12)
        .map(|i| format!("  line {i}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    p.file("lines.txt", &body);
    let plain = body.replace("\r\n", "\n");
    assert_eq!(p.run(&["read", "lines.txt"], 0), format!("{plain}\n"));
    assert_eq!(p.run(&["read", "lines.txt", "--raw"], 0), body);
    let numbered = p.run(&["read", "lines.txt", "--detail"], 0);
    assert!(numbered.starts_with("1 |   line 1\n2 |   line 2\n"));
    let full = json(&p.run(&["read", "lines.txt", "--json"], 0));
    assert_eq!(full["text"], numbered.trim_end());
    let r = p.run(&["read", "lines.txt", "2-12"], 0);
    assert!(r.starts_with("2   line 2\n  line 3\n"));
    assert!(r.ends_with("12   line 12\n"));
    let out = p.run(&["batch", "-f", "missing"], 2);
    assert!(out.contains("missing"));
    fs::write(p.0.path().join("work/partial.txt"), b"valid\n\xff").unwrap();
    assert_eq!(p.run(&["read", "partial.txt", "1"], 0), "1 valid\n");
    p.run(&["read", "partial.txt", "1-2"], 2);
    p.file("huge.txt", &"  \u{1b}[31mx\u{1b}[0m\n".repeat(3000));
    let r = p.run(&["read", "huge.txt", "-b", "256"], 0);
    assert!(r.contains("truncated") && r.chars().count() <= 256);
}
#[test]
fn compact_output_keeps_actionable_information() {
    let p = Project::new();
    let s=p.input(&["errors","-"],"0 failures\nCAUSED BY config\nPermissionError: disk\nSegmentation fault\ncannot find module\npanic: timeout\nerrorless\n",0);
    for token in ["config", "disk", "fault", "module", "timeout"] {
        assert!(s.contains(token), "{s}")
    }
    assert!(!s.contains("errorless") && !s.contains("0 failures"));
    p.file("one.txt", "one\n");
    let batch = p.input(
        &["batch"],
        r#"[["read","one.txt"],["read","gone.txt"],["find","one","one.txt"]]"#,
        1,
    );
    assert!(
        batch.starts_with("read:one\n[2 read · 2]") && batch.ends_with("find:1 one\n"),
        "{batch}"
    );
    p.file(
        "ok.txt",
        "Runner v2\nprep work\nwarning: stale fixture\n27 passed\n",
    );
    let r = p.run(&["--store", "test", "--", YE, "read", "ok.txt", "--raw"], 0);
    let id = r
        .split_once("ye errors ")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    assert!(r.contains("exit 0") && r.contains("lines)"), "{r}");
    assert!(r.contains("warning: stale fixture") && r.contains("27 passed"));
    assert!(p.run(&["errors", id, "--raw"], 0).contains("prep work"));
}
#[test]
fn batch_contract() {
    let p = Project::new();
    p.file("α.txt", &"a\"b\\c\tβ\n".repeat(700));
    let payload = r#"[["read","α.txt"],["find","-F","a","."],["read","missing"]]"#;
    p.file("batch.json", &format!("\u{feff}{payload}"));
    for s in [
        p.input(&["batch", "--budget", "400", "--json"], payload, 1),
        p.run(
            &["batch", "-f", "batch.json", "--budget", "400", "--json"],
            1,
        ),
    ] {
        let v = json(&s);
        assert!(s.chars().count() <= 400, "{s}");
        assert_eq!(v["items"][0]["op"], "read");
        assert_eq!(v["items"][1]["op"], "find");
        assert_eq!(v["items"][2]["code"], 2);
        assert_eq!(v["truncated"], true);
    }
    assert!(
        p.input(&["batch"], r#"[["read","absent"],["run","cmd"]]"#, 2)
            .contains("operation 2")
    );
    p.input(&["batch"], "{}", 2);
    p.input(&["batch"], "[]", 2);
}
#[test]
fn syntax_matrix() {
    let p = Project::new();
    for (file, body, sym, marker) in [
        (
            "test.luau",
            "local M = {}\nfunction M:add(n: number): number\n    return n + 1\nend\nreturn M\n",
            "M.add",
            "return n + 1",
        ),
        (
            "test.ps1",
            "function Get-Score { param([int]$n)\r\n return $n + 1\r\n}\r\n",
            "get-score",
            "return $n",
        ),
        (
            "test.ts",
            "export function inc(n: number): number {\n  return n + 1;\n}\n",
            "inc",
            "export function",
        ),
        (
            "test.tsx",
            "export const Hello = () => <main>Hello</main>;\n",
            "Hello",
            "export const Hello",
        ),
        (
            "test.js",
            "class A {\n inc(n) { return n + 1; }\n}\n",
            "A.inc",
            "inc(n)",
        ),
        (
            "test.rs",
            "use std::fs;\npub fn inc(n: u32) -> u32 { n + 1 }\n",
            "inc",
            "pub fn inc",
        ),
        (
            "test.py",
            "import sys\n@staticmethod\ndef inc(n: int) -> int:\n    return n + 1\n",
            "inc",
            "@staticmethod",
        ),
    ] {
        p.file(file, body);
        let map = p.run(&["map", file], 0);
        assert!(
            !map.contains("syntax errors") && !map.contains("No matches"),
            "{file} {map}"
        );
        assert!(
            p.run(&["read", file, "--symbol", sym], 0).contains(marker),
            "{file} {map}"
        );
    }
    p.file(
        "a.ts",
        "class A {\n save() {}\n}\nclass B {\n save() {}\n}\n",
    );
    assert!(
        p.run(&["read", "a.ts", "-s", "save"], 2)
            .contains("ambiguous")
    );
    assert_eq!(
        p.run(&["read", "a.ts", "-s", "B.save", "--detail"], 0),
        "5 |  save() {}\n"
    );
    p.file("broken.rs", "fn bad( {");
    p.run(&["read", "broken.rs", "-s", "bad"], 2);
}
#[test]
fn execution_and_replay() {
    let p = Project::new();
    p.run(&["stats", "on"], 0);
    let v = json(&p.run(
        &["--store", "--json", "run", "--", YE, "read", "missing"],
        2,
    ));
    let id = v["run"].as_str().unwrap();
    let err = p.run(&["errors", id, "--raw", "--stream", "stderr"], 0);
    assert!(err.contains("missing"));
    assert_eq!(p.run(&["errors", id, "--raw", "--stream", "stdout"], 0), "");
    assert!(
        p.run(&["context", "missing", "--run", id], 0)
            .contains("missing")
    );
    assert!(p.run(&["stats"], 0).contains("2 replays"));
    p.run(&["purge"], 0);
    p.run(&["errors", id], 2);
    p.run(&["stats", "reset"], 0);
    assert!(p.run(&["stats"], 0).contains("0 commands"));
    assert_eq!(
        json(&p.run(&["run", "--no-store", "--json", "--", YE, "--version"], 0))["run"],
        Value::Null
    );
    p.run(&["run", "--", "absent-ye-12345"], 127);
}
#[test]
fn git_status_and_diff() {
    let p = Project::new();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(p.0.path().join("work"))
                .output()
                .unwrap()
                .status
                .success()
        )
    };
    git(&["init", "-q"]);
    p.file("t.txt", "one\n");
    git(&["add", "t.txt"]);
    p.file("t.txt", "two\n");
    assert!(p.run(&["status"], 0).contains("AM t.txt"));
    assert!(p.run(&["diff", "--staged"], 0).contains("+one"));
    assert!(p.run(&["diff"], 0).contains("+two"));
}
#[cfg(windows)]
#[test]
fn windows_execution() {
    let p = Project::new();
    let run = p.run(&["test", "--", "cmd.exe", "/d", "/c", "exit 17"], 17);
    assert!(run.contains("No output captured"), "{run}");
    p.file("hello.cmd", "@echo off\r\necho OK %~1\r\nexit /b 9\r\n");
    assert!(
        p.run(&["run", "--", ".\\hello.cmd", "two words"], 9)
            .contains("OK two words")
    );
    let r = p.run(
        &[
            "run",
            "--timeout",
            "1",
            "--",
            "powershell.exe",
            "-NoProfile",
            "-Command",
            "Start-Sleep 6",
        ],
        124,
    );
    assert!(r.contains("timeout"));
}
