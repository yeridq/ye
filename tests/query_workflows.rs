use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(dir: &Path, args: &[&str], code: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_ye"))
        .current_dir(dir)
        .arg("--no-store")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{args:?} {output:?}");
    if code == 2 && !args.contains(&"--json") {
        assert!(output.stdout.is_empty());
        String::from_utf8(output.stderr).unwrap()
    } else {
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }
}

#[test]
fn deep_range_skips_binary_prefixes_and_stops_before_bad_trailing_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut data = b"\xff\r\n".repeat(21_844);
    data.extend_from_slice(b"abc\n\xe7\x8c\xab\r\nok\n\xff");
    fs::write(root.join("deep"), data).unwrap();
    assert_eq!(
        run(root, &["read", "deep", "21845-21847"], 0),
        "21845 abc\n猫\nok\n"
    );
    assert_eq!(run(root, &["read", "deep", "21846"], 0), "21846 猫\n");
    let part = ["slice", "deep", "21847", "21845-21846", "21848"];
    let json: Value =
        serde_json::from_str(&run(root, &[&["--json"][..], &part].concat(), 1)).unwrap();
    assert_eq!(json["items"][0]["text"], "21847 | ok");
    assert_eq!(json["items"][1]["text"], "21845 | abc\n21846 | 猫");
    assert_eq!(json["items"][2]["code"], 2);
    assert!(run(root, &["read", "deep", "30000"], 2).contains("has no line 30000"));
}

#[test]
fn query_shortcuts_preserve_flag_errors_and_explicit_budgets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("input"), "token\n".repeat(400)).unwrap();
    for args in [
        &["--raw", "--json", "read", "input"][..],
        &["--raw", "--detail", "map", "input"],
        &["--store", "read", "input"],
        &["slice", "input", "1", "0"],
        &["slice", "input", "10-9"],
        &["batch", "--file"],
        &["compact", "--missing"],
        &["session", "extra"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_ye"))
            .current_dir(root)
            .arg("--no-store")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?} {output:?}");
        assert!(
            output.stdout.is_empty() && output.stderr.starts_with(b"error:"),
            "{args:?} {output:?}"
        );
    }
    let full = run(root, &["-b", "4000", "read", "input"], 0);
    assert_eq!(full, "token\n".repeat(400));
    assert_eq!(full, run(root, &["read", "input", "--budget", "4000"], 0));
    let clipped = run(root, &["--json", "-b", "256", "read", "input"], 0);
    assert!(clipped.chars().count() <= 256);
    assert_eq!(
        serde_json::from_str::<Value>(&clipped).unwrap()["truncated"],
        true
    );
}

#[test]
fn compact_find_groups_only_equal_hits_and_keeps_every_location() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source =
        "hit α\r\nhit α\r\nother\r\nhit α\r\nhit α\r\nhit α\r\n hit α\r\nhit β\r\nhit α\r\n";
    fs::write(root.join("a.txt"), source).unwrap();
    fs::write(root.join("b.txt"), "hit α\nhit α").unwrap();
    let grouped = run(root, &["find", "hit"], 0);
    assert_eq!(
        grouped,
        "a.txt\n1-2,4-6 hit α\n7  hit α\n8 hit β\n9 hit α\nb.txt\n1-2 hit α\n"
    );
    let rows = "1 hit α\n2 hit α\n4 hit α\n5 hit α\n6 hit α\n7  hit α\n8 hit β\n9 hit α\n";
    for flags in [&["-n"][..], &["--head", "8"], &["-M", "99"]] {
        let args = [&["find", "hit", "a.txt"][..], flags].concat();
        assert_eq!(run(root, &args, 0), rows);
    }
    let detailed = run(root, &["--detail", "find", "hit", "a.txt"], 0);
    assert_eq!(detailed, run(root, &["--raw", "find", "hit", "a.txt"], 0));
    assert_eq!(detailed.lines().count(), 9);
    let json: Value =
        serde_json::from_str(&run(root, &["--json", "find", "hit", "a.txt"], 0)).unwrap();
    assert_eq!(json["text"], detailed.trim_end());
    assert_eq!(run(root, &["find", "-c", "hit", "a.txt"], 0), "8\n");
    assert_eq!(
        run(root, &["find", "", "a.txt"], 0),
        run(root, &["find", "-n", "", "a.txt"], 0)
    );
    assert_eq!(
        run(root, &["find", "hit", "a.txt", "--plain"], 0)
            .lines()
            .count(),
        8
    );
    assert_eq!(
        run(root, &["read", "a.txt"], 0),
        source.replace("\r\n", "\n")
    );
}

