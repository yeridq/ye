use super::{Project, json};
use std::collections::BTreeSet;

#[test]
fn shell_predicates_and_eval_keep_argument_boundaries_and_exit_status() {
    let p = Project::new();
    for (left, op, right, code) in [
        ("-5", "-lt", "-4", 0),
        ("02", "-eq", "+2", 0),
        ("-2", "-ge", "8", 1),
        ("hello there", "=", "hello there", 0),
        ("x", "!=", "x", 1),
        ("a", "==", "*", 1),
    ] {
        p.run(&["[", left, op, right, "]"], code);
        p.run(&["tool", "test", left, op, right], code);
    }
    p.run(&["[", "-z", "", "]"], 0);
    p.run(&["[", "-n", "", "]"], 1);
    p.run(&["[", "]"], 1);
    assert_eq!(p.run(&["eval", "echo", "$((12+4))"], 0), "16\n");
    assert_eq!(
        p.run(&["eval", "value=17; printf '%s' \"$value\""], 0),
        "17"
    );
    p.run(&["eval", "false"], 1);
}

#[test]
fn disk_usage_counts_allocation_and_skips_duplicate_links() {
    let p = Project::new();
    p.file("set/a", "small");
    p.file("set/b", "small");
    p.file("set/empty", "");
    let dir = p.0.path().join("work/set");
    std::fs::hard_link(dir.join("a"), dir.join("c")).unwrap();
    let output = p.run(&["du", "-a", "set"], 0);
    assert_eq!(output.lines().count(), 4, "{output}");
    assert!(output.contains("0\tset/empty\n"), "{output}");
    let sizes = output
        .lines()
        .map(|line| line.split_once('\t').unwrap().0.parse::<usize>().unwrap())
        .collect::<Vec<_>>();
    assert!(sizes[3] >= sizes[..3].iter().sum::<usize>(), "{output}");
    assert_eq!(
        p.run(&["du", "-s", "set"], 0),
        format!("{}\tset\n", sizes[3])
    );
    assert_eq!(p.run(&["du", "-h", "set/empty"], 0), "0\tset/empty\n");
    p.run(&["df", "missing-drive-folder"], 2);
}

#[test]
fn version_reuse_rejects_arbitrary_programs_and_mixed_arguments() {
    let p = Project::new();
    let requests = [
        r#"{"args":["ye","uv","run","x"],"reuse_version":true}"#,
        r#"{"args":["ye","py","--version"],"reuse_version":true}"#,
        r#"{"args":["ye","uv","--version","script.py"],"reuse_version":true}"#,
        r#"{"args":["ye","uv","--version"],"reuse_version":true,"stdin":"input"}"#,
        r#"{"args":["ye","uv","--version"],"reuse_version":true,"raw":true}"#,
        r#"{"args":["echo","next"]}"#,
    ];
    let text = p.input(
        &["--no-store", "tool", "--session"],
        &requests.join("\n"),
        0,
    );
    let rows = text.lines().map(json).collect::<Vec<_>>();
    assert_eq!(rows.len(), requests.len());
    assert!(rows[..5].iter().all(|r| r["code"] == 2));
    assert_eq!(rows[5]["out"], "next\n");
}

