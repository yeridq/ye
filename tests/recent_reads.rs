use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

struct Chat {
    dir: tempfile::TempDir,
    file: PathBuf,
    id: String,
    time: i64,
}

impl Chat {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let now = sad_chrono::Local::now();
        let time = now.timestamp_millis();
        let hex = format!("{time:012x}");
        let id = format!("{}-{}-7000-8000-0123456789ab", &hex[..8], &hex[8..]);
        let folder = root
            .join("sessions")
            .join(now.format("%Y/%m/%d").to_string());
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join(format!(
            "rollout-{}-{id}.jsonl",
            now.format("%Y-%m-%dT%H-%M-%S")
        ));
        fs::create_dir(root.join("state")).unwrap();
        fs::write(root.join("state/optimized.json"), r#"{"enabled":true}"#).unwrap();
        fs::write(
            root.join("state/workflow.json"),
            r#"{"linked":true,"disabled":[]}"#,
        )
        .unwrap();
        let lines = (1..=70)
            .map(|n| format!("row_{n:02} {} Ω\n", "z".repeat(48)))
            .collect::<String>();
        fs::write(root.join("example.txt"), &lines).unwrap();
        fs::write(root.join("other.txt"), lines).unwrap();
        Self {
            dir,
            file,
            id,
            time,
        }
    }

    fn command(&self) -> Command {
        let root = self.dir.path();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ye"));
        cmd.current_dir(root)
            .env("YE_HOME", root.join("state"))
            .env("CODEX_HOME", root)
            .env("CODEX_THREAD_ID", &self.id)
            .env("CODEX_SESSION_ID", &self.id)
            .env("CODEX_TOOL_CALL_ID", "next-call")
            .env_remove("YE_SESSION_HOME")
            .env_remove("YE_OPTIMIZED")
            .env_remove("YE_NO_STORE")
            .env_remove("YE_MENU_STATS");
        cmd
    }

    fn run(&self, args: &[&str]) -> String {
        stdout(self.command().args(args))
    }