#[test]
fn grouped_search_never_refills_a_clipped_window_with_later_rows() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repeated = "WARN worker busy\n".repeat(7);
    let unique: String = (0..80)
        .map(|i| format!("WARN unique value {i}\n"))
        .collect();
    fs::write(root.join("a.txt"), &repeated).unwrap();
    fs::write(root.join("b.txt"), format!("{repeated}{unique}")).unwrap();
    for path in ["b.txt", "."] {
        for limit in ["256", "511", "1024"] {
            let compact = run(root, &["-b", limit, "find", "WARN", path], 0);
            let rows = run(root, &["-b", limit, "find", "-n", "WARN", path], 0);
            assert!(compact.contains("truncated"));
            assert_eq!(compact, rows);
        }
    }
    let near_limit: String = (0..9).map(|i| format!("WARN unique {i}\n")).collect();
    fs::write(root.join("c.txt"), format!("{repeated}{near_limit}")).unwrap();
    let rows = run(root, &["-b", "256", "find", "-n", "WARN", "c.txt"], 0);
    assert!(rows.contains("truncated"));
    assert_eq!(run(root, &["-b", "256", "find", "WARN", "c.txt"], 0), rows);
}

#[test]
fn compact_find_splits_long_groups_without_inventing_or_skipping_lines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut source = "WARN: pending\n".repeat(275);
    source.push_str(&"other\nWARN: pending\n".repeat(42));
    source.push_str("WARN: distinct\n");
    fs::write(root.join("log"), source).unwrap();
    let compact = run(root, &["find", "WARN", "log"], 0);
    let mut expanded = String::new();
    for row in compact.lines() {
        let (expected, step, row) = if let Some(counted) = row.strip_prefix('[') {
            let (label, body) = counted.split_once("] ").unwrap();
            let (count, interval) = label.split_once(" hits").unwrap();
            let step = interval
                .strip_prefix(", step ")
                .unwrap_or("1")
                .parse::<usize>()
                .unwrap();
            (Some(count.parse::<usize>().unwrap()), step, body)
        } else {
            (None, 1, row)
        };
        let mut count = 0;
        let (positions, text) = row.split_once(' ').unwrap();
        for position in positions.split(',') {
            let (start, end) = position.split_once('-').unwrap_or((position, position));
            for n in (start.parse::<usize>().unwrap()..=end.parse::<usize>().unwrap()).step_by(step)
            {
                expanded.push_str(&format!("{n} {text}\n"));
                count += 1;
            }
        }
        if let Some(expected) = expected {
            assert_eq!(count, expected);
        }
    }
    assert_eq!(
        expanded,
        run(root, &["-b", "20000", "find", "-n", "WARN", "log"], 0)
    );
    assert!(compact.ends_with("360 WARN: distinct\n"));
    assert!(compact.len() < expanded.len() / 10);
}

