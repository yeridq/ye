use super::*;

fn fixture() -> Project {
    let p = Project::new();
    p.file("lib.ts", "export function item() {}\r\n");
    p.file("other.ts", "\"🙂\"; item();\n");
    p.file("server.cjs", include_str!("lsp.cjs"));
    p
}

fn lsp(p: &Project, args: &[&str], mode: &str, code: i32) -> String {
    let mode = format!("--server-arg={mode}");
    let mut full = args.to_vec();
    full.extend([
        "--server",
        "node",
        "--server-arg=server.cjs",
        &mode,
        "-t",
        "5",
    ]);
    p.run(&full, code)
}

fn saved(p: &Project, path: &str) -> String {
    fs::read_to_string(p.0.path().join("work").join(path)).unwrap()
}

#[test]
fn semantic_queries_and_diagnostic_transports() {
    let p = fixture();
    for (flag, expected) in [
        ("--definition", "lib.ts:1:17"),
        ("--declaration", "lib.ts:1:17"),
        ("--implementations", "lib.ts:1:17"),
        ("--hover", "function item()\nsample"),
    ] {
        let output = lsp(&p, &["refs", "lib.ts", "item", flag], "ok", 0);
        assert!(output.contains(expected), "{output}");
    }
    p.run(&["refs", "lib.ts", "item", "--definition", "--hover"], 2);
    for mode in ["push", "pull"] {
        let text = lsp(&p, &["diagnostics", "lib.ts", "--severity", "1"], mode, 0);
        assert!(
            text.contains("lib.ts:2:3 error issue 1") && !text.contains("issue 2"),
            "{text}"
        );
        let text = lsp(&p, &["diagnostics", "lib.ts", "--lines", "3"], mode, 0);
        assert!(
            text.contains("warning issue 2") && !text.contains("issue 1"),
            "{text}"
        );
    }
}

#[test]
fn rename_preflights_every_file_and_uses_utf16() {
    let p = fixture();
    let args = ["rename", "lib.ts", "item", "next", "--apply"];
    let before = saved(&p, "lib.ts");
    fs::write(p.0.path().join("outside.ts"), "\"🙂\"; item();\n").unwrap();
    let preview = lsp(&p, &args[..4], "ok", 0);
    assert!(
        preview.contains("2 file(s)") && preview.contains("other.ts:1"),
        "{preview}"
    );
    assert_eq!(before, saved(&p, "lib.ts"));
    for (mode, reason) in [
        ("overlap", "overlapping"),
        ("outside", "outside workspace"),
        ("version", "version"),
        ("move", "moves"),
        ("split", "UTF-16"),
    ] {
        let output = lsp(&p, &args, mode, 2);
        assert!(output.contains(reason), "{output}");
        assert_eq!(before, saved(&p, "lib.ts"));
        assert_eq!("\"🙂\"; item();\n", saved(&p, "other.ts"));
    }
    lsp(&p, &args, "ok", 0);
    assert_eq!("export function next() {}\r\n", saved(&p, "lib.ts"));
    assert_eq!("\"🙂\"; next();\n", saved(&p, "other.ts"));
    lsp(
        &p,
        &["rename", "lib.ts", "next", "last", "--apply"],
        "document",
        0,
    );
    assert!(saved(&p, "lib.ts").contains("function last()"));
}

