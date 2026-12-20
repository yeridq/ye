use super::Project;
use std::fs;

fn optimization(p: &Project, args: &[&str], code: i32) -> String {
    let mut cmd = p.cmd();
    cmd.env_remove("YE_NO_STORE")
        .env("PATH", p.0.path().join("empty"))
        .args(["settings", "optimize"])
        .args(args);
    super::check(cmd.output().unwrap(), code)
}

#[test]
fn repeated_session_replies_use_opt_in_slots_and_keep_failures() {
    let p = Project::new();
    p.file("item", "one\ntwo\n");
    p.file("large", &"long line of evidence\n".repeat(260));
    let first = r#"{"args":["read","item","1"],"slot":0}"#;
    let text = r#"{"args":["read","item","2"],"slot":1,"text_only":true}"#;
    let other = r#"{"args":["read","item","2"],"slot":0}"#;
    let bad = r#"{"args":["read","missing"],"slot":0}"#;
    let large = r#"{"args":["read","large"],"slot":0}"#;
    let input = [
        first,
        text,
        first,
        text,
        other,
        first,
        bad,
        bad,
        first,
        large,
        large,
        first,
        r#"{"args":["read","item","1"],"slot":64}"#,
        r#"{"args":["read","item","1"],"slot":3,"if_none_match":"old"}"#,
    ]
    .join("\n");
    for cmd in [
        vec!["--no-store", "session", "--json"],
        vec!["session", "--json"],
    ] {
        let out = p.input(&cmd, &input, 0);
        let items = out.lines().map(super::json).collect::<Vec<_>>();
        assert_eq!(items.len(), 14);
        assert!(items[0]["tag"].is_string());
        assert_eq!(items[1], "two");
        assert!(items[2].is_null() && items[3].is_null());
        assert_ne!(items[4]["tag"], items[0]["tag"]);
        for i in [5, 8, 11] {
            assert_eq!(items[i], items[0]);
        }
        for i in [6, 7, 12, 13] {
            assert_eq!(items[i]["code"], 2);
        }
        for i in [9, 10] {
            assert_eq!(items[i]["truncated"], true);
        }
    }
    assert!(
        p.input(&["session", "--text-only"], first, 2)
            .contains("requires JSON")
    );
    assert!(!super::json(&p.input(&["session"], first, 0)).is_null());
}