#[test]
fn grouped_hits_label_counts_separately_from_numbers_in_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut text = "WARN 1-2,4 blocked\n".repeat(3);
    text.push_str(&"idle\nWARN 1-2,4 blocked\n".repeat(7));
    text.push_str("WARN 9-10 stopped\n");
    fs::write(root.join("rows"), text).unwrap();
    assert_eq!(
        run(root, &["find", "-F", "WARN", "rows"], 0),
        "[10 hits] 1-3,5,7,9,11,13,15,17 WARN 1-2,4 blocked\n18 WARN 9-10 stopped\n"
    );
    fs::write(root.join("rows"), "idle\nWARN detail\n".repeat(7)).unwrap();
    assert_eq!(
        run(root, &["find", "-F", "WARN", "rows"], 0),
        "[7 hits, step 2] 2-14 WARN detail\n"
    );
    let mut rows = "ok\nok\nWARN sparse\n".repeat(133);
    rows.push_str("WARN sparse\nok\nWARN sparse\n");
    fs::write(root.join("rows"), rows).unwrap();
    assert_eq!(
        run(root, &["find", "-b", "256", "WARN", "rows"], 0),
        "[128 hits, step 3] 3-384 WARN sparse\n[7 hits] 387,390,393,396,399-400,402 WARN sparse\n"
    );
}

#[test]
fn def_returns_all_matches_in_file_order_and_merges_overlapping_spans() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "class Account:\r\n    def commit(self):\r\n        return 1\r\n";
    fs::write(root.join("a file.py"), source).unwrap();
    fs::write(
        root.join("b.ts"),
        "class Store {\n  commit() { return 2 }\n}\n",
    )
    .unwrap();
    fs::write(root.join("c.py"), "commit()\n").unwrap();
    fs::write(root.join(".ignore"), "ignored.py\n").unwrap();
    fs::write(root.join("ignored.py"), source).unwrap();
    fs::write(root.join("unrelated.py"), "def unrelated(:\n").unwrap();
    let matches = run(root, &["def", "commit", "--also", "Account::commit"], 0);
    assert_eq!(
        matches,
        "a file.py:2-3 Account.commit\n    def commit(self):\n        return 1\nb.ts:2-2 Store.commit\n  commit() { return 2 }\n"
    );
    let merged = run(root, &["def", "Account.commit", "--also", "Account"], 0);
    assert_eq!(
        merged,
        "a file.py:1-3 Account\na file.py:2-3 Account.commit\nclass Account:\n    def commit(self):\n        return 1\n"
    );
    assert_eq!(run(root, &["def", "absent"], 0), "No matches\n");
}

#[test]
fn def_reports_partial_syntax_and_preserves_batch_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("a.ts"), "function first() { return 42 }\n").unwrap();
    fs::write(
        root.join("broken.ts"),
        "function first() { return 98 }\nfunction broken( {\n",
    )
    .unwrap();
    fs::write(root.join("batch.json"), r#"[["def","first","a.ts"],["def","first","broken.ts"],["def","missing","gone.rs"],["read","a.ts","-s","first"],["find","-c","first","a.ts"]]"#).unwrap();
    let out = run(root, &["--json", "batch", "-f", "batch.json"], 1);
    let json: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json["truncated"], true);
    let items = &json["items"];
    assert_eq!(items[0]["op"], "def");
    assert_eq!(
        items[0]["text"],
        "a.ts:1-1 first\n1 | function first() { return 42 }"
    );
    assert_eq!(items[1]["truncated"], true);
    let partial = items[1]["text"].as_str().unwrap();
    assert!(partial.contains("syntax errors") && !partial.contains("return 98"));
    assert_eq!(items[2]["code"], 2);
    assert_eq!(items[3]["text"], "1 | function first() { return 42 }");
    assert_eq!(items[4]["text"], "1 a.ts");
}

