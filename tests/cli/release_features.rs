use super::{Project, check};

#[test]
fn portable_binary_includes_complete_license_texts() {
    let actual = Project::new().run(&["--no-store", "--raw", "licenses"], 0);
    let expected = concat!(
        include_str!("../../LICENSE"),
        "\n",
        include_str!("../../docs/THIRD_PARTY_NOTICES.md")
    );
    assert!(actual.trim_end() == expected.trim_end());
}

fn baseline(p: &Project) {
    let dir = p.0.path().join("work");
    let repo = git2::Repository::init(&dir).unwrap();
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let author = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &author, &author, "fixture", &tree, &[])
        .unwrap();
}

#[test]
fn git_diff_distinguishes_revisions_from_paths() {
    let p = Project::new();
    p.file("one.txt", "before\n");
    baseline(&p);
    let dir = p.0.path().join("work");
    let repo = git2::Repository::open(&dir).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    repo.reference("refs/remotes/origin/master", parent.id(), false, "fixture")
        .unwrap();
    p.file("one.txt", "after\n");
    p.file("two.txt", "new\n");
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let author = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &author, &author, "second", &tree, &[&parent])
        .unwrap();
    let git = |args: &[&str]| p.run(&[&["git", "diff"][..], args].concat(), 0);
    for args in [
        vec!["--stat", "origin/master", "HEAD"],
        vec!["--stat", "HEAD~1..HEAD"],
        vec!["--stat", "origin/master...HEAD"],
        vec!["--cached", "--stat", "HEAD~1"],
        vec!["--stat", "HEAD~1"],
    ] {
        assert_eq!(git(&args).trim(), "2 files +2 -1");
    }
    assert_eq!(
        git(&["--name-only", "HEAD~1", "HEAD", "--", "one.txt"]).trim(),
        "one.txt"
    );
    assert_eq!(git(&["--stat", "HEAD", "HEAD"]).trim(), "0 files +0 -0");
    p.run(&["git", "diff", "--stat", "missing-ref", "HEAD"], 2);
    p.file("two.txt", "edited\n");
    assert_eq!(git(&["--stat", "--", "two.txt"]).trim(), "1 files +1 -1");
    assert_eq!(git(&["--stat", "HEAD"]).trim(), "1 files +1 -1");
}

#[test]
fn agent_git_queries_match_native_output_and_config() {
    let p = Project::new();
    p.file("src/item one.txt", "first\nsecond\nthird\nfourth\n");
    p.file("src/remove.txt", "pending\n");
    baseline(&p);
    let work = p.0.path().join("work");
    let config = p.0.path().join("global.gitconfig");
    std::fs::write(&config, "[core]\n    autocrlf = false\n[diff]\n    noprefix = true\n[status]\n    showUntrackedFiles = all\n").unwrap();
    p.file("src/item one.txt", "first\nchanged\nthird\nfourth\n");
    p.file("untracked/file.txt", "new\n");
    std::fs::remove_file(work.join("src/remove.txt")).unwrap();
    for (query, args) in [
        ("status", &["status", "--short", "--branch"][..]),
        (
            "diff",
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "-U1",
            ][..],
        ),
    ] {
        let expected = check(
            std::process::Command::new("git")
                .current_dir(&work)
                .env("GIT_CONFIG_GLOBAL", &config)
                .args([
                    "--no-pager",
                    "--no-optional-locks",
                    "-c",
                    "core.fsmonitor=false",
                    "-c",
                    "color.ui=false",
                    "-c",
                    "core.quotePath=false",
                ])
                .args(args)
                .output()
                .unwrap(),
            0,
        );
        let actual = check(
            p.cmd()
                .env("GIT_CONFIG_GLOBAL", &config)
                .arg(query)
                .output()
                .unwrap(),
            0,
        );
        assert_eq!(actual.trim_end(), expected.trim_end(), "{query}");
    }
}

