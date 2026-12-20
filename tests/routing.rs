use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn ye(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ye"));
    c.current_dir(dir)
        .env("YE_HOME", dir.join("data"))
        .env_remove("YE_SESSION_HOME")
        .env_remove("YE_NO_STORE")
        .env_remove("YE_ROUTE_ALLOW")
        .env_remove("YE_ROUTE_EXCLUDE")
        .args(args);
    c
}

fn ok(p: Output) -> String {
    assert!(p.status.success(), "{p:?}");
    String::from_utf8(p.stdout).unwrap()
}

#[test]
fn routing_does_not_retry_or_clip() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let data = (0..=255).cycle().take(160000).collect::<Vec<u8>>();
    fs::write(d.join("a b.bin"), &data).unwrap();
    let result = ye(d, &["route", "--", "cat", "a b.bin"]).output().unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, data);
    let args = [
        "route",
        "--",
        "node",
        "-e",
        r#"require("fs").appendFileSync("count","1");process.stdout.write(Buffer.alloc(9000,255));process.stderr.write("error");process.exitCode=23"#,
    ];
    let p = ye(d, &args).output().unwrap();
    assert_eq!(p.status.code(), Some(23));
    assert_eq!(p.stdout, vec![255; 9000]);
    assert_eq!(p.stderr, b"error");
    assert_eq!(fs::read(d.join("count")).unwrap(), b"1");
    assert_eq!(
        ye(d, &["native", "--", "missing-ye-018"])
            .status()
            .unwrap()
            .code(),
        Some(127)
    );
}

#[test]
fn route_plans_and_preferences() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let args = ["route", "--agent", "--plan", "--", "git", "status"];
    assert_eq!(ok(ye(d, &args).output().unwrap()).trim(), "ye status");
    for (key, value) in [("YE_ROUTE_ALLOW", "cat"), ("YE_ROUTE_EXCLUDE", "git")] {
        assert_eq!(
            ok(ye(d, &args).env(key, value).output().unwrap()).trim(),
            "native fallback"
        );
    }
    assert!(!d.join("data").exists());
    fs::write(d.join("sample"), "hello world").unwrap();
    for (source, target) in [
        (
            vec!["rg", "-F", "hello", "sample"],
            vec!["find", "-F", "hello", "sample"],
        ),
        (vec!["brief-log", "sample"], vec!["compact", "sample"]),
        (vec!["Get-Content", "sample"], vec!["read", "sample"]),
    ] {
        assert_eq!(
            ok(ye(d, &["route", "--agent", "--"])
                .args(source)
                .output()
                .unwrap()),
            ok(ye(d, &target).output().unwrap())
        );
    }
    let plan = ok(ye(
        d,
        &[
            "route",
            "--agent",
            "--plan",
            "--",
            "git",
            "status",
            "--ignored",
        ],
    )
    .output()
    .unwrap());
    assert_eq!(plan.trim(), "native fallback");
}

#[test]
fn native_git_bytes_and_search_exits() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    ok(Command::new("git")
        .current_dir(d)
        .args(["init", "-q"])
        .output()
        .unwrap());
    fs::create_dir(d.join("new")).unwrap();
    fs::write(d.join("new/a b.txt"), "hello").unwrap();
    for flags in [
        vec!["--porcelain=v1"],
        vec!["--porcelain=v2", "-z", "-uall"],
        vec!["-sz"],
    ] {
        let native = Command::new("git")
            .current_dir(d)
            .arg("status")
            .args(&flags)
            .output()
            .unwrap();
        let actual = ye(d, &["git", "status"]).args(&flags).output().unwrap();
        assert!(native.status.success());
        assert_eq!(actual.status, native.status);
        assert_eq!(actual.stdout, native.stdout);
        assert_eq!(actual.stderr, native.stderr);
    }
    for flag in ["--plain", "-l", "-c", "-F"] {
        let miss = ye(d, &["--raw", "find", flag, "missing", "new/a b.txt"])
            .output()
            .unwrap();
        assert_eq!(miss.status.code(), Some(1));
        assert!(miss.stdout.is_empty() && miss.stderr.is_empty());
    }
    assert_eq!(
        ok(ye(d, &["find", "missing", "new"]).output().unwrap()).trim(),
        "No matches"
    );
}

#[test]
fn private_replays_and_metrics() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    ok(ye(d, &["stats", "on"]).output().unwrap());
    let message = ok(ye(
        d,
        &[
            "--store",
            "run",
            "--",
            "node",
            "-e",
            "console.log('token=example12345')",
        ],
    )
    .output()
    .unwrap());
    assert!(message.contains("replay skipped"));
    ok(ye(
        d,
        &["--store", "run", "--", "node", "-e", "console.log('ok')"],
    )
    .env("YE_NO_STORE", "1")
    .output()
    .unwrap());
    assert!(ok(ye(d, &["runs"]).output().unwrap()).contains("No matching"));
    ok(ye(d, &["route", "--", "git", "--version"])
        .output()
        .unwrap());
    assert!(ok(ye(d, &["stats"]).output().unwrap()).contains("1 native fallbacks"));
}

#[test]
fn shell_aliases_and_positional_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let value = ok(ye(
        d,
        &[
            "powershell",
            "-c",
            "1..3 | measure -Sum | select -ExpandProperty Sum",
        ],
    )
    .output()
    .unwrap());
    assert_eq!(value.trim().parse::<f64>().unwrap(), 6.);
    for (args, script) in [
        (vec!["bash", "-s", "--", "an argument"], "echo \"$1\""),
        (
            vec!["powershell", "-Command", "-"],
            "Write-Output 'an argument'",
        ),
    ] {
        use std::{io::Write, process::Stdio};
        let mut c = ye(d, &args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        assert_eq!(ok(c.wait_with_output().unwrap()).trim(), "an argument");
    }
}