#[test]
fn edits_check_references_ambiguity_syntax_and_indentation() {
    let p = fixture();
    let args = ["edit", "lib.ts", "item", "delete", "--apply"];
    assert!(lsp(&p, &args, "ok", 2).contains("references remain"));
    assert!(lsp(&p, &args, "unknown", 2).contains("did not confirm"));
    lsp(&p, &args, "empty", 0);
    assert_eq!("", saved(&p, "lib.ts"));
    let original = "class A {\r\n  save() { return 1; }\r\n}\r\nclass B { save() {} }\r\n";
    p.file("lib.ts", original);
    assert!(
        p.run(
            &["edit", "lib.ts", "save", "replace", "hello() {}", "--apply"],
            2
        )
        .contains("ambiguous")
    );
    p.run(
        &[
            "edit",
            "lib.ts",
            "A/save",
            "replace",
            "invalid (",
            "--apply",
        ],
        2,
    );
    p.run(&["edit", "lib.ts", "A/save", "before", "hello() {}"], 0);
    assert_eq!(original, saved(&p, "lib.ts"));
    p.input(
        &["edit", "lib.ts", "A/save", "replace", "--apply"],
        "save() {\n  return 2;\n}\n",
        0,
    );
    p.run(
        &[
            "edit",
            "lib.ts",
            "A.save",
            "before",
            "hello() {}",
            "--apply",
        ],
        0,
    );
    p.run(
        &["edit", "lib.ts", "A.save", "after", "later() {}", "--apply"],
        0,
    );
    assert_eq!(
        "class A {\r\n  hello() {}\r\n  save() {\r\n    return 2;\r\n  }\r\n  later() {}\r\n}\r\nclass B { save() {} }\r\n",
        saved(&p, "lib.ts")
    );
}

#[test]
fn qualified_search_supports_suffix_overloads_and_filters() {
    let p = Project::new();
    p.file("app.py","class Top:\n    class Inner:\n        def save(self): return 1\n        def save(self): return 2\n\ndef save(): return 3\n");
    let methods = p.run(
        &["locate", "sav", ".", "--substring", "--kind", "method"],
        0,
    );
    assert_eq!(methods.matches("Top.Inner.save").count(), 2);
    assert!(!methods.contains("6-6"));
    let map = p.run(
        &[
            "map",
            "app.py",
            "--depth",
            "0",
            "--exclude-kind",
            "function",
        ],
        0,
    );
    assert!(map.contains("Top") && !map.contains("Inner") && !map.contains("save"));
    let defs = p.run(&["def", "Inner/save[1]", "."], 0);
    assert!(
        defs.contains("return 2") && !defs.contains("return 1"),
        "{defs}"
    );
    let text = p.run(&["read", "app.py", "--symbol", "/save"], 0);
    assert!(text.contains("return 3") && !text.contains("return 2"));
}

#[test]
fn replacement_counts_selected_occurrences_and_filters_extensions() {
    let p = Project::new();
    p.file("a.ts", "let one = 1;\nlet two = 2;\n");
    p.file("b.ts", "let one = 1;\n");
    p.file("c.py", "one = 1\n");
    p.run(&["replace", "one", "other", ".", "--apply"], 2);
    p.run(
        &["replace", "one", "other", ".", "--apply", "--expected", "4"],
        2,
    );
    let preview = p.run(&["replace", "one", "other", ".", "-e", "ts"], 0);
    assert!(preview.contains("#2 b.ts:1"));
    p.run(
        &[
            "replace",
            "(on)e",
            "${1}ly",
            ".",
            "--regex",
            "--expected",
            "2",
            "--occurrence",
            "2",
            "-e",
            "ts",
            "--apply",
        ],
        0,
    );
    assert!(saved(&p, "a.ts").contains("one"));
    assert!(saved(&p, "b.ts").contains("only"));
    assert_eq!(saved(&p, "c.py"), "one = 1\n");
}