#[test]
fn tracked_paths_obey_patterns_and_working_directory() {
    let p = Project::new();
    p.file("root.rs", "");
    p.file("other/a.rs", "");
    p.file("src/a.rs", "");
    p.file("src/some note.txt", "");
    baseline(&p);
    let list = |args: &[&str]| p.run(args, 0).replace('\r', "");
    assert_eq!(
        list(&["--raw", "git", "ls-files", "--", "src/a.rs"]).trim(),
        "src/a.rs"
    );
    assert_eq!(
        list(&["--raw", "git", "ls-files", "src/*.rs"]).trim(),
        "src/a.rs"
    );
    assert_eq!(
        list(&["--raw", "git", "ls-files", "src"]).trim(),
        "src/a.rs\nsrc/some note.txt"
    );
    assert_eq!(
        list(&["--raw", "git", "-C", "src", "ls-files", "*.rs"]).trim(),
        "a.rs"
    );
    assert_eq!(
        list(&[
            "--raw",
            "git",
            "-C",
            "src",
            "ls-files",
            "--full-name",
            "--",
            "a.rs"
        ])
        .trim(),
        "src/a.rs"
    );
    assert!(
        list(&["--raw", "git", "ls-files", "--", "missing"])
            .trim()
            .is_empty()
    );
    assert!(
        p.run(&["git", "ls-files", "--others"], 2)
            .contains("unsupported")
    );
}