    fn records(&self, script: &str, raw: &str, shown: &str) -> Vec<Value> {
        let usage = |input| json!({"type":"token_usage_record","payload":{"thread_id":self.id,"turn_id":"current","usage":{"input_tokens":input}}});
        let cwd = url::Url::from_directory_path(self.dir.path()).unwrap();
        vec![
            usage(20000),
            json!({"type":"event_msg","payload":{"type":"item_completed","thread_id":self.id,"turn_id":"current","completed_at_ms":self.time,"item":{"type":"CommandExecution","id":"old-call","command":["pwsh","-Command",script],"cwd":cwd.as_str(),"status":"completed","exit_code":0,"aggregated_output":raw}}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call_output","output":[{"type":"input_text","text":shown}]}}),
            usage(22000),
        ]
    }

    fn write(&self, rows: &[Value]) {
        let log = rows.iter().map(|r| format!("{r}\n")).collect::<String>();
        fs::write(&self.file, log).unwrap();
    }
}

fn stdout(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().replace("\r\n", "\n")
}

#[test]
fn compact_reads_reuse_only_displayed_lines_at_the_same_positions() {
    let chat = Chat::new();
    let args = ["read", "example.txt", "5-35"];
    let first = chat.run(&args);
    assert!(first.contains("row_35"));
    chat.write(&chat.records("ye read example.txt 5-35", &first, &first));
    let again = chat.run(&args);
    assert!(
        again.contains("5-35 shown above") && again.contains("--detail"),
        "{again}"
    );
    assert!(again.len() < first.len() / 10);
    let overlap = chat.run(&["read", "example.txt", "14-40"]);
    assert!(overlap.contains("14-35 shown above"), "{overlap}");
    assert!(overlap.contains("36 row_36") && overlap.contains("row_40"));
    assert!(!overlap.contains("row_15"));
    assert_eq!(chat.run(&["read", "other.txt", "5-35"]), first);
    let path = chat.dir.path().join("example.txt");
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("row_20", "edited");
    fs::write(&path, edited).unwrap();
    let result = chat.run(&args);
    assert!(
        result.contains("5-19 shown above")
            && result.contains("20 edited")
            && result.contains("21-35 shown above"),
        "{result}"
    );
    fs::remove_file(path).unwrap();
    assert!(!chat.command().args(args).output().unwrap().status.success());
}

#[test]
fn output_filtered_by_the_host_is_never_assumed_visible() {
    let chat = Chat::new();
    let args = ["read", "example.txt", "1-30"];
    let raw = chat.run(&args);
    let shown = raw.lines().take(12).collect::<Vec<_>>().join("\n");
    let wrapped = json!({"chunk_id":"abc","exit_code":0,"output":shown}).to_string();
    chat.write(&chat.records("ye read example.txt 1-30", &raw, &wrapped));
    let result = chat.run(&args);
    assert!(
        result.contains("1-12 shown above")
            && result.contains("13 row_13")
            && result.contains("row_30"),
        "{result}"
    );
    chat.write(&chat.records("ye read example.txt 1-30", &raw, "not returned"));
    assert_eq!(chat.run(&args), raw);
}

#[test]
fn reverting_an_edit_shows_the_restored_line() {
    let chat = Chat::new();
    let args = ["read", "example.txt", "3-33"];
    let script = "ye read example.txt 3-33";
    let original = chat.run(&args);
    let mut history = chat.records(script, &original, &original);
    chat.write(&history);
    let path = chat.dir.path().join("example.txt");
    let old = fs::read_to_string(&path).unwrap();
    fs::write(&path, old.replace("row_19", "changed")).unwrap();
    let edited = chat.run(&args);
    assert!(edited.contains("19 changed"));
    let mut newer = chat.records(script, &edited, &edited);
    newer[3]["payload"]["usage"]["input_tokens"] = json!(23000);
    history.extend(newer.into_iter().skip(1));
    chat.write(&history);
    fs::write(&path, old).unwrap();
    let restored = chat.run(&args);
    assert!(
        restored.contains("19 row_19") && !restored.contains("changed"),
        "{restored}"
    );
}

#[test]
fn identical_lines_beyond_the_visible_prefix_are_not_omitted() {
    let chat = Chat::new();
    let args = ["read", "example.txt", "1-30"];
    fs::write(
        chat.dir.path().join("example.txt"),
        format!("{}\n", "x".repeat(75)).repeat(30),
    )
    .unwrap();
    let original = chat.run(&args);
    let shown = original.lines().take(12).collect::<Vec<_>>().join("\n");
    chat.write(&chat.records("ye read example.txt 1-30", &original, &shown));
    let result = chat.run(&args);
    assert!(result.starts_with("… 1-12 shown above"), "{result}");
    assert_eq!(result.matches(&"x".repeat(75)).count(), 18);
}

#[test]
fn batched_shell_output_keeps_ranges_tied_to_the_requested_file() {
    let chat = Chat::new();
    let args = ["read", "example.txt", "4-28"];
    let body = chat.run(&args);
    let script = "ye read other.txt 4-28\nye read example.txt 4-28";
    let combined = format!("{body}{body}");
    chat.write(&chat.records(script, &combined, &body));
    assert_eq!(chat.run(&args), body);
    chat.write(&chat.records(script, &combined, &combined));
    assert!(chat.run(&args).contains("4-28 shown above"));
}

#[test]
fn one_slice_only_shares_ranges_that_fit_together() {
    let chat = Chat::new();
    let args = ["slice", "example.txt", "2-24", "10-35"];
    let compact = chat.run(&args);
    assert_eq!(compact.matches("row_15").count(), 1);
    assert!(compact.contains("10-24 shown above") && compact.contains("25 row_25"));
    let full = stdout(chat.command().arg("--detail").args(args));
    assert_eq!(full.matches("row_15").count(), 2);
    let clipped = chat.run(&["slice", "example.txt", "1-50", "12-53"]);
    assert!(clipped.contains("truncated") && !clipped.contains("shown above"));
}

#[test]
fn repeated_discovery_rechecks_the_whole_result_and_arguments() {
    let chat = Chat::new();
    let path = chat.dir.path().join("example.txt");
    let initial = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        initial.lines().take(14).collect::<Vec<_>>().join("\n"),
    )
    .unwrap();
    let args = ["find", "row_", "example.txt"];
    let first = chat.run(&args);
    assert!(first.len() > 512 && !first.contains("truncated"), "{first}");
    let script = "ye find row_ example.txt";
    chat.write(&chat.records(script, &first, &first));
    let unchanged = chat.run(&args);
    assert!(
        unchanged.contains("same find result shown above"),
        "{unchanged}"
    );
    let mut rows = chat.records(script, &first, &first);
    let mut more = chat.records(script, &unchanged, &unchanged);
    more[3]["payload"]["usage"]["input_tokens"] = json!(24000);
    rows.extend(more.into_iter().skip(1));
    chat.write(&rows);
    assert_eq!(chat.run(&args), unchanged);
    assert_eq!(chat.run(&["find", "row", "example.txt"]), first);
    chat.write(&chat.records(script, &format!("{first}another match\n"), &first));
    assert_eq!(chat.run(&args), first);
    fs::write(&path, "row_new\n").unwrap();
    let fresh = chat.run(&args);
    assert!(fresh.contains("row_new") && !fresh.contains("shown above"));
    let tools = chat.run(&["tools"]);
    chat.write(&chat.records("ye tools", &tools, &tools));
    assert!(
        chat.run(&["tools"])
            .contains("same tools result shown above")
    );
    assert_eq!(chat.run(&["tools", "--detail"]), tools);
}

#[test]
fn repeated_whole_file_preview_keeps_the_truncation_warning() {
    let chat = Chat::new();
    let args = ["read", "example.txt"];
    let preview = chat.run(&args);
    assert!(preview.contains("truncated"));
    chat.write(&chat.records("ye read example.txt", &preview, &preview));
    let repeated = chat.run(&args);
    assert!(
        repeated.contains("same truncated read preview") && repeated.contains("--raw"),
        "{repeated}"
    );
    let full = chat.run(&["--raw", "read", "example.txt"]);
    assert!(full.contains("row_70"));
}

#[test]
fn cli_clipping_preserves_unseen_lines_on_a_second_read() {
    let chat = Chat::new();
    let args = ["read", "example.txt", "1-70"];
    let first = chat.run(&args);
    assert!(first.contains("truncated") && !first.contains("row_70"));
    chat.write(&chat.records("ye read example.txt 1-70", &first, &first));
    let rest = chat.run(&args);
    assert!(
        rest.contains("shown above") && rest.contains("row_70"),
        "{rest}"
    );
    assert!(!rest.contains("truncated"));
}

#[test]
fn scope_and_explicit_output_modes_fail_open() {
    let chat = Chat::new();
    let args = ["read", "example.txt", "1-28"];
    let first = chat.run(&args);
    let rows = chat.records("ye read example.txt 1-28", &first, &first);
    let modes = [
        vec!["--no-store"],
        vec!["--store"],
        vec!["--detail"],
        vec!["--raw"],
        vec!["--json"],
        vec!["--budget", "3300"],
    ];
    let before: Vec<_> = modes
        .iter()
        .map(|mode| stdout(chat.command().args(mode).args(args)))
        .collect();
    chat.write(&rows);
    for (mode, expected) in modes.iter().zip(&before) {
        assert_eq!(&stdout(chat.command().args(mode).args(args)), expected);
    }
    assert_eq!(
        stdout(chat.command().env("YE_OPTIMIZED", "0").args(args)),
        first
    );
    assert_eq!(
        stdout(chat.command().env_remove("CODEX_TOOL_CALL_ID").args(args)),
        first
    );
    assert_eq!(
        stdout(
            chat.command()
                .env("CODEX_TOOL_CALL_ID", "old-call")
                .args(args)
        ),
        first
    );
    for event in [
        json!({"type":"event_msg","payload":{"type":"task_started"}}),
        json!({"type":"compacted","payload":{}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user"}}),
    ] {
        let mut changed = rows.clone();
        changed.insert(3, event);
        chat.write(&changed);
        assert_eq!(chat.run(&args), first);
    }
    for (pointer, value) in [
        ("/1/payload/thread_id", json!("another-thread")),
        ("/1/payload/turn_id", json!("another-turn")),
        ("/1/payload/completed_at_ms", json!(chat.time - 310_000)),
        ("/1/payload/item/exit_code", json!(1)),
        ("/1/payload/item/cwd", json!("file:///other")),
        (
            "/1/payload/item/command/2",
            json!("ye --no-store read example.txt 1-28"),
        ),
        ("/3/payload/turn_id", json!("next-turn")),
    ] {
        let mut changed = Value::Array(rows.clone());
        *changed.pointer_mut(pointer).unwrap() = value;
        chat.write(changed.as_array().unwrap());
        assert_eq!(chat.run(&args), first, "{pointer}");
    }
    fs::write(&chat.file, "{broken").unwrap();
    assert_eq!(chat.run(&args), first);
}

#[test]
fn slice_and_plain_reads_share_visible_source_lines() {
    let chat = Chat::new();
    let first = chat.run(&["slice", "example.txt", "3-16", "32-50"]);
    chat.write(&chat.records("ye slice example.txt 3-16 32-50", &first, &first));
    let result = chat.run(&["read", "example.txt", "1-53"]);
    assert!(
        result.contains("3-16 shown above") && result.contains("32-50 shown above"),
        "{result}"
    );
    assert!(
        result.contains("17 row_17") && result.contains("row_31") && result.contains("51 row_51")
    );
    let result = chat.run(&["slice", "example.txt", "5-16", "22-35", "40-57"]);
    assert!(
        result.contains("5-16 shown above") && result.contains("40-50 shown above"),
        "{result}"
    );
    assert!(result.contains("row_22") && result.contains("row_57"));
    let small = chat.dir.path().join("small.txt");
    fs::write(&small, first).unwrap();
    let plain = chat.run(&["read", "small.txt"]);
    chat.write(&chat.records("ye read small.txt", &plain, &plain));
    assert!(
        chat.run(&["read", "small.txt", "4-21"])
            .contains("4-21 shown above")
    );
}