#[test]
fn notes_and_saved_kits_are_encrypted_scoped_and_explicitly_purgeable() {
    let p = Project::new();
    let marker = "private-encryption-fixture";
    p.file("src/widget.ts", &format!("export const title = '{marker}'"));
    p.run(&["memory", "set", "design", marker], 0);
    p.run(&["remember", "widgets", "src/widget.ts"], 0);
    let root = p.0.path().join("state");
    let memory = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.path().join("memory.ye"))
        .find(|m| m.exists())
        .unwrap();
    let kit = root.join("kits/widgets.ye");
    for file in [&memory, &kit] {
        let bytes = fs::read(file).unwrap();
        assert!(!bytes.windows(marker.len()).any(|x| x == marker.as_bytes()));
        assert!(bytes.starts_with(b"YE-DATA\x01"));
    }
    fs::copy(&kit, root.join("kits/other.ye")).unwrap();
    p.run(&["kit", "other"], 2);
    fs::remove_file(root.join("kits/other.ye")).unwrap();
    let mut altered = fs::read(&memory).unwrap();
    *altered.last_mut().unwrap() ^= 1;
    fs::write(&memory, altered).unwrap();
    p.run(&["memory", "get", "design"], 2);
    p.run(&["purge", "--memory"], 0);
    assert!(!memory.exists() && kit.exists());
    assert!(p.run(&["kit", "widgets"], 0).contains("src/widget.ts"));
    p.run(&["memory", "set", "keep", "value"], 0);
    p.run(&["purge", "--kits"], 0);
    assert!(!kit.exists() && memory.exists());
    assert!(p.0.path().join("work/src/widget.ts").is_file());
}