#[test]
fn trusted_tool_sessions_isolate_requests_and_preserve_binary_streams() {
    let p = Project::new();
    p.file("folder/item", "ok\n");
    let input = [
        r#"{"args":["head","-n","1"],"stdin":"first\nsecond\n"}"#,
        r#"{"args":["cat"]}"#,
        r#"{"args":["tee","blob"],"stdin_base64":"AP8K"}"#,
        r#"{"args":["cat","blob"]}"#,
        r#"{"args":["cat","missing","folder/item"]}"#,
        r#"{"args":["Set-Location","folder"]}"#,
        r#"{"args":["Test-Path","folder/item"]}"#,
        r#"{"args":["shell","bash","x=private; echo $x"]}"#,
        r#"{"args":["shell","bash","echo x=$x"]}"#,
        r#"{"args":["shell","powershell","'go'.ToUpper()"]}"#,
        r#"{"args":["tool","test","-f","folder/item"]}"#,
        r#"{"args":["echo","invalid"],"stdin":"","stdin_base64":""}"#,
        r#"{"args":["time","timeout","1","cat"]}"#,
        r#"{"args":["Get-Content","folder/item"]}"#,
        r#"{"args":["Set-Content","folder/item","fresh"]}"#,
        r#"{"args":["Get-Content","folder/item"]}"#,
        r#"{"args":["true"]}"#,
        r#"{"args":["echo","end"]}"#,
    ];
    let out = p.input(&["--no-store", "tool", "--session"], &input.join("\n"), 0);
    let rows = out.lines().map(json).collect::<Vec<_>>();
    assert_eq!(rows.len(), input.len(), "{out}");
    assert_eq!(rows[0]["out"], "first\n");
    assert_eq!(rows[1], serde_json::json!({"code":0}));
    assert_eq!(rows[2]["out_base64"], "AP8K");
    assert_eq!(rows[3]["out_base64"], "AP8K");
    assert_eq!(rows[4]["code"], 1);
    assert_eq!(rows[4]["out"], "ok\n");
    assert!(rows[4]["err"].as_str().unwrap().contains("missing"));
    assert_eq!(rows[5]["code"], 0);
    assert_eq!(rows[6]["out"], "True\n");
    assert_eq!(rows[7]["out"], "private\n");
    assert_eq!(rows[8]["out"], "x=\n");
    assert_eq!(rows[9]["out"], "GO\n");
    assert_eq!(rows[10]["code"], 0);
    assert_eq!(rows[11]["code"], 2);
    assert_eq!(rows[12]["code"], 2);
    assert_eq!(rows[13]["out"], "ok\n");
    assert_eq!(rows[14]["code"], 0);
    assert_eq!(rows[15]["out"], "fresh\n");
    assert_eq!(rows[16]["code"], 0);
    assert_eq!(rows[17]["out"], "end\n");
    let blocked = p.input(&["session"], r#"{"args":["tool","--session"]}"#, 0);
    assert_eq!(json(&blocked)["code"], 2);
    p.run(&["tool", "--session", "cat"], 2);
    p.run(&["tool", "--session", "--capture"], 2);
}

#[test]
fn tool_sessions_can_repeat_checks_without_sharing_stdin_or_stale_files() {
    let p = Project::new();
    let child = super::YE;
    p.file("before.txt", "old\n");
    let checks = serde_json::json!([[child, "--raw", "cat", "before.txt"]]);
    p.file("plan.json", &checks.to_string());
    let input = [
        serde_json::json!({"args":["ye","read","before.txt"]}),
        serde_json::json!({"args":["Set-Content","before.txt","new"]}),
        serde_json::json!({"args":["ye","read","before.txt"]}),
        serde_json::json!({"args":["ye","run","--",child,"--raw","cat"]}),
        serde_json::json!({"args":["ye","test","--",child,"--raw","cat","before.txt"]}),
        serde_json::json!({"args":["ye","build","-f","plan.json"]}),
        serde_json::json!({"args":["ye","verify","-f","plan.json"]}),
        serde_json::json!({"args":["ye","run","--",child,"cat","missing"]}),
        serde_json::json!({"args":["ye","batch"]}),
        serde_json::json!({"args":["ye","logs","-"]}),
        serde_json::json!({"args":["ye","--raw","read","before.txt"]}),
        serde_json::json!({"args":["ye","tool","--session"]}),
        serde_json::json!({"args":["ye","find","new","before.txt"]}),
        serde_json::json!({"args":["ye","read","before.txt"],"stdin":"wrong"}),
    ];
    let lines = input
        .iter()
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let out = p.input(&["tool", "--session"], &lines, 0);
    let rows = out.lines().map(json).collect::<Vec<_>>();
    assert_eq!(rows.len(), input.len(), "{out}");
    for (r, code) in rows.iter().zip([0, 0, 0, 0, 0, 0, 0, 1, 2, 2, 2, 2, 0, 2]) {
        assert_eq!(r["code"], code, "{out}");
    }
    assert_eq!(rows[0]["out"], "old\n");
    assert_eq!(rows[2]["out"], "new\n");
    assert!(rows[4]["out"].as_str().unwrap().contains("new"));
    assert!(rows[7]["out"].as_str().unwrap().contains("missing"));
    assert_eq!(rows[12]["out"], "1 new\n");
}

#[test]
#[cfg(windows)]
fn tool_session_uses_the_local_gh_cli_for_an_explicit_repository() {
    use std::{io::Write, process::Stdio};
    let p = Project::new();
    p.file("tools/gh.cmd", "@type feed.json\r\n");
    p.file(
        "feed.json",
        r#"[{"number":451,"title":"fixture title","author":{"login":"tester"},"labels":[{"name":"bug"}],"url":"https://example.invalid/451"}]"#,
    );
    let mut child = p
        .cmd()
        .env("PATH", p.0.path().join("work/tools"))
        .args(["tool", "--session"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let frames = [
        r#"{"args":["ye","gh","issue","-R","fixture/demo","--limit","1"]}"#,
        r#"{"args":["ye","gh","issue"]}"#,
        r#"{"args":["echo","ready"]}"#,
    ];
    child
        .stdin
        .take()
        .unwrap()
        .write_all(frames.join("\n").as_bytes())
        .unwrap();
    let output = super::check(child.wait_with_output().unwrap(), 0);
    let rows = output.lines().map(json).collect::<Vec<_>>();
    assert_eq!(
        rows[0]["out"],
        "#451 @tester bug fixture title https://example.invalid/451\n"
    );
    assert_eq!(rows[1]["code"], 2);
    assert_eq!(rows[2]["out"], "ready\n");
}

#[test]
fn tool_session_bounds_text_and_keeps_raw_data_and_subsequent_frames_intact() {
    let p = Project::new();
    let input = (1..=700).map(|i| format!("row {i}\n")).collect::<String>();
    p.file("rows.txt", &input);
    let frames = [
        r#"{"args":["cat","rows.txt"]}"#,
        r#"{"args":["cat","rows.txt"],"raw":true}"#,
        r#"{"args":["ye","jdiff","-","rows.txt"]}"#,
        r#"{"args":["ye","jdiff","rows.txt","-"]}"#,
        r#"{"args":["ye","read","absent.txt"]}"#,
        r#"{"args":["echo","ready"]}"#,
        r#"{"args":["ye","auto","rg","-F","row 700","rows.txt"]}"#,
        r#"{"args":["ye","auto","rg","--unsupported-in-session"]}"#,
        r#"{"args":["echo","done"]}"#,
    ];
    let output = p.input(&["tool", "--session"], &frames.join("\n"), 0);
    let rows = output.lines().map(json).collect::<Vec<_>>();
    assert_eq!(rows.len(), frames.len());
    assert_eq!(rows[0]["truncated"], true);
    assert!(rows[0]["out"].as_str().unwrap().chars().count() <= 1200);
    assert_eq!(rows[1]["out"], input);
    assert!(rows[1].get("truncated").is_none());
    for row in &rows[2..5] {
        assert_eq!(row["code"], 2);
        assert!(row["err"].is_string());
    }
    assert_eq!(rows[5]["out"], "ready\n");
    assert_eq!(rows[6]["out"], "row 700\n");
    assert_eq!(rows[7]["code"], 2);
    assert!(rows[7]["err"].as_str().unwrap().contains("standalone"));
    assert_eq!(rows[8]["out"], "done\n");
}

#[test]
fn tool_session_rejects_bad_frames_without_consuming_the_next_command() {
    let p = Project::new();
    let input = format!(
        "{}\nnot JSON\n{}\n",
        "x".repeat(1024 * 1024 + 4),
        r#"{"args":["printf","%s","ok"]}"#
    );
    let output = p.input(&["tool", "--session"], &input, 0);
    let rows = output.lines().map(json).collect::<Vec<_>>();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["code"], 2);
    assert_eq!(rows[1]["code"], 2);
    assert_eq!(rows[2]["out"], "ok");
}

#[test]
fn native_cat_continues_after_missing_operands_and_reports_one() {
    let p = Project::new();
    p.file("first", "first\n");
    p.file("-end", "last\n");
    for prefix in [&["cat"][..], &["tool", "cat"][..]] {
        let out = p
            .cmd()
            .args(prefix)
            .args(["--", "first", "missing.txt", "-end"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert_eq!(out.stdout, b"first\nlast\n");
        assert_eq!(out.stderr, b"cat: missing.txt: No such file or directory\n");
    }
    assert!(p.run(&["cat", "missing.txt"], 1).contains("missing.txt"));
}

#[test]
fn powershell_string_members_are_evaluated_only_outside_literals() {
    let p = Project::new();
    for prefix in [
        &["powershell", "-NoProfile", "-Command"][..],
        &["shell", "powershell"][..],
        &["tool", "powershell", "-c"][..],
    ] {
        for (script, expected) in [
            ("'go'.ToUpper()", "GO"),
            ("'1'+ 'test'.ToUpper()", "1TEST"),
            ("'a+b' + ' c '.Trim().ToUpper() + 3", "a+bC3"),
            ("$x='left'; $x + 'RIGHT'.ToLower()", "leftright"),
            ("'straße'.ToUpperInvariant()", "STRAßE"),
            ("'ΣΟΣ'.ToLowerInvariant()", "σοσ"),
            ("'İıiI'.ToLowerInvariant()", "İıii"),
            ("'İıiI'.ToUpperInvariant()", "İıII"),
            ("'🦉'.ToUpperInvariant().Length", "2"),
            ("'go.ToUpper()'", "go.ToUpper()"),
            ("'  don''t-stop '.Trim().ToUpper()", "DON'T-STOP"),
            ("$name=' miX '; $name.Trim().ToLower()", "mix"),
            ("$name='go'; \"now $name\".ToUpper()", "NOW GO"),
            ("'🦉雪'.Length", "3"),
            ("' a ' | ForEach-Object { $_.Trim().ToUpper() }", "A"),
        ] {
            let out = p.cmd().args(prefix).arg(script).output().unwrap();
            assert_eq!(super::check(out, 0).trim(), expected, "{script}");
        }
    }
    assert!(
        p.run(&["powershell", "-Command", "'hello'.NotAMethod()"], 2)
            .contains("unsupported member")
    );
}

#[test]
fn git_rev_parse_repository_flags_and_quoted_status_do_not_require_head() {
    let p = Project::new();
    p.run(&["git", "init"], 0);
    p.file(".git/HEAD", "ref: refs/heads/feature/empty\n");
    p.file("data file.txt", "a");
    p.file("dir/nested.txt", "b");
    p.file("雪.txt", "c");
    for prefix in [&["git"][..], &["tool", "git"][..]] {
        for (args, expected) in [
            (&["branch", "--show-current"][..], "feature/empty"),
            (&["rev-parse", "--is-inside-work-tree"][..], "true"),
            (
                &["-C", "dir", "rev-parse", "--is-inside-work-tree"][..],
                "true",
            ),
            (&["rev-parse", "--is-inside-git-dir"][..], "false"),
            (&["rev-parse", "--is-bare-repository"][..], "false"),
            (
                &["-C", ".git", "rev-parse", "--is-inside-work-tree"][..],
                "false",
            ),
        ] {
            let out = p.cmd().args(prefix).args(args).output().unwrap();
            assert_eq!(super::check(out, 0).trim(), expected, "{args:?}");
        }
        let out = p
            .cmd()
            .args(prefix)
            .args(["status", "--short"])
            .output()
            .unwrap();
        let status = super::check(out, 0);
        assert!(status.contains("?? \"data file.txt\"\n"), "{status}");
        assert!(status.contains("?? dir/\n"), "{status}");
    }
    let repo = git2::Repository::open(p.0.path().join("work")).unwrap();
    repo.config()
        .unwrap()
        .set_bool("core.quotepath", true)
        .unwrap();
    assert!(
        p.run(&["git", "status", "--short"], 0)
            .contains(r#""\351\233\252.txt""#)
    );
    repo.config()
        .unwrap()
        .set_bool("core.quotepath", false)
        .unwrap();
    assert!(
        p.run(&["git", "status", "--short"], 0)
            .contains("?? 雪.txt")
    );
    let tree = repo
        .find_tree(repo.treebuilder(None).unwrap().write().unwrap())
        .unwrap();
    let sig = git2::Signature::now("Fixture", "test@example.invalid").unwrap();
    let id = repo
        .commit(Some("HEAD"), &sig, &sig, "Initial", &tree, &[])
        .unwrap();
    assert_eq!(
        p.run(&["git", "rev-parse", "--is-inside-work-tree"], 0)
            .trim(),
        "true"
    );
    assert_eq!(
        p.run(&["git", "rev-parse", "HEAD"], 0).trim(),
        id.to_string()
    );
    assert!(
        p.run(&["git", "rev-parse", "--not-supported"], 2)
            .contains("unsupported")
    );
}

#[test]
fn locked_install_verifies_tarballs_before_publishing() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha512};
    let project = Project::new();
    let root = project.0.path().join("work");
    let manifest = br#"{"name":"widget","version":"1.2.3","scripts":{"postinstall":"exit 1"}}"#;
    let compressor = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(compressor);
    let mut header = tar::Header::new_gnu();
    header.set_size(manifest.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "package/package.json", &manifest[..])
        .unwrap();
    let data = builder.into_inner().unwrap().finish().unwrap();
    let hash = STANDARD.encode(Sha512::digest(&data));
    std::fs::write(root.join("widget.tgz"), data).unwrap();
    project.file("package.json", r#"{"dependencies":{"widget":"1.2.3"}}"#);
    let lock = |value: &str| {
        serde_json::json!({"lockfileVersion":3,"packages":{"":{"dependencies":{"widget":"1.2.3"}},"node_modules/widget":{"version":"1.2.3","resolved":"file:widget.tgz","integrity":format!("sha512-{value}")}}}).to_string()
    };
    project.file("package-lock.json", &lock("AAAA"));
    assert!(project.run(&["npm", "ci"], 2).contains("checksum mismatch"));
    assert!(!root.join("node_modules").exists());
    project.file("package-lock.json", &lock(&hash));
    project.run(&["npm", "install", "--dry-run"], 0);
    assert!(!root.join("node_modules").exists());
    assert!(project.run(&["npm", "ci"], 0).contains("1 installed"));
    assert_eq!(
        std::fs::read(root.join("node_modules/widget/package.json")).unwrap(),
        manifest
    );
    assert!(project.run(&["npm", "ls"], 0).contains("widget 1.2.3"));
    project.run(&["npm", "ci"], 2);
}

#[test]
fn native_commands_work_without_path_or_private_helpers() {
    let p = Project::new();
    p.file("sample.txt", "first\nsecond\nthird");
    p.file(
        "package.json",
        r#"{"scripts":{"demo":"node -e \"console.log(6*7)\"","check":"tsc --noEmit"}}"#,
    );
    p.file("tsconfig.json", r#"{"files":["demo.ts"]}"#);
    p.file("demo.ts", "const value: number = 42;\n");
    let run = |argv: &[&str], code: i32| {
        let output = p.cmd().env("PATH", "").args(argv).output().unwrap();
        super::check(output, code)
    };
    assert!(run(&["tools", "--check"], 0).contains("112 native"));
    assert_eq!(
        run(&["grep", "-n", "second", "sample.txt"], 0),
        "2:second\n"
    );
    assert_eq!(run(&["tail", "-n", "2", "sample.txt"], 0), "second\nthird");
    assert_eq!(run(&["head", "-1", "sample.txt"], 0), "first\n");
    assert_eq!(
        run(&["Get-Content", "sample.txt", "-Tail", "1"], 0),
        "third\n"
    );
    assert_eq!(run(&["python", "-c", "print(6*7)"], 0).trim(), "42");
    assert_eq!(run(&["node", "-p", "6*7"], 0).trim(), "42");
    assert_eq!(run(&["npm", "run", "demo"], 0).trim(), "42");
    assert_eq!(
        run(
            &["npx", "tsx", "-e", "const x: number = 6; console.log(x*7)"],
            0
        )
        .trim(),
        "42"
    );
    assert!(run(&["npm", "run", "check"], 0).contains("tsrs"));
    p.file("demo.ts", "const value: number = 'wrong';\n");
    assert!(run(&["npx", "tsc", "--noEmit"], 2).contains("TS2322"));
    run(&["git", "init"], 0);
    assert!(run(&["git", "status", "--short"], 0).contains("?? sample.txt"));
    run(&["npx", "missing-command"], 2);
    assert!(!p.0.path().join("state/tools").exists());
}

#[test]
fn date_formats_and_embedded_calendars_agree() {
    let p = Project::new();
    let before = sad_chrono::Local::now().format("%F %z").to_string();
    let date = p.run(&["date", "+%F %z"], 0);
    let after = sad_chrono::Local::now().format("%F %z").to_string();
    assert!(date.trim() == before || date.trim() == after, "{date}");
    let format = "yyyy-MM-dd HH:mm:ss.fff";
    let now = p.run(&["Get-Date", "-Format", format], 0);
    assert_eq!(now.trim().len(), format.len());
    assert!(sad_chrono::NaiveDateTime::parse_from_str(now.trim(), "%F %T%.3f").is_ok());
    p.file("dated.txt", "example");
    let item = json(&p.run(&["Get-Item", "-LiteralPath", "dated.txt"], 0));
    let modified =
        sad_chrono::DateTime::parse_from_rfc3339(item["LastWriteTime"].as_str().unwrap()).unwrap();
    let stat = p.run(&["stat", "dated.txt"], 0);
    assert!(stat.contains(&modified.format("%F %T").to_string()));
    assert_eq!(
        p.run(&["date", "-u", "-d", "@0", "+%F %T"], 0).trim(),
        "1970-01-01 00:00:00"
    );
    let code = "from datetime import date, timedelta; print((date(2024, 2, 28) + timedelta(days=1)).isoformat())";
    assert_eq!(p.run(&["python", "-c", code], 0).trim(), "2024-02-29");
}

#[test]
fn tcp_lookup_returns_the_local_listener_and_owner() {
    let socket = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = socket.local_addr().unwrap().port();
    let row = json(&Project::new().run(
        &[
            "Get-NetTCPConnection",
            "-LocalPort",
            &port.to_string(),
            "-State",
            "Listen",
            "-LocalAddress",
            "127.0.0.1",
        ],
        0,
    ));
    assert_eq!(row["LocalAddress"], "127.0.0.1");
    assert_eq!(row["LocalPort"], port);
    assert_eq!(row["State"], "Listen");
    assert_eq!(row["OwningProcess"], std::process::id());
}

#[test]
fn native_cmdlets_keep_objects_until_the_last_stage() {
    let p = Project::new();
    p.file(
        "rows.json",
        r#"[{"name":"second","n":5},{"name":"third","n":1},{"name":"first","n":9}]"#,
    );
    let cmd = "Get-Content -Raw rows.json | ConvertFrom-Json | Where-Object { $_.n -gt 2 } | Sort-Object n -Descending | Select-Object -ExpandProperty name";
    assert_eq!(p.run(&["shell", "powershell", cmd], 0), "first\nsecond\n");
    assert_eq!(p.run(&["powershell","-Command","1..4 | ForEach-Object { $_ * 2 } | Measure-Object -Sum | Select-Object -ExpandProperty Sum"],0).trim().parse::<f64>().unwrap(),20.);
    p.run(&["Remove-Item", "-LiteralPath", "rows.json", "-WhatIf"], 0);
    assert_eq!(p.run(&["Test-Path", "rows.json"], 0), "True\n");
}

#[test]
fn native_output_is_bounded_and_raw_preserves_bytes() {
    let p = Project::new();
    let text = "record: a longer UTF-8 line Ω\n".repeat(1000);
    let folded = p.input(&["-b", "256", "grep", "record"], &text, 0);
    assert!(folded.contains("Ω ×1000") && folded.contains("repeats counted"));
    assert!(folded.chars().count() <= 256);
    let unique = (0..1000)
        .map(|i| format!("record: {i} Ω\n"))
        .collect::<String>();
    let clipped = p.input(&["-b", "256", "grep", "record"], &unique, 0);
    assert!(clipped.contains("truncated") && clipped.chars().count() <= 256);
    assert_eq!(p.input(&["--raw", "grep", "record"], &text, 0), text);
    assert_eq!(p.input(&["--raw", "cat"], "abc\0def", 0), "abc\0def");
    let outcome = json(&p.input(&["--json", "--no-store", "grep", "absent"], "a\n", 1));
    assert_eq!(outcome["code"], 1);
    assert!(outcome.get("run").is_none());
}

#[test]
fn media_conversion_handles_real_pixels_and_existing_files() {
    let p = Project::new();
    let dir = p.0.path().join("work");
    image::RgbImage::from_pixel(24, 16, image::Rgb([50, 100, 180]))
        .save(dir.join("a.png"))
        .unwrap();
    p.run(&["ffmpeg", "-i", "a.png", "-vf", "scale=12:-1", "b.jpg"], 0);
    assert_eq!(image::image_dimensions(dir.join("b.jpg")).unwrap(), (12, 8));
    p.run(&["ffmpeg", "-i", "a.png", "b.jpg"], 2);
    p.run(&["ffmpeg", "-y", "-i", "a.png", "b.jpg"], 0);
    assert_eq!(
        image::image_dimensions(dir.join("b.jpg")).unwrap(),
        (24, 16)
    );
}

#[test]
fn catalog_covers_both_shells_and_rejects_unknown_names() {
    let bash = "grep cut head tail npm sed cd python npx cat echo date ls bash awk tr [ nohup ping timeout wc node sleep ps tee break sort kill seq powershell cp printf uniq rm basename git stat continue mkdir time paste bc find curl mv pkill true tasklist wmic fold od test zcat xxd eval read unzip : file set df du xargs";
    let powershell = "Select-Object ForEach-Object Select-String Start-Sleep npx cd Get-Content Invoke-RestMethod Where-Object Resolve-Path Get-NetTCPConnection New-Object Out-Null Get-ChildItem Get-Process Format-Table Get-CimInstance npm Start-Process Sort-Object ConvertTo-Json Measure-Object Get-Location Out-String Test-Path Get-Date node Join-Path Get-Item Set-Content ConvertFrom-Json Remove-Item Split-Path ffmpeg Set-Location powershell Invoke-WebRequest Group-Object Format-List Stop-Process git Get-PSDrive Copy-Item Get-Command";
    let expected = bash
        .split_whitespace()
        .chain(powershell.split_whitespace())
        .chain("Get-FileHash New-Item Move-Item Rename-Item Get-ItemProperty Add-Content Out-File Tee-Object Write-Output Import-Csv Export-Csv".split_whitespace())
        .collect::<BTreeSet<_>>();
    assert_eq!(expected.len(), 112);
    let p = Project::new();
    let catalog = p.run(&["tools"], 0);
    let actual = catalog
        .lines()
        .skip(1)
        .take(4)
        .flat_map(|s| s.split_once(" · ").unwrap().1.split_whitespace())
        .collect::<Vec<_>>();
    assert_eq!(actual.len(), expected.len());
    assert_eq!(actual.into_iter().collect::<BTreeSet<_>>(), expected);
    let operations = catalog
        .lines()
        .find(|s| s.starts_with("Operations"))
        .unwrap();
    for name in ["py", "uv"] {
        assert!(operations.split_whitespace().any(|s| s == name));
        assert!(p.run(&["tools", name], 0).contains(name));
    }
    for args in [
        &["unlisted"][..],
        &["tool", "unlisted"],
        &["tools", "unlisted"],
    ] {
        assert!(p.run(args, 2).contains("unknown command"));
    }
    p.input(
        &["batch"],
        r#"[["shell","bash","echo unsafe"],["tool","echo","unsafe"]]"#,
        2,
    );
    p.run(&["codex", "--dry-run", "--with", "echo", "unsafe"], 2);
}

#[test]
fn native_filter_combines_grep_cut_head_tail_and_counting() {
    let p = Project::new();
    let lines = "a|first|1\r\nB|ignored|2\r\nA|βêta|3\r\na|last|4\r\n";
    let args = [
        "filter", "-i", "-e", "^a", "-D", "|", "-f", "2,3", "--head", "2", "--tail", "1",
    ];
    assert_eq!(p.input(&args, lines, 0), "βêta|3\n");
    assert_eq!(
        p.input(&["filter", "--cut", "1,3-4,6-"], "αβγδεζ\n", 0),
        "αγδζ\n"
    );
    assert_eq!(p.input(&["filter", "--chars", "-2"], "αβγδεζ\n", 0), "αβ\n");
    assert_eq!(
        p.input(&["filter", "-F", "-e", ".", "-v"], "1.\n2\n", 0),
        "2\n"
    );
    assert_eq!(
        p.input(&["filter", "-e", "(a)(b)", "--replace", "$2$1"], "ab\n", 0),
        "ba\n"
    );
    assert_eq!(
        p.input(
            &["filter", "--skip", "1", "--sort", "--unique"],
            "z\nb\na\nb\n",
            0
        ),
        "a\nb\n"
    );
    assert_eq!(p.input(&["filter", "--tail", "3", "-c"], lines, 0), "3\n");
    assert_eq!(p.input(&["filter", "--head", "0"], "test\n", 0), "");
    assert_eq!(p.input(&["filter", "--tail", "0"], "test\n", 0), "");
    assert_eq!(p.input(&["filter", "--match", "missing"], lines, 0), "");
    assert_eq!(
        p.input(&["filter", "--raw", "-f", "2"], "\na\tb\none\n", 0),
        "\nb\none\n"
    );
    let data = "💡".repeat(1024);
    assert!(
        json(&p.input(&["filter", "--json", "-b", "256"], &data, 0))["truncated"]
            .as_bool()
            .unwrap()
    );
    assert_eq!(p.input(&["--raw", "filter"], &data, 0), format!("{data}\n"));
}

#[test]
fn native_find_limits_globally_without_losing_locations() {
    let p = Project::new();
    p.file("dir/a.txt", "start\nhit:1\nhit:2\n");
    p.file("dir/b.txt", "hit:3\nhit:4\n");
    let args = [
        "-C", "dir", "find", "hit", "--head", "3", "--tail", "2", "--fields", "2", "-D", ":",
    ];
    let text = p.run(&args, 0);
    assert_eq!(text, "a.txt\n3 2\nb.txt\n1 3\n");
    assert_eq!(p.run(&["find", "absent", "dir", "--plain"], 0), "");
    assert_eq!(
        p.run(&["find", "hit", "dir", "--plain", "--head", "0"], 0),
        ""
    );
    assert_eq!(
        p.run(
            &[
                "find", "hit", "dir", "--plain", "--chars", "20-", "--head", "1"
            ],
            0
        ),
        "\n"
    );
    assert_eq!(
        p.run(
            &[
                "find", "hit", "dir", "--skip", "1", "--plain", "--tail", "2", "--cut", "5-"
            ],
            0
        ),
        "3\n4\n"
    );
    assert_eq!(
        p.run(&["-C", "dir", "filter", "a.txt", "--head", "1"], 0),
        "start\n"
    );
    assert!(
        p.input(
            &["batch"],
            r#"[["find","hit","dir","--tail","1","--plain"]]"#,
            0
        )
        .contains("hit:4")
    );
    p.run(&["find", "hit", "-c", "--head", "2"], 2);
    p.run(&["filter", "--chars", "0"], 2);
    p.run(&["filter", "--fields", "3-2"], 2);
    p.run(&["filter", "--fields", "1", "--chars", "2"], 2);
    p.run(&["filter", "--delimiter", ":"], 2);
    p.run(&["-C", "absent", "tools"], 2);
}

#[test]
fn bash_shortcuts_are_literal_streams_and_preserve_existing_commands() {
    let p = Project::new();
    p.file("src/test name.txt", "one\ntwo\nthree\n");
    p.file("one.txt", "");
    p.file("two.txt", "");
    let values = ["*.txt", "?", "[a-z]*", "a\"b", "a\\", "a\\\"b", ""];
    let mut args = vec!["printf", "<%s>"];
    args.extend(values);
    assert_eq!(p.run(&args, 0), format!("<{}>", values.join("><")));
    assert_eq!(
        p.run(&["printf", "%s", "$(echo injected); a | b"], 0),
        "$(echo injected); a | b"
    );
    assert_eq!(p.input(&["grep", "-F", "two"], "one\ntwo\n", 0), "two\n");
    assert_eq!(p.input(&["grep", "missing"], "one\ntwo\n", 1), "");
    assert_eq!(
        p.run(&["-C", "src", "head", "-n", "1", "test name.txt"], 0),
        "one\n"
    );
    assert!(
        p.run(&["tool", "find", "src", "-name", "*.txt"], 0)
            .contains("test name.txt")
    );
    p.run(&["tool", "test", "-f", "src/test name.txt"], 0);
    p.run(&["tool", "test", "-f", "missing"], 1);
    p.input(&["tool", "read", "line"], "abc\n", 0);
    assert!(
        p.run(&["read", "src/test name.txt", "2"], 0)
            .contains("two")
    );
    assert!(p.run(&["find", "two", "src"], 0).contains("two"));
    assert!(p.run(&["runs"], 0).contains("No matching"));
}

#[test]
fn script_preserves_shell_state_and_capture_supports_replay() {
    let p = Project::new();
    p.file("src/a file.txt", "a:2\nb:3\na:5\n");
    let source = "cd src && grep ^a 'a file.txt' | cut -d: -f2 | tail -1";
    assert_eq!(p.run(&["shell", "bash", source], 0), "5\n");
    p.file(
        "run script.sh",
        "read x; for i in 1 2 3; do [ $i = 1 ] && continue; echo $x$i; break; done\n",
    );
    assert_eq!(
        p.input(&["shell", "bash", "--file", "run script.sh"], "line\n", 0),
        "line2\n"
    );
    let result = json(&p.run(
        &[
            "--store",
            "--json",
            "shell",
            "bash",
            "echo failure >&2; exit 37",
        ],
        37,
    ));
    assert_eq!(result["code"], 37);
    let id = result["run"].as_str().unwrap();
    assert_eq!(
        p.run(&["errors", id, "--raw", "--stream", "stderr"], 0),
        "failure\n"
    );
    let captured = p.run(&["tool", "--capture", "--no-store", "printf", "hello"], 0);
    assert!(captured.contains("exit 0") && captured.contains("hello"));
    p.run(
        &["--no-store", "shell", "--timeout", "1", "bash", "sleep 10"],
        124,
    );
}

#[test]
#[cfg(windows)]
fn powershell_binds_literal_arguments_and_supports_object_pipelines() {
    let p = Project::new();
    let file = "one ' $ (1+1) ; é.txt";
    p.file(file, "safe\nnext\n");
    assert_eq!(
        p.run(
            &["get-content", "-LiteralPath", file, "-TotalCount", "1"],
            0
        )
        .trim(),
        "safe"
    );
    assert_eq!(
        p.input(&["Select-Object", "-Last", "1"], "first\nlast\n", 0)
            .trim(),
        "last"
    );
    assert_eq!(
        p.run(
            &[
                "shell",
                "powershell",
                r#"1..5 | Where-Object { $_ % 2 } | ForEach-Object { "n$_" }"#
            ],
            0
        )
        .lines()
        .collect::<Vec<_>>(),
        ["n1", "n3", "n5"]
    );
    p.run(&["shell", "powershell", "exit 19"], 19);
    let value = "a'; throw 'executed'; $null = '";
    p.run(
        &["Set-Content", "-LiteralPath", "out.txt", "-Value", value],
        0,
    );
    assert_eq!(p.run(&["Get-Content", "out.txt"], 0).trim(), value);
    assert!(
        p.run(&["wmic", "os", "get", "Caption", "/value"], 0)
            .contains("Windows")
    );
}