#[test]
fn affected_selects_transitive_python_tests_and_falls_back_on_gaps() {
    let p = Project::new();
    p.file("pytest.ini", "[pytest]\n");
    p.file("store/rates.py", "rate=1\n");
    p.file("store/cart.py", "from store.rates import rate\n");
    p.file("tests/test_cart.py", "from store.cart import rate\n");
    p.file("tests/test_other.py", "assert False\n");
    baseline(&p);
    let plan = || p.run(&["verify", "--affected", "--plan"], 0);
    assert!(plan().contains("No changes"));
    p.file("store/rates.py", "rate=2\n");
    let out = plan();
    assert!(
        out.contains("tests/test_cart.py") && !out.contains("test_other"),
        "{out}"
    );
    p.file("pytest.ini", "[pytest]\naddopts=-q\n");
    assert!(plan().contains("all detected tests"));
    assert!(
        !p.cmd()
            .args(["verify", "--affected", "--actions"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn affected_treats_helpers_as_dependencies_and_global_fixtures_as_suite_changes() {
    let p = Project::new();
    p.file("pytest.ini", "[pytest]\n");
    p.file("tests/support.py", "value=1\n");
    p.file("tests/test_total.py", "from tests.support import value\n");
    p.file("tests/test_other.py", "assert False\n");
    baseline(&p);
    let plan = || p.run(&["verify", "--affected", "--plan"], 0);
    p.file("tests/support.py", "value=2\n");
    let out = plan();
    assert!(
        out.contains("tests/test_total.py") && !out.contains("support.py"),
        "{out}"
    );
    p.file("tests/conftest.py", "import pytest\n");
    assert!(plan().contains("all detected tests"));
    std::fs::remove_file(p.0.path().join("work/tests/conftest.py")).unwrap();
    std::fs::remove_file(p.0.path().join("work/tests/support.py")).unwrap();
    assert!(plan().contains("all detected tests"));
}

#[test]
fn affected_does_not_drop_black_box_tests_when_source_has_unit_tests() {
    let p = Project::new();
    p.file("Cargo.toml", "[package]\nname='app'\nversion='1.0.0'\n");
    p.file("src/main.rs", "fn main() {}\n");
    p.file(
        "tests/cli.rs",
        "#[test] fn cli() { let _ = env!(\"CARGO_BIN_EXE_app\"); }\n",
    );
    baseline(&p);
    p.file("src/main.rs", "fn main() {}\n#[test] fn unit() {}\n");
    let out = p.run(&["verify", "--affected", "--plan"], 0);
    assert!(
        out.contains("all detected tests") && !out.contains("--bins"),
        "{out}"
    );
}

#[test]
fn affected_runs_only_the_selected_cargo_target_and_propagates_failures() {
    let p = Project::new();
    p.file(
        "Cargo.toml",
        "[package]\nname='sample'\nversion='1.0.0'\nedition='2021'\n",
    );
    p.file(".gitignore", "/target/\n/Cargo.lock\n");
    p.file("src/lib.rs", "pub fn example() {}\n");
    p.file("tests/bad.rs", "#[test] fn unrelated(){panic!()}\n");
    p.file("tests/good.rs", "#[test] fn related(){}\n");
    baseline(&p);
    p.file("tests/good.rs", "#[test] fn related(){assert!(true)}\n");
    let plan = p.run(&["verify", "--affected", "--plan"], 0);
    assert!(
        plan.contains(r#""--test","good""#) && !plan.contains("bad"),
        "{plan}"
    );
    p.run(&["verify", "--affected"], 0);
    p.file("tests/good.rs", "#[test] fn related(){panic!()}\n");
    p.run(&["verify", "--affected"], 101);
}

#[test]
fn affected_detects_node_imports_and_avoids_unknown_script_flags() {
    let p = Project::new();
    p.file("package.json", r#"{"scripts":{"test":"jest"}}"#);
    p.file("index.ts", "export const value = 1");
    p.file("src/example.spec.ts", "import {value} from '../index'");
    baseline(&p);
    p.file("index.ts", "export const value = 2");
    let plan = p.run(&["verify", "--affected", "--plan"], 0);
    assert!(
        plan.contains("--runTestsByPath") && plan.contains("src/example.spec.ts"),
        "{plan}"
    );
}

#[test]
fn release_checks_report_dirty_paths_and_tag_mismatch_without_running_scripts() {
    let p = Project::new();
    p.file("Cargo.toml", "[package]\nname='sample'\nversion='1.2.3'\n");
    p.file("build.rs", "compile_error!(\"must not execute\");");
    baseline(&p);
    let agent = p.0.path().join("unrelated-agent");
    std::fs::create_dir(&agent).unwrap();
    std::fs::write(agent.join("hooks.json"), "invalid unrelated hook").unwrap();
    let run = |tag: &str, code| {
        check(
            p.cmd()
                .env("CODEX_HOME", &agent)
                .env("GITHUB_REF", tag)
                .args(["doctor", "--release"])
                .output()
                .unwrap(),
            code,
        )
    };
    let out = run("refs/tags/v1.2.3", 0);
    assert!(out.contains("Local release checks passed"), "{out}");
    assert!(run("refs/tags/v1.2.4", 1).contains("workflow tag must match"));
    p.file("new.txt", "new");
    assert!(run("refs/tags/v1.2.3", 1).contains("1 pending paths"));
    assert!(!p.0.path().join("work/target").exists());
}

#[test]
fn release_rejects_stale_locks_and_blank_notes() {
    let p = Project::new();
    p.file("Cargo.toml", "[package]\nname='ye'\nversion='1.2.3'\n");
    p.file("Cargo.lock", "[[package]]\nname='ye'\nversion='1.2.2'\n");
    p.file("docs/RELEASE_NOTES.md", "  \n");
    baseline(&p);
    let output = p.run(&["doctor", "--release", "--raw"], 1);
    for issue in ["Cargo.lock", "docs/RELEASE_NOTES.md"] {
        assert!(output.contains(&format!("blocked {issue}")), "{output}");
    }
    assert!(!p.0.path().join("state").exists());
}

#[test]
fn preview_modes_reject_conflicting_actions() {
    let p = Project::new();
    for args in [
        ["doctor", "--fix", "--release"],
        ["update", "--changelog", "--rollback"],
        ["doctor", "--plan", "--online"],
    ] {
        assert!(!p.cmd().args(args).output().unwrap().status.success());
    }
}