#[test]
fn migrates_existing_notes_and_kits_before_removing_plaintext() {
    let p = Project::new();
    p.run(&["memory", "set", "initial", "value"], 0);
    p.run(&["memory", "delete", "initial"], 0);
    let root = p.0.path().join("state");
    let dir = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|d| d.join(".private.lock").is_file())
        .unwrap();
    fs::create_dir_all(root.join("kits")).unwrap();
    let old = dir.join("memory.json");
    let kit = root.join("kits/saved.json");
    fs::write(&old, br#"{"note":"legacy text"}"#).unwrap();
    fs::write(&kit, br#"{"file.ts":"legacy source"}"#).unwrap();
    p.run(&["--no-store", "ls", "-1"], 0);
    assert!(old.exists() && kit.exists());
    p.run(&["ls", "-1"], 0);
    assert!(!old.exists() && !kit.exists());
    assert_eq!(p.run(&["memory", "get", "note"], 0).trim(), "legacy text");
    p.run(&["kit", "saved", "--into", "."], 0);
    assert_eq!(saved(&p, "file.ts"), "legacy source");
    p.run(&["purge", "--memory", "--kits"], 0);
    assert!(!dir.join("memory.ye").exists() && !root.join("kits/saved.ye").exists());
}

#[test]
fn notes_are_project_scoped_and_survive_purge() {
    let p = Project::new();
    p.input(&["memory", "set", "api/notes"], "a long line\nmore", 0);
    p.run(&["memory", "set", "../bad", "x"], 2);
    p.run(&["memory", "set", "new", "x", "--no-store"], 2);
    assert!(p.run(&["memory", "list", "api"], 0).contains("api/notes"));
    p.run(&["memory", "edit", "api/notes", "long", "short"], 0);
    p.run(&["memory", "rename", "api/notes", "api/plan"], 0);
    p.run(&["purge"], 0);
    let text = p.run(&["memory", "get", "api/plan"], 0);
    assert!(text.contains("short line\nmore"), "{text}");
    fs::create_dir(p.0.path().join("work/other")).unwrap();
    assert!(
        p.run(&["-C", "other", "memory", "list"], 0)
            .contains("No memories")
    );
    p.run(&["memory", "delete", "api/plan"], 0);
    p.run(&["memory", "get", "api/plan"], 2);
    p.file(
        "Cargo.toml",
        "[package]\nname=\"sample\"\nversion=\"1.0.0\"\n",
    );
    p.run(&["memory", "init"], 0);
    assert!(p.run(&["memory", "get", "onboarding"], 0).contains("cargo"));
    p.run(&["memory", "init"], 2);
}

#[test]
#[ignore = "requires rust-analyzer and Rust sources"]
fn real_rename_distinguishes_same_named_functions() {
    let p = Project::new();
    p.file(
        "Cargo.toml",
        "[package]\nname=\"sample\"\nversion=\"1.0.0\"\nedition=\"2021\"\n",
    );
    p.file(
        "src/lib.rs",
        "pub mod other;\npub fn save() {}\npub fn hello() { save(); }\n",
    );
    p.file(
        "src/other.rs",
        "pub fn save() {}\npub fn work() { crate::save(); save(); }\n",
    );
    let locations = p.run(&["rename", "src/lib.rs", "save", "store", "--locations"], 0);
    assert_eq!(locations.lines().count(), 3, "{locations}");
    assert!(locations.contains("src/lib.rs:2:8 store"), "{locations}");
    assert!(saved(&p, "src/lib.rs").contains("pub fn save()"));
    p.run(
        &[
            "rename",
            "src/lib.rs",
            "save",
            "store",
            "--apply",
            "--locations",
        ],
        2,
    );
    p.run(&["rename", "src/lib.rs", "save", "store", "--apply"], 0);
    assert!(saved(&p, "src/lib.rs").contains("hello() { store(); }"));
    assert_eq!(
        saved(&p, "src/other.rs"),
        "pub fn save() {}\npub fn work() { crate::store(); save(); }\n"
    );
    p.file("src/lib.rs", "pub fn invalid() { let x = ; }\n");
    let diagnostics = p.run(&["diagnostics", "src/lib.rs"], 0);
    assert!(diagnostics.contains("error"), "{diagnostics}");
    let locations = p.run(&["diagnostics", "src/lib.rs", "--locations"], 0);
    assert!(locations.contains("error 1:"), "{locations}");
}

#[test]
fn server_symbols_and_scoped_patterns_resolve_precise_positions() {
    let p = fixture();
    p.file("demo.xyz", "class Box { save(){} }\n");
    let compact = lsp(
        &p,
        &["symbols", "demo.xyz", "--locations", "--kind", "method"],
        "ok",
        0,
    );
    assert_eq!(compact.trim(), "1:13 save");
    let out = lsp(
        &p,
        &["symbols", "demo.xyz", "--kind", "method", "--body"],
        "ok",
        0,
    );
    assert!(
        out.contains("demo.xyz:1:13 method Box/save\nsave(){}"),
        "{out}"
    );
    let out = lsp(
        &p,
        &["refs", "demo.xyz", "Box.save", "--definition"],
        "ok",
        0,
    );
    assert!(out.contains("demo.xyz:1:13"), "{out}");
    lsp(
        &p,
        &[
            "edit",
            "demo.xyz",
            "Box/save",
            "replace",
            "other(){}",
            "--apply",
        ],
        "ok",
        0,
    );
    assert_eq!(saved(&p, "demo.xyz"), "class Box { other(){} }\n");
    p.file(
        "demo.ts",
        "function one(){ call(); }\nfunction two(){ call(); }\n",
    );
    let args = [
        "refs",
        "demo.ts",
        r"(call)\(",
        "--definition",
        "--pattern",
        "--within",
        "two",
    ];
    assert!(lsp(&p, &args, "ok", 0).contains("demo.ts:2:17"));
    assert!(p.run(&args[..5], 2).contains("ambiguous pattern"));
}

#[test]
fn rust_implementation_scope_and_attributes_are_preserved() {
    let p = fixture();
    p.file(
        "a.rs",
        "pub struct Job;\nimpl Job { pub fn save() {} }\n#[test]\nfn check() {}\n",
    );
    assert!(!p.run(&["def", "Job", "a.rs"], 0).contains("impl Job"));
    assert!(p.run(&["def", "Job.save", "a.rs"], 0).contains("fn save"));
    p.run(
        &[
            "edit",
            "a.rs",
            "check",
            "before",
            "fn before() {}",
            "--apply",
        ],
        0,
    );
    assert!(saved(&p, "a.rs").contains("fn before() {}\n#[test]\nfn check()"));
    lsp(
        &p,
        &["edit", "a.rs", "check", "delete", "--apply"],
        "empty",
        0,
    );
    assert!(!saved(&p, "a.rs").contains("#[test]"));
}
