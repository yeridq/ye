use std::{fs, path::Path, process::Command};

fn ye(dir: &Path, args: &[&str], code: i32) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ye"))
        .current_dir(dir)
        .env("YE_SESSION_HOME", dir.join(".session"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
    String::from_utf8([out.stdout, out.stderr].concat())
        .unwrap()
        .replace("\r\n", "\n")
}

#[test]
fn jq_streams_filters_and_handles_errors() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::write(
        p.join("rows"),
        "\u{feff}{\"n\":1,\"name\":\"skip\"}\n{\"n\":2,\"name\":\"two\"}",
    )
    .unwrap();
    assert_eq!(
        ye(p, &["jq", "-r", "select(.n>1) | .name", "rows"], 0),
        "two\n"
    );
    assert_eq!(ye(p, &["json", "{n}", "rows"], 0), "{\"n\":1}\n{\"n\":2}\n");
    assert_eq!(ye(p, &["jq", "empty", "rows"], 0), "");
    assert!(ye(p, &["jq", "[", "rows"], 2).contains("invalid jq filter"));
    fs::write(p.join("rows"), "{").unwrap();
    assert!(ye(p, &["jq", ".", "rows"], 2).contains("invalid JSON"));
}

#[test]
fn filters_prune_and_context_merges() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    for folder in ["src", "src/generated", ".hidden"] {
        fs::create_dir(p.join(folder)).unwrap()
    }
    for file in [
        "src/a.rs",
        "src/b.ts",
        "src/generated/a.rs",
        ".hidden/a.rs",
        "ignored.rs",
    ] {
        fs::write(p.join(file), "before\nhit\nbetween\nhit\nafter\nomit\n").unwrap();
    }
    fs::write(p.join(".ignore"), "ignored.rs\n").unwrap();
    assert_eq!(
        ye(p, &["files", "-e", "rs", "-E", "generated"], 0),
        "src/a.rs\n"
    );
    assert_eq!(
        ye(
            p,
            &["files", "-g", "*.rs", "--hidden", "--max-depth", "2"],
            0
        ),
        ".hidden/a.rs\nsrc/a.rs\n"
    );
    assert_eq!(
        ye(p, &["find", "hit", "-g", "src/*.rs", "--context", "1"], 0),
        "src/a.rs\n1- before\n2: hit\n3- between\n4: hit\n5- after\n"
    );
    assert_eq!(
        ye(p, &["find", "hit", "src/a.rs", "-E", "a.rs"], 0),
        "No matches\n"
    );
    assert!(ye(p, &["find", "hit", "--context", "1", "-c"], 2).contains("cannot be used"));
    assert!(ye(p, &["files", "-g", "["], 2).contains("glob"));
}

#[test]
fn tree_limits_and_marks() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let repo = git2::Repository::init(p).unwrap();
    fs::create_dir(p.join("src")).unwrap();
    fs::write(p.join("src/new.rs"), "").unwrap();
    fs::write(p.join("add.txt"), "test").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("add.txt")).unwrap();
    index.write().unwrap();
    let text = ye(p, &["tree"], 0);
    assert!(
        text.contains("A add.txt") && text.contains("* src/\n?   new.rs"),
        "{text}"
    );
    assert!(!ye(p, &["tree", "--depth", "1"], 0).contains("new.rs"));
    assert!(!ye(p, &["tree", "-e", "rs"], 0).contains("add.txt"));
}

#[test]
fn opt_in_history_preserves_arguments_and_refuses_failures() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    ye(p, &["run", "--", "git", "--version"], 0);
    assert_eq!(ye(p, &["history"], 0), "No matches\n");
    ye(p, &["run", "--remember", "--", "git", "--version"], 0);
    let history = ye(p, &["history", "GIT --version", "--success"], 0);
    let id = history.split_whitespace().next().unwrap();
    assert!(history.contains(r#"["git","--version"]"#), "{history}");
    assert!(ye(p, &["rerun", id, "--raw"], 0).contains("git version"));
    ye(
        p,
        &["run", "--remember", "--", "git", "not-a-command-ye"],
        1,
    );
    let failed = ye(p, &["history", "not-a-command-ye"], 0);
    assert!(ye(p, &["rerun", failed.split_whitespace().next().unwrap()], 2).contains("successful"));
    assert_eq!(
        ye(p, &["history", "not-a-command-ye", "--success"], 0),
        "No matches\n"
    );
    assert!(
        ye(
            p,
            &["run", "--no-store", "--remember", "--", "git", "--version"],
            2
        )
        .contains("storage")
    );
    ye(p, &["purge"], 0);
    assert_eq!(ye(p, &["history"], 0), "No matches\n");
}