#[test]
fn def_limits_filtered_output_and_keeps_raw_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let body = format!(
        "function Get-Name {{\n    '{}'\n    'tail'\n}}",
        "名".repeat(500)
    );
    fs::write(root.join("get.PS1"), &body).unwrap();
    let out = run(root, &["def", "get-name", "--json", "-b", "256"], 0);
    assert!(out.chars().count() <= 256);
    let json: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json["truncated"], true);
    assert!(
        json["text"]
            .as_str()
            .unwrap()
            .contains("1 | function Get-Name")
    );
    assert_eq!(
        run(root, &["def", "get-name", "--raw", "-b", "256"], 0),
        format!("get.PS1:1-4 Get-Name\n{body}\n")
    );
    assert!(run(root, &["def", "get-name", "--also", " "], 2).contains("provide a symbol"));
    let mut args = vec!["def", "get-name"];
    for _ in 0..64 {
        args.extend(["--also", "other"]);
    }
    assert!(run(root, &args, 2).contains("64 symbols"));
    fs::write(root.join("bad.rs"), [255]).unwrap();
    let invalid = run(root, &["--json", "def", "missing"], 2);
    assert!(
        serde_json::from_str::<Value>(&invalid).unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("bad.rs")
    );
}

#[test]
fn find_summaries_count_lines_once_and_only_list_matching_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("a.txt"), "A. A.\na.\r\nAB\n").unwrap();
    fs::write(root.join("b file.txt"), "A.").unwrap();
    fs::write(root.join("c.txt"), "none").unwrap();
    assert_eq!(
        run(root, &["find", "-ciF", "a."], 0),
        "2 a.txt\n1 b file.txt\n"
    );
    assert_eq!(
        run(root, &["find", "--files-with-matches", "A."], 0),
        "a.txt\nb file.txt\n"
    );
    assert_eq!(run(root, &["find", "-l", "A.", "a.txt"], 0), "a.txt\n");
    assert_eq!(run(root, &["find", "--count", "A.", "a.txt"], 0), "2\n");
    assert_eq!(run(root, &["find", "-c", "x", "a.txt"], 0), "0\n");
    assert_eq!(run(root, &["find", "-c", "x"], 0), "No matches\n");
    assert_eq!(run(root, &["find", "-l", "x"], 0), "No matches\n");
    run(root, &["find", "-cl", "A."], 2);
    run(root, &["find", "-l", "["], 2);
}

#[test]
fn find_searches_multiple_roots_once_and_preserves_batch_failures() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in ["src", "tests", "other"] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("a.ts"), "import a\nexport b\n").unwrap();
    }
    assert_eq!(
        run(
            root,
            &[
                "find",
                "-c",
                "import|export",
                "tests",
                "./src",
                "src/a.ts",
                "src"
            ],
            0
        ),
        "2 src/a.ts\n2 tests/a.ts\n"
    );
    assert_eq!(
        run(root, &["find", "-l", "import", "src/a.ts", "tests"], 0),
        "src/a.ts\ntests/a.ts\n"
    );
    let raw = run(root, &["find", "--raw", "import", "src", "tests"], 0);
    assert_eq!(raw.matches("import a").count(), 2);
    fs::write(
        root.join("queries.json"),
        r#"[["find","import","src","absent"],["find","-l","import","src","tests"]]"#,
    )
    .unwrap();
    let data: Value =
        serde_json::from_str(&run(root, &["--json", "batch", "-f", "queries.json"], 1)).unwrap();
    assert_eq!(data["items"][0]["code"], 2);
    assert_eq!(data["items"][1]["text"], "src/a.ts\ntests/a.ts");
}

#[test]
fn find_summaries_respect_budget_across_waves() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for i in 0..80 {
        fs::write(root.join(format!("sample-{i:02}.txt")), "hit\n".repeat(100)).unwrap();
    }
    for mode in ["-c", "-l"] {
        let out = run(root, &["find", mode, "hit", "--json", "-b", "256"], 0);
        assert!(out.chars().count() <= 256);
        let json: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(json["truncated"], true);
        let raw = run(root, &["find", mode, "hit", "--raw", "-b", "256"], 0);
        assert_eq!(raw.lines().count(), 80);
        assert!(raw.ends_with("sample-79.txt\n"));
    }
}