#[test]
fn repeated_tool_results_always_execute_and_only_reuse_complete_frames() {
    let p = Project::new();
    let cmd = ["--no-store", "tool", "--session"];
    #[cfg(windows)]
    let a = [
        "ye",
        "native",
        "--",
        "cmd.exe",
        "/d",
        "/c",
        "echo side>>runs&echo result",
    ];
    #[cfg(not(windows))]
    let a = [
        "ye",
        "native",
        "--",
        "sh",
        "-c",
        "echo side >>runs; echo result",
    ];
    let native = serde_json::json!({"args":a,"slot":63}).to_string();
    let raw = serde_json::json!({"args":a,"slot":63,"raw":true}).to_string();
    let invalid = serde_json::json!({"args":a,"slot":64}).to_string();
    let read = r#"{"args":["cat","item"],"slot":0}"#;
    let write = r#"{"args":["tee","item"],"stdin":"two"}"#;
    let binary = r#"{"args":["cat"],"stdin_base64":"AP8K","slot":1}"#;
    let nul = r#"{"args":["cat"],"stdin_base64":"AEE=","slot":4}"#;
    let missing = r#"{"args":["cat","missing"],"slot":2}"#;
    let clipped = r#"{"args":["cat","large"],"slot":3}"#;
    p.file("large", &"abcdefghij\n".repeat(800));
    p.file("item", "one");
    let input = [
        native.as_str(),
        native.as_str(),
        &raw,
        &invalid,
        read,
        read,
        write,
        read,
        read,
        binary,
        binary,
        missing,
        missing,
        read,
        clipped,
        clipped,
        read,
        nul,
        nul,
        read,
    ]
    .join("\n");
    let out = p.input(&cmd, &input, 0);
    let rows = out.lines().map(super::json).collect::<Vec<_>>();
    assert_eq!(rows.len(), 20);
    assert_eq!(rows[0]["out"].as_str().unwrap().trim(), "result");
    assert_eq!(
        fs::read_to_string(p.0.path().join("work/runs"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    assert!(rows[1].is_null() && rows[5].is_null() && rows[8].is_null());
    assert_eq!(rows[2]["code"], 2);
    assert_eq!(rows[3]["code"], 2);
    assert_eq!(rows[4]["out"], "one");
    for i in [7, 13, 16, 19] {
        assert_eq!(rows[i]["out"], "two");
    }
    for i in [9, 10] {
        assert_eq!(rows[i]["out_base64"], "AP8K");
    }
    for i in [11, 12] {
        assert_eq!(rows[i]["code"], 1);
    }
    for i in [14, 15] {
        assert_eq!(rows[i]["truncated"], true);
    }
    for i in [17, 18] {
        assert_eq!(rows[i]["out"], "\0A");
    }
}

#[test]
fn optimized_calls_require_apply_and_can_be_suspended_or_reversed() {
    let p = Project::new();
    let file = p.0.path().join("state/optimized.json");
    assert!(optimization(&p, &[], 0).contains("optimized calls off"));
    assert!(optimization(&p, &["on"], 0).contains("Preview"));
    optimization(&p, &["--apply"], 2);
    optimization(&p, &["on", "--apply", "--no-store"], 2);
    assert!(!file.exists());
    assert!(optimization(&p, &["on", "--apply"], 0).contains("Saved"));
    let before = fs::read(&file).unwrap();
    assert!(optimization(&p, &["off"], 0).contains("Preview"));
    let paused = p
        .cmd()
        .env("YE_OPTIMIZED", "0")
        .arg("settings")
        .output()
        .unwrap();
    assert!(super::check(paused, 0).contains("Optimized calls off"));
    assert_eq!(before, fs::read(&file).unwrap());
    assert!(optimization(&p, &[], 0).contains("optimized calls on"));
    assert!(optimization(&p, &["off", "--apply"], 0).contains("optimized calls off"));
    assert!(optimization(&p, &[], 0).contains("optimized calls off"));
    fs::write(&file, "broken").unwrap();
    assert!(p.run(&["settings"], 0).contains("Optimized calls off"));
    optimization(&p, &["on", "--apply"], 2);
    assert_eq!(fs::read_to_string(&file).unwrap(), "broken");
}

#[test]
fn optimized_session_arrays_keep_object_metadata_and_report_incomplete_text() {
    let p = Project::new();
    p.file("item", "alpha\nbeta\ngamma\n");
    p.file("large", &"repetition\n".repeat(120));
    let array = r#" ["read","item","2"]"#;
    let object = r#"{"args":["read","item","2"]}"#;
    let expected = p.input(&["session"], object, 0);
    assert_eq!(p.input(&["session"], array, 0), expected);
    let tag = super::json(&expected)["tag"].as_str().unwrap().to_owned();
    assert!(!tag.is_empty());
    optimization(&p, &["on", "--apply"], 0);
    assert_eq!(p.input(&["session"], array, 0), "beta\n");
    assert_eq!(p.input(&["session", "--json"], array, 0), expected);
    assert_eq!(p.input(&["session"], object, 0), expected);
    let conditional = serde_json::json!({"args":["read","item","2"],"if_none_match":tag});
    let unchanged = p.input(&["session"], &conditional.to_string(), 0);
    assert_eq!(super::json(&unchanged)["unchanged"], true);
    let data = [array, r#"["read","missing"]"#, r#"["read","large"]"#, array].join("\n");
    let out = p.input(&["--no-store", "session", "-b", "256"], &data, 2);
    assert!(
        out.starts_with("beta\nbeta\n")
            && out.contains("session request 2")
            && out.contains("session request 3")
            && out.contains("truncated"),
        "{out}"
    );
    let blocked = p.input(&["session"], r#"["native","--","missing"]"#, 2);
    assert!(blocked.contains("session request 1"));
    optimization(&p, &["off", "--apply"], 0);
    assert_eq!(p.input(&["session"], array, 0), expected);
}

#[test]
fn trusted_native_frames_preserve_failure_input_and_request_boundaries() {
    let p = Project::new();
    optimization(&p, &["on", "--apply"], 0);
    #[cfg(windows)]
    let command = [
        "cmd.exe",
        "/d",
        "/c",
        "set /p name=&echo started&echo failure 1>&2&exit /b 7",
    ];
    #[cfg(not(windows))]
    let command = [
        "sh",
        "-c",
        "read name; echo started; echo failure >&2; exit 7",
    ];
    #[cfg(windows)]
    let echo = ["cmd.exe", "/d", "/c", "echo ok"];
    #[cfg(not(windows))]
    let echo = ["sh", "-c", "echo ok"];
    let plan = serde_json::json!({"independent":[command,echo]}).to_string();
    let mut argv = vec!["ye", "native", "--"];
    argv.extend(command);
    let rows = [
        serde_json::json!({"args":argv,"stdin":"input\n"}),
        serde_json::json!({"args":["ye","native","--batch","-"],"stdin":plan}),
        serde_json::json!({"args":["ye","native","--","missing-ye-nop-17335"]}),
        serde_json::json!({"args":["ye","native","--",super::YE,"settings"]}),
        serde_json::json!({"args":["ye","native","--batch","-"],"stdin":"{}"}),
        serde_json::json!({"args":["ye","native","--detail","--","x"]}),
        serde_json::json!({"args":["ye","native","--batch","-"],"stdin":r#"{"independent":[["x"]],"extra":0}"#}),
        serde_json::json!({"args":["cat"]}),
        serde_json::json!({"args":["echo","last"]}),
    ];
    let input = rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let out = p.input(&["--no-store", "tool", "--session"], &input, 0);
    let replies = out.lines().map(super::json).collect::<Vec<_>>();
    assert_eq!(replies.len(), rows.len(), "{out}");
    for (row, code) in replies.iter().zip([7, 7, 127, 2, 2, 2, 2, 0, 0]) {
        assert_eq!(row["code"], code, "{row}");
    }
    assert_eq!(replies[0]["out"].as_str().unwrap().trim(), "started");
    assert!(replies[0]["err"].as_str().unwrap().contains("failure"));
    assert_eq!(
        replies[1]["out"]
            .as_str()
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["started", "ok"]
    );
    assert!(replies[7].get("out").is_none());
    assert_eq!(replies[8]["out"], "last\n");
}

#[test]
fn native_batch_validates_the_entire_plan_before_starting() {
    let p = Project::new();
    #[cfg(windows)]
    let touch = vec!["cmd.exe", "/d", "/c", "echo side-effect>sentinel"];
    #[cfg(not(windows))]
    let touch = vec!["sh", "-c", "echo side-effect>sentinel"];
    for bad in [
        vec![],
        vec!["missing-ye-nop-17335"],
        vec![super::YE, "status"],
        vec!["\0"],
    ] {
        let spec = serde_json::json!([touch, bad]);
        p.input(
            &["native", "--batch", "-", "--jobs", "2"],
            &spec.to_string(),
            2,
        );
        assert!(!p.0.path().join("work/sentinel").exists());
    }
    for args in [
        vec!["native", "--batch", "-", "--", "true"],
        vec!["native", "--jobs", "2", "--", "true"],
        vec!["native", "--batch", "-", "-j", "0"],
        vec!["native", "--batch", "-", "-j", "9"],
        vec!["native", "--batch", "-", "--store"],
    ] {
        p.input(&args, "[]", 2);
    }
}

#[test]
fn native_batch_preserves_both_streams_and_the_first_failure_in_file_order() {
    let p = Project::new();
    #[cfg(windows)]
    let specs = [
        [
            "cmd.exe",
            "/d",
            "/c",
            "echo start&echo first 1>&2&exit /b 7",
        ],
        [
            "cmd.exe",
            "/d",
            "/c",
            "echo middle&echo second 1>&2&exit /b 3",
        ],
        ["cmd.exe", "/d", "/c", "echo last"],
    ];
    #[cfg(not(windows))]
    let specs = [
        ["sh", "-c", "echo start; echo first >&2; exit 7"],
        ["sh", "-c", "echo middle; echo second >&2; exit 3"],
        ["sh", "-c", "echo last"],
    ];
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    for args in &specs {
        let output = std::process::Command::new(args[0])
            .args(&args[1..])
            .output()
            .unwrap();
        stdout.extend(output.stdout);
        stderr.extend(output.stderr);
    }
    let data = serde_json::to_string(&specs).unwrap();
    p.file("jobs.json", &format!("\u{feff}{data}"));
    for n in ["1", "2", "3", "8"] {
        let output = p
            .cmd()
            .args(["native", "--batch", "jobs.json", "-j", n])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(7), "{output:?}");
        assert_eq!(output.stdout, stdout);
        assert_eq!(output.stderr, stderr);
    }
    let text = p.input(
        &["--raw", "native", "--batch", "-", "--jobs", "2"],
        &data,
        7,
    );
    assert_eq!(text.as_bytes(), [stdout, stderr].concat());
}

#[test]
fn plain_session_separates_successes_from_missing_and_partial_results() {
    let p = Project::new();
    p.file("price.py", "def net(qty):\n    return qty * 17\n");
    p.file("pairs", "test(71, 71)\ntest(92, 17)\ntest(84, 84)\n");
    p.file("large", &"abcdefg\n".repeat(100));
    let first = r#"{"args":["read","price.py","1-2"]}"#;
    let last = r#"{"args":["find","test","pairs"]}"#;
    let input = format!("{first}\n{last}");
    assert_eq!(
        p.input(&["session", "--text-only"], &input, 0),
        "def net(qty):\n    return qty * 17\n1 test(71, 71)\n2 test(92, 17)\n3 test(84, 84)\n"
    );
    let bad = [
        r#"{"args":["read","missing"]}"#,
        r#"{"args":["read","large"]}"#,
        r#"{"args":["read","price.py"],"if_none_match":"old"}"#,
        "bad",
        last,
    ];
    let out = p.input(
        &["--no-store", "session", "--text-only", "-b", "256"],
        &bad.join("\n"),
        2,
    );
    assert!(out.starts_with("1 test(71, 71)\n"), "{out}");
    for n in 1..=4 {
        assert!(
            out.contains(&format!("session request {n} (exit 2)")),
            "{out}"
        );
    }
    assert!(
        out.contains("truncated") && out.contains("if_none_match"),
        "{out}"
    );
    for arg in ["--json", "--raw", "--detail", "--store"] {
        p.run(&["session", "--text-only", arg], 2);
    }
}

#[test]
fn py_uses_only_an_explicit_absolute_interpreter_and_forwards_the_arguments() {
    let p = Project::new();
    p.file("item", "new value\n");
    let args = [
        "py",
        "--python-exe",
        super::YE,
        "--",
        "--raw",
        "cat",
        "item",
    ];
    assert!(p.run(&args, 0).contains("new value"));
    p.run(&["py", "--python-exe", "item", "-c", "pass"], 2);
    p.run(&["py", "--python-exe", "missing"], 2);
    let request =
        serde_json::json!({"args":["ye","py","--python-exe",super::YE,"--","--raw","cat","item"]});
    let row = super::json(&p.input(&["tool", "--session"], &request.to_string(), 0));
    assert_eq!(row["code"], 0);
    assert!(row["out"].as_str().unwrap().contains("new value"));
}

#[cfg(windows)]
#[test]
fn wmic_accepts_case_insensitive_classes_and_separate_field_arguments() {
    let p = Project::new();
    let pid = std::process::id();
    let filter = format!("processid={pid}");
    let image = std::env::current_exe().unwrap();
    let name = image.file_name().unwrap().to_string_lossy();
    let name_only = p.run(&["wmic", "process", "where", &filter, "get", "name"], 0);
    assert_eq!(name_only, format!("Name={name}\n"));
    for offset in 1..=3 {
        let adjacent = format!("ProcessId={}", pid ^ offset);
        for fields in ["ProcessId", "Name", "Name,ProcessId"] {
            let row = p.run(&["wmic", "process", "where", &adjacent, "get", fields], 0);
            assert!(row.trim().is_empty(), "{adjacent} returned {row}");
        }
    }
    let expected = p.run(
        &[
            "wmic",
            "process",
            "where",
            &filter,
            "get",
            "Name,ProcessId",
            "/format:list",
        ],
        0,
    );
    assert!(
        expected.contains(&format!("ProcessId={pid}")) && expected.contains("Name="),
        "{expected}"
    );
    for fields in [
        vec!["Name", "ProcessId"],
        vec!["name,", "processid"],
        vec!["Name, ProcessId"],
    ] {
        let mut args = vec!["wmic", "path", "win32_process", "where", &filter, "get"];
        args.extend(fields);
        args.push("/value");
        assert_eq!(p.run(&args, 0), expected);
    }
    assert_eq!(
        p.run(
            &[
                "wmic",
                "path",
                "WIN32_PROCESS",
                "where",
                &filter,
                "get",
                "processid"
            ],
            0
        ),
        format!("ProcessId={pid}\n")
    );
    p.run(&["wmic", "path", "not_an_alias", "get", "x"], 2);
}

#[test]
fn streaming_hash_append_and_compare() {
    let p = Project::new();
    p.file("a", "abc");
    let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert!(p.run(&["hash", "a"], 0).contains(sha));
    assert!(
        p.run(&["Get-FileHash", "-LiteralPath", "a"], 0)
            .contains(&sha.to_uppercase())
    );
    assert!(
        p.input(&["hash", "-a", "sha512", "-"], "abc", 0)
            .starts_with("ddaf35a193617aba")
    );
    p.input(&["append", "a"], "\nline\n", 0);
    p.run(&["append", "a", "line"], 0);
    p.file("b", "LINE\nabc\n");
    assert_eq!(p.run(&["compare", "-i", "a", "b"], 0).trim(), "- line");
    p.run(&["Add-Content", "-Path", "b", "-Value", "line"], 0);
    assert_eq!(p.run(&["compare", "-i", "a", "b"], 0).trim(), "identical");
    p.run(&["hash", "missing"], 2);
}

#[test]
fn archive_limits_apply_to_listing_extraction_and_shortcuts() {
    let p = Project::new();
    let dir = p.0.path().join("work");
    let mut zip = zip::ZipWriter::new(fs::File::create(dir.join("many.zip")).unwrap());
    for n in 0..10_001 {
        zip.start_file(
            format!("{n}.txt"),
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
    }
    zip.finish().unwrap();
    for args in [
        vec!["archive", "many.zip", "--extract", "out"],
        vec!["archive", "many.zip", "--raw"],
        vec!["unzip", "-d", "out", "many.zip"],
        vec!["unzip", "-p", "many.zip"],
    ] {
        assert!(p.run(&args, 2).contains("10000 entries"));
        assert!(!dir.join("out").exists());
    }
    p.file("source/a.txt", "hi");
    p.run(&["archive", "demo.zip", "--create", "source"], 0);
    assert_eq!(p.run(&["--raw", "unzip", "-p", "demo.zip"], 0), "hi");
    p.run(&["unzip", "-d", "out", "demo.zip"], 0);
    p.file("out/a.txt", "keep");
    p.run(&["unzip", "-d", "out", "demo.zip"], 2);
    assert_eq!(fs::read_to_string(dir.join("out/a.txt")).unwrap(), "keep");
    p.run(&["unzip", "-o", "-d", "out", "demo.zip"], 0);
    assert_eq!(fs::read_to_string(dir.join("out/a.txt")).unwrap(), "hi");
}

#[test]
fn archive_roundtrips_and_rejects_traversal() {
    let p = Project::new();
    p.file("tree/sub/name.txt", "text");
    p.file("tree/a.bin", "other");
    let dir = p.0.path().join("work");
    for ext in ["zip", "jar", "tar", "tar.gz"] {
        let name = format!("arc.{ext}");
        let out = format!("out-{ext}");
        p.run(&["archive", &name, "--create", "tree"], 0);
        p.run(&["archive", &name, "--create", "tree"], 2);
        let summary = p.run(&["archive", &name, "--summary", "-g", "*.txt"], 0);
        assert!(
            summary.contains("1 file") && summary.contains("4 bytes"),
            "{summary}"
        );
        p.run(&["archive", &name, "--extract", &out], 0);
        assert_eq!(
            fs::read_to_string(dir.join(&out).join("sub/name.txt")).unwrap(),
            "text"
        );
        p.run(&["archive", &name, "--extract", &out], 2);
    }
    let mut z = zip::ZipWriter::new(fs::File::create(dir.join("bad.zip")).unwrap());
    z.start_file("../escaped", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.finish().unwrap();
    p.run(&["archive", "bad.zip", "--extract", "unsafe"], 2);
    assert!(!dir.join("escaped").exists() && !dir.join("unsafe").exists());
}

#[test]
fn variable_pipelines_create_and_move_files() {
    let p = Project::new();
    p.run(
        &[
            "mkdir",
            "-ItemType",
            "Directory",
            "-Force",
            "-Path",
            "out/dir",
        ],
        0,
    );
    let script = "$file = Join-Path 'out/dir' 'test log'; 'alpha' | Set-Content $file; 'beta' | Add-Content $file; $lines = Get-Content $file; $lines | Select-Object -Last 1";
    assert_eq!(p.run(&["shell", "powershell", script], 0).trim(), "beta");
    p.run(
        &["mv", "-Path", "out/dir/test log", "-Destination", "log"],
        0,
    );
    assert_eq!(p.run(&["tail", "-n", "1", "log"], 0).trim(), "beta");
    p.run(&["New-Item", "-Type", "Directory", "-Path", "target"], 0);
    p.run(
        &["Move-Item", "-LiteralPath", "log", "-Destination", "target"],
        0,
    );
    assert_eq!(
        p.run(&["Get-Content", "target/log", "-Head", "1"], 0)
            .trim(),
        "alpha"
    );
    assert_eq!(
        p.run(&["shell", "powershell", "$s='ok'; Write-Output '$s' $s"], 0)
            .trim(),
        "$s\nok"
    );
}

#[test]
fn shorter_lookups_preserve_results_and_failure_codes() {
    let p = Project::new();
    p.file("item.txt", "first\nsecond\n");
    p.file("big.txt", &"large\n".repeat(500));
    assert_eq!(
        p.run(&["auto", "rg", "-F", "first", "item.txt"], 0),
        "first\n"
    );
    let f = ["doctor", "--only", "--require", "ye-nonexistent-tool-x24"];
    assert_eq!(p.run(&f, 1), "missing ye-nonexistent-tool-x24\n");
    p.run(&["doctor", "--only"], 2);
    let input = [
        r#"{"args":["read","item.txt","2-2"],"text_only":true}"#,
        r#"{"args":["read","big.txt"],"text_only":true}"#,
        r#"{"args":["read","absent"],"text_only":true}"#,
        r#"{"args":["read","item.txt"],"text_only":true,"if_none_match":"invalid"}"#,
        r#"{"args":["read","item.txt"]}"#,
    ];
    let output = p.input(&["session", "-b", "256"], &input.join("\n"), 0);
    let rows = output.lines().map(super::json).collect::<Vec<_>>();
    assert_eq!(rows.len(), input.len());
    assert_eq!(rows[0], "second");
    assert_eq!(rows[1]["truncated"], true);
    assert_eq!(rows[2]["code"], 2);
    assert_eq!(rows[3]["code"], 2);
    assert!(rows[4]["tag"].is_string());
    p.file("code.py", "def first():\n    return 17\n");
    p.file("ye.tasks.json", r#"{"survey":[["read","code.py","1-2"],["read","item.txt","2-2"]],"other":["find","second","item.txt"]}"#);
    assert_eq!(
        p.run(&["task", "--text-only", "survey"], 0),
        "def first():\n    return 17\nsecond\n"
    );
    p.run(&["task", "--text-only", "other"], 2);
    assert_eq!(
        p.run(&["brief", "--text-only", "Explain first in code.py"], 0),
        "def first():\n    return 17\n"
    );
    let multiple = p.run(&["brief", "--text-only", "Review code.py and item.txt"], 0);
    assert!(
        multiple.contains("code.py") && multiple.contains("item.txt"),
        "{multiple}"
    );
}

#[test]
fn direct_rg_numbering_and_context_use_native_separators() {
    let p = Project::new();
    p.file("a.txt", "first\none:1\nsecond\nx\nthird\none:1\nlast\n");
    assert_eq!(
        p.run(&["rg", "-nF", "one", "a.txt"], 0),
        "2:one:1\n6:one:1\n"
    );
    assert_eq!(p.run(&["rg", "one", "a.txt"], 0), "one:1\none:1\n");
    for flags in [vec!["-n"], vec!["-inF"], vec!["--line-number", "-C", "1"]] {
        let mut direct = vec!["rg"];
        direct.extend(flags);
        direct.extend(["one", "a.txt"]);
        let mut auto = vec!["auto"];
        auto.extend(&direct);
        assert_eq!(p.run(&auto, 0), p.run(&direct, 0));
    }
    assert_eq!(
        p.run(&["rg", "--line-number", "-C", "1", "one", "a.txt"], 0),
        "1-first\n2:one:1\n3-second\n--\n5-third\n6:one:1\n7-last\n"
    );
    assert_eq!(p.run(&["rg", "-c", "one", "a.txt"], 0), "2\n");
    assert!(p.run(&["rg", "-n", "nomatch", "a.txt"], 1).is_empty());
    p.file("empty.txt", "first\n\nlast\n");
    assert_eq!(p.run(&["rg", "^$", "empty.txt"], 0), "\n");
    p.file("empty.txt", "\n\nend\n");
    assert_eq!(p.run(&["rg", "^$|end", "empty.txt"], 0), "\n\nend\n");
    assert_eq!(
        p.run(&["find", "-n", "one", "a.txt"], 0),
        "2 one:1\n6 one:1\n"
    );
}

#[test]
fn search_compatibility_and_safe_routing() {
    let p = Project::new();
    assert!(p.run(&["rg", "--help"], 0).contains("--files"));
    p.file("data/a.txt", "héllo world\n");
    p.file("data/b.txt", "héllo again\n");
    p.file("data/.ignore", "extra\n");
    p.file("data/extra", "other\n");
    let result = p.run(
        &[
            "rg",
            "-in",
            "HÉLLO",
            "data",
            "-g",
            "!b.txt",
            "--max-columns",
            "3",
            "--max-columns-preview",
        ],
        0,
    );
    assert!(
        result.contains("hél…") && !result.contains("again") && !result.contains("b.txt"),
        "{result}"
    );
    assert!(
        p.run(&["rg", "--files", "data", "--no-ignore"], 0)
            .contains("extra")
    );
    assert!(
        p.run(
            &[
                "route", "--agent", "--plan", "--", "rg", "-n", "hello", "data"
            ],
            0
        )
        .contains("ye find")
    );
    assert!(
        p.run(
            &[
                "route", "--agent", "--plan", "--", "rg", "-P", "hello", "data"
            ],
            0
        )
        .contains("native fallback")
    );
    assert!(
        p.run(&["route", "--agent", "--", "Get-FileHash", "data/a.txt"], 0)
            .contains("a.txt")
    );
}

#[test]
fn watch_and_process_snapshots() {
    let p = Project::new();
    p.file("one", "none\n");
    p.file("two", "DONE\n");
    assert!(
        p.run(&["watch", "one", "two", "--until", "DONE", "-t", "2"], 0)
            .contains("two")
    );
    p.run(&["watch", "one", "two", "--fail", "DONE", "-t", "2"], 1);
    assert!(
        p.run(&["process", "--pid", &std::process::id().to_string()], 0)
            .contains(&std::process::id().to_string())
    );
    assert!(p.run(&["sys"], 0).contains("RAM"));
    p.run(&["watch", "--pid", "0"], 2);
}

#[test]
fn csv_import_export_and_filter() {
    let p = Project::new();
    p.file("d.csv", "name,x\n\"a,b\",1\nc,2\n");
    let data = p.run(&["--raw", "csv", "import", "d.csv"], 0);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&data).unwrap()[0]["name"],
        "a,b"
    );
    let csv = p.input(&["--raw", "csv", "export", "-"], &data, 0);
    assert_eq!(csv.trim(), "name,x\n\"a,b\",1\nc,2");
    assert_eq!(
        p.run(&["csv", "filter", "x", "^2$", "d.csv", "--regex"], 0)
            .trim(),
        "name,x\nc,2"
    );
    p.run(
        &[
            "shell",
            "powershell",
            "Import-Csv d.csv | Export-Csv -NoTypeInformation -Path out.csv",
        ],
        0,
    );
    assert!(p.run(&["csv", "import", "out.csv"], 0).contains("a,b"));
}

#[test]
fn python_launchers_preserve_arguments_and_exit_status() {
    let p = Project::new();
    let bin = p.0.path().join("test programs");
    fs::create_dir(&bin).unwrap();
    for name in ["py", "uv"] {
        let exe = bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        fs::hard_link(super::YE, &exe)
            .or_else(|_| fs::copy(super::YE, &exe).map(|_| ()))
            .unwrap();
        let run = |args: &[&str], code| {
            super::check(
                p.cmd()
                    .env("PATH", &bin)
                    .args(["--no-store", name])
                    .args(args)
                    .output()
                    .unwrap(),
                code,
            )
        };
        assert_eq!(
            run(&["--version"], 0).trim(),
            concat!("ye ", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(
            run(&["shell", "powershell", "'spaces & symbols'"], 0).trim(),
            "spaces & symbols"
        );
        assert!(run(&["shell", "powershell", "exit 17"], 17).contains("exit 17"));
    }
}

#[test]
fn rename_stays_in_the_same_directory_and_never_overwrites() {
    let p = Project::new();
    let root = p.0.path().join("work");
    p.file("folder/a [1].txt", "original");
    p.file("folder/taken", "keep");
    p.file("folder/nested/inside", "unchanged");
    let source = "folder/a [1].txt";
    p.run(&["Rename-Item", source, "preview.txt", "-WhatIf"], 0);
    p.run(&["Rename-Item", source, "-NewName", "-WhatIf"], 2);
    assert!(!root.join("folder/preview.txt").exists());
    for name in [
        "taken",
        "nested",
        "../away",
        r"..\away",
        "nested/file",
        ".",
        "..",
        "",
    ] {
        p.run(&["Rename-Item", source, "-NewName", name, "-Force"], 2);
        assert_eq!(fs::read_to_string(root.join(source)).unwrap(), "original");
    }
    assert_eq!(
        fs::read_to_string(root.join("folder/taken")).unwrap(),
        "keep"
    );
    p.run(&["Rename-Item", source, "two", "three"], 2);
    let item = super::json(&p.run(
        &[
            "rename-item",
            "-LiteralPath",
            source,
            "-NewName",
            "new β.txt",
            "-PassThru",
        ],
        0,
    ));
    assert_eq!(item["Name"], "new β.txt");
    assert!(!root.join(source).exists());
    assert_eq!(
        fs::read_to_string(root.join("folder/new β.txt")).unwrap(),
        "original"
    );
    assert_eq!(
        p.run(&["Rename-Item", "-Path", "folder/nested", "subdir"], 0),
        ""
    );
    assert!(root.join("folder/subdir/inside").is_file());
    assert_eq!(p.run(&["shell", "powershell", "Get-Item 'folder/new β.txt' | ren -NewName done -PassThru | Select-Object -ExpandProperty Name"], 0).trim(), "done");
}

#[test]
fn item_properties_support_named_fields_and_pipelines() {
    let p = Project::new();
    p.file("file [1].txt", "abc");
    p.file("file 2.txt", "12345");
    let item = super::json(&p.run(
        &[
            "get-itemproperty",
            "-LiteralPath",
            "file [1].txt",
            "-Name",
            "name,LENGTH,BaseName,IsReadOnly",
        ],
        0,
    ));
    assert_eq!(
        item,
        serde_json::json!({"Name":"file [1].txt", "Length":3, "BaseName":"file [1]", "IsReadOnly":false})
    );
    let script = "Get-ItemProperty -Path '*.txt' -Name Length | Measure-Object Length -Sum";
    assert_eq!(
        super::json(&p.run(&["shell", "powershell", script], 0))["Sum"],
        8.0
    );
    let script = "Get-Item 'file 2.txt' | gp -Name Name | Select-Object -ExpandProperty Name";
    assert_eq!(
        p.run(&["shell", "powershell", script], 0).trim(),
        "file 2.txt"
    );
    p.run(&["Get-ItemProperty", "file 2.txt", "-Name", "Missing"], 2);
    assert_eq!(
        p.run(
            &["Get-ItemProperty", "absent", "-EA", "SilentlyContinue"],
            0
        ),
        ""
    );
}

#[cfg(windows)]
#[test]
fn registry_item_properties_are_typed_and_work_without_powershell() {
    let p = Project::new();
    let path = r"HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let output = p
        .cmd()
        .env("PATH", "")
        .args([
            "--no-store",
            "Get-ItemProperty",
            "-LiteralPath",
            path,
            "-Name",
            "CurrentBuildNumber,CurrentMajorVersionNumber",
        ])
        .output()
        .unwrap();
    let item = super::json(&super::check(output, 0));
    assert!(item["CurrentBuildNumber"].is_string());
    assert!(item["CurrentMajorVersionNumber"].is_u64());
    assert_eq!(item.as_object().unwrap().len(), 2);
    let pattern = r"Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows NT\CurrentVersio?";
    let wildcard = super::json(&p.run(
        &[
            "--no-store",
            "Get-ItemProperty",
            pattern,
            "-Name",
            "CurrentBuildNumber",
        ],
        0,
    ));
    assert_eq!(item["CurrentBuildNumber"], wildcard["CurrentBuildNumber"]);
    p.run(
        &[
            "--no-store",
            "Get-ItemProperty",
            "-LiteralPath",
            pattern,
            "-Name",
            "CurrentBuildNumber",
        ],
        2,
    );
    p.run(
        &[
            "--no-store",
            "Get-ItemProperty",
            path,
            "-Name",
            "MissingYeTestValue",
        ],
        2,
    );
}

#[test]
fn external_wrapper_errors_and_native_help() {
    let p = Project::new();
    for command in [
        "hash",
        "probe",
        "gpu",
        "append",
        "sys",
        "screenshot",
        "py",
        "uv",
        "cargo",
        "fmt",
        "compare",
        "process",
        "archive",
        "java",
    ] {
        assert!(
            p.run(&[command, "--help"], 0).contains("Usage:"),
            "{command}"
        );
    }
    p.run(&["probe", "missing.mp4"], 2);
    p.run(&["inspect", "missing.mp4", "--metadata"], 2);
    p.run(&["gpu", "--fields", "--help bad"], 2);
    p.run(&["screenshot", "test.png", "--region", "0,0,-1,2"], 2);
    p.run(&["screenshot", "test.png", "--window", "0"], 2);
    p.run(
        &[
            "screenshot",
            "test.png",
            "--window",
            "1",
            "--region",
            "0,0,1,1",
        ],
        2,
    );
    assert!(!p.0.path().join("work/test.png").exists());
    p.run(&["java", "--jdk", "missing", "javap", "Example"], 127);
}

#[test]
fn fast_search_preserves_options_and_rg_translation() {
    let p = Project::new();
    p.file("dir/one.txt", "first\nhéllo\nlast\n");
    p.file("dir/other.rs", "héllo\n");
    let args = ["-n", "-g", "*.txt", "héllo", "dir"];
    let direct = p.run(&[&["find"][..], &args].concat(), 0);
    let routed = p.run(&[&["route", "--agent", "--", "rg"][..], &args].concat(), 0);
    assert_eq!(direct, routed);
    assert!(direct.contains("2 héllo") && !direct.contains("other.rs"));
    let raw = p.run(&["--raw", "find", "héllo", "dir/one.txt"], 0);
    assert_eq!(raw, p.run(&["find", "héllo", "dir/one.txt", "--raw"], 0));
    assert!(p.run(&["find", "--help"], 0).contains("--max-columns"));
    p.run(&["find", "--unsupported", "dir"], 2);
    assert!(
        p.run(
            &["route", "--agent", "--plan", "--", "rg", "--files", "dir"],
            0
        )
        .contains("ye files")
    );
}

#[test]
fn searches_honor_nested_and_global_rules_without_a_repository() {
    let p = Project::new();
    p.file("src/top.txt", "hit top\n");
    p.file("src/sub/nested.txt", "hit nested\n");
    p.file("src/sub/keep.txt", "hit keep\n");
    p.file("src/sub/other.txt", "hit other\n");
    p.file("config", "[core]\nexcludesfile = global.rules\n");
    p.file("global.rules", "top.txt\n");
    let search = || {
        let out = p
            .cmd()
            .env("GIT_CONFIG_GLOBAL", "config")
            .args(["find", "-g", "*.txt", "hit", "src"])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let initial = search();
    assert!(!initial.contains("hit top") && initial.contains("hit nested"));
    p.file("src/sub/.ignore", "nested.txt\n");
    p.file("src/sub/.gitignore", "other.txt\n");
    let filtered = search();
    assert!(filtered.contains("hit keep"));
    assert!(!filtered.contains("hit top"));
    assert!(!filtered.contains("hit nested") && !filtered.contains("hit other"));
    p.file("src/sub/.git/info/exclude", "keep.txt\n");
    assert_eq!(search().trim(), "No matches");
    assert!(
        p.run(&["find", "--no-ignore", "hit", "src"], 0)
            .contains("hit keep")
    );
}

#[test]
fn simple_search_matches_full_parser_and_respects_parent_ignores() {
    let p = Project::new();
    p.file(".ignore", "src/ignored.txt\n");
    p.file("src/ignored.txt", "X.Y ignored\n");
    p.file("src/one.txt", "x.y found\nxay wrong\n");
    p.file("src/two.rs", "X.Y rust\n");
    let args = ["-F", "-i", "--glob", "*.txt", "-g", "*.rs", "X.Y", "src"];
    let expected = p.run(&[&["--budget", "4000", "find"][..], &args].concat(), 0);
    assert!(expected.contains("found") && expected.contains("rust"));
    assert!(!expected.contains("ignored") && !expected.contains("wrong"));
    for prefix in [&["find"][..], &["route", "--agent", "--", "rg"]] {
        assert_eq!(p.run(&[prefix, &args].concat(), 0), expected);
    }
    assert_eq!(
        p.run(&["find", "x.y", "./src/one.txt", "-F"], 0),
        p.run(&["find", "-F", "x.y", "./src/one.txt"], 0)
    );
    p.run(&["find", "-i", "-i", "value"], 2);
    p.run(&["route", "--agent", "--"], 2);
}

#[test]
fn json_module_formats_unicode_and_preserves_member_order() {
    let p = Project::new();
    p.file("data.json", r#"{"z":[true,"☀🌿"],"a":123}"#);
    let run = |args: &[&str]| {
        super::check(
            p.cmd()
                .env("PATH", "")
                .args(["python", "-m", "json.tool"])
                .args(args)
                .output()
                .unwrap(),
            0,
        )
    };
    let pretty = run(&["data.json"]);
    assert_eq!(
        pretty.trim(),
        "{\n    \"z\": [\n        true,\n        \"\\u2600\\ud83c\\udf3f\"\n    ],\n    \"a\": 123\n}"
    );
    let compact = run(&["--sort-keys", "--compact", "--no-ensure-ascii", "data.json"]);
    assert_eq!(compact.trim(), r#"{"a":123,"z":[true,"☀🌿"]}"#);
}

#[test]
fn zip_list_uses_directory_and_preserves_member_order() {
    let p = Project::new();
    let mut z = zip::ZipWriter::new(fs::File::create(p.0.path().join("work/x.jar")).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    z.add_directory("nested", options).unwrap();
    for entry in ["nested/b.txt", "nested/a.txt", "root.class"] {
        z.start_file(entry, options).unwrap();
    }
    z.finish().unwrap();
    let names = p.run(&["--raw", "archive", "x.jar"], 0);
    assert_eq!(names, "nested/\nnested/b.txt\nnested/a.txt\nroot.class\n");
    assert_eq!(
        p.run(&["--raw", "archive", "x.jar", "-g", "*.txt"], 0),
        "nested/b.txt\nnested/a.txt\n"
    );
    assert!(
        p.run(&["archive", "x.jar", "--summary"], 0)
            .contains("3 files")
    );
}

#[test]
fn zip_listing_checks_local_names_on_both_sides_of_buffer_limit() {
    use std::io::Write;
    let p = Project::new();
    let dir = p.0.path().join("work");
    for size in [16, 300_000] {
        let archive = format!("{size}.zip");
        let path = dir.join(&archive);
        let mut z = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        z.start_file("data.bin", options).unwrap();
        z.write_all(&vec![0; size]).unwrap();
        z.finish().unwrap();
        assert_eq!(p.run(&["--raw", "archive", &archive], 0), "data.bin\n");
        let mut bytes = fs::read(&path).unwrap();
        bytes[30] = b'x';
        fs::write(&path, bytes).unwrap();
        p.run(&["--raw", "archive", &archive], 2);
    }
}

#[test]
fn probe_falls_back_for_incomplete_containers() {
    let p = Project::new();
    p.file("broken.mp4", "not a valid container");
    for args in [
        &["probe", "broken.mp4"][..],
        &["inspect", "broken.mp4", "--metadata"],
    ] {
        let out = p.cmd().env("PATH", "").args(args).output().unwrap();
        assert!(super::check(out, 2).contains("ffprobe"));
    }
}

#[test]
fn mp4_fast_path_agrees_with_ffprobe_and_preserves_frame_bytes() {
    let (Ok(ffmpeg), Ok(ffprobe)) = (which::which("ffmpeg"), which::which("ffprobe")) else {
        return;
    };
    let p = Project::new();
    let work = p.0.path().join("work");
    let sample = std::process::Command::new(&ffmpeg)
        .current_dir(&work)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=duration=1:size=160x90:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=1",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-c:a",
            "aac",
            "video.mp4",
        ])
        .output()
        .unwrap();
    if !sample.status.success()
        && String::from_utf8_lossy(&sample.stderr).contains("Unknown encoder")
    {
        return;
    }
    super::check(sample, 0);
    let expected = std::process::Command::new(ffprobe)
        .current_dir(&work)
        .args([
            "-v",
            "error",
            "-of",
            "json",
            "-show_format",
            "-show_streams",
            "video.mp4",
        ])
        .output()
        .unwrap();
    let info = super::json(&super::check(expected, 0));
    let actual = super::check(
        p.cmd()
            .env("PATH", "")
            .args(["probe", "video.mp4"])
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(p.run(&["inspect", "video.mp4", "--metadata"], 0), actual);
    for key in ["size", "duration", "bit_rate"] {
        assert!(
            actual.contains(info["format"][key].as_str().unwrap()),
            "{key} {actual}"
        );
    }
    for (index, stream) in info["streams"].as_array().unwrap().iter().enumerate() {
        let line = actual.lines().nth(index + 1).unwrap();
        for key in [
            "codec_name",
            "duration",
            "bit_rate",
            "avg_frame_rate",
            "nb_frames",
            "pix_fmt",
            "sample_rate",
        ] {
            if (key == "avg_frame_rate" || key == "nb_frames") && index != 0 {
                continue;
            }
            if let Some(value) = stream[key].as_str() {
                assert!(line.contains(value), "{line} missing {key}={value}");
            }
        }
    }
    let common = [
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-ss",
        "0.2",
        "-i",
        "video.mp4",
        "-frames:v",
        "1",
        "-q:v",
        "3",
    ];
    super::check(
        std::process::Command::new(ffmpeg)
            .current_dir(&work)
            .args(common)
            .arg("expected.jpg")
            .output()
            .unwrap(),
        0,
    );
    super::check(
        p.cmd()
            .arg("ffmpeg")
            .args(common)
            .arg("actual.jpg")
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(
        fs::read(work.join("expected.jpg")).unwrap(),
        fs::read(work.join("actual.jpg")).unwrap()
    );
}
