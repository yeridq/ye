use std::{fs, path::PathBuf, process::Command};
use tempfile::TempDir;

struct Project(TempDir);
impl Project {
    fn new() -> Self {
        let p = Self(tempfile::tempdir().unwrap());
        fs::create_dir(p.root()).unwrap();
        p
    }

    fn root(&self) -> PathBuf {
        self.0.path().join("project")
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.root().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn run(&self, args: &[&str], code: i32) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_ye"))
            .current_dir(self.root())
            .env("YE_HOME", self.0.path().join("state"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }
}

#[test]
fn identical_roots_follow_both_imports_and_preserve_order() {
    let p = Project::new();
    for (dir, rate) in [("a", 2), ("b", 3)] {
        p.write(
            &format!("{dir}/client.ts"),
            "import {rate} from './rate';\nexport const fee = 5 * rate;",
        );
        p.write(
            &format!("{dir}/rate.ts"),
            &format!("export const rate = {rate};"),
        );
    }
    let text = p.run(
        &[
            "brief",
            "inspect b/client.ts then a/client.ts and b/client.ts",
        ],
        0,
    );
    assert_eq!(text.matches("5 * rate").count(), 1, "{text}");
    assert!(
        text.contains("a/client.ts\n(identical to b/client.ts)"),
        "{text}"
    );
    assert!(text.contains("rate = 2") && text.contains("rate = 3"));
    assert!(text.find("b/rate.ts").unwrap() < text.find("a/rate.ts").unwrap());
}

#[test]
fn hints_are_scoped_and_do_not_displace_evidence() {
    let p = Project::new();
    p.write("demo.ts", "export const active = true;");
    let bare = p.run(&["brief", "explain demo.ts"], 0);
    assert!(!bare.contains("PATH:"));
    let hints = p.run(&["brief", "use git and git to inspect demo.ts"], 0);
    assert!(hints.starts_with(bare.trim_end()) && hints.contains("PATH: git"));
    assert_eq!(hints.matches("git").count(), 1);
    assert!(!hints.contains(&p.root().to_string_lossy().into_owned()));
    p.write("demo.ts", &"x".repeat(246));
    let tight = p.run(&["brief", "inspect demo.ts with git", "--budget", "256"], 0);
    assert_eq!(
        tight,
        p.run(&["brief", "inspect demo.ts", "--budget", "256"], 0)
    );
}

#[test]
fn structure_is_fresh_private_and_disposable() {
    let p = Project::new();
    for n in 0..140 {
        p.write(&format!("src/m{n}.ts"), "export const bodyOnly = 10;");
    }
    p.write("src/.gitignore", "m12.ts\n");
    let cache = p.0.path().join("state");
    p.run(&["brief", "read src/m2.ts", "--no-store"], 0);
    assert!(!cache.exists());
    let read = |path: &str| p.run(&["brief", path], 0);
    assert!(read("src/m2.ts").contains("bodyOnly"));
    let file = fs::read_dir(cache)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("structure.json");
    let saved = fs::read_to_string(&file).unwrap();
    assert!(saved.contains("m2.ts") && !saved.contains("bodyOnly"));
    let stamp = file.metadata().unwrap().modified().unwrap();
    p.write("src/m2.ts", "export const fresh = 20;");
    assert!(read("src/m2.ts").contains("fresh"));
    assert_eq!(stamp, file.metadata().unwrap().modified().unwrap());
    p.write("src/m2.ts", "const password = 'NEVER_SEND';");
    assert!(!read("src/m2.ts").contains("NEVER_SEND"));
    p.write("src/.gitignore", "m13.ts\n");
    assert!(!read("src/m13.ts").contains("bodyOnly"));
    assert!(read("src/m12.ts").contains("bodyOnly"));
    p.write("src/new.ts", "export const added = true;");
    assert!(read("src/new.ts").contains("added"));
    fs::rename(p.root().join("src/new.ts"), p.root().join("src/renamed.ts")).unwrap();
    assert!(read("src/renamed.ts").contains("added"));
    fs::remove_file(p.root().join("src/renamed.ts")).unwrap();
    assert!(!read("src/renamed.ts").contains("added"));
    fs::write(&file, b"broken").unwrap();
    assert!(read("src/m3.ts").contains("bodyOnly"));
    assert!(fs::metadata(&file).unwrap().len() > 10);
    p.run(&["purge"], 0);
    assert!(!file.exists());
}

#[test]
fn repeated_batch_requests_preserve_ranges_failures_and_slots() {
    let p = Project::new();
    p.write("a.py", "def today():\n    return 42\n");
    p.write("ops.json", r#"[["read","a.py","2:2"],["read","absent"],["read","a.py","-s","today"],["read","a.py","2:2"],["read","absent"]]"#);
    let out = p.run(&["batch", "-f", "ops.json", "--json"], 1);
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    let items = json["items"].as_array().unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(items[0], items[3]);
    assert_eq!(items[1], items[4]);
    assert_eq!(items[1]["code"], 2);
    assert!(items[0]["text"].as_str().unwrap().contains("return 42"));
    assert!(items[2]["text"].as_str().unwrap().contains("def today"));
}

#[test]
fn external_ignore_changes_invalidate_warm_listing() {
    let p = Project::new();
    for i in 0..132 {
        p.write(&format!("src/f{i}.ts"), "export const flag = true;");
    }
    p.write(".git/info/exclude", "src/f10.ts\n");
    let show = |name| p.run(&["brief", name], 0).contains("flag = true");
    assert!(show("src/f11.ts"));
    assert!(!show("src/f10.ts"));
    p.write(".git/info/exclude", "src/f11.ts\n");
    assert!(show("src/f10.ts"));
    assert!(!show("src/f11.ts"));
    fs::write(p.0.path().join(".ignore"), "project/src/f12.ts\n").unwrap();
    assert!(!show("src/f12.ts"));
}

#[test]
fn partial_matches_and_log_diagnoses_are_not_aliased() {
    let p = Project::new();
    let source =
        "export function configureApp() { return 1; }\n".to_owned() + &"// pad\n".repeat(200);
    for id in ["left", "right"] {
        p.write(&format!("{id}.ts"), &source);
        p.write(&format!("{id}.log"), "error: buffer overflow\n");
    }
    let out = p.run(
        &[
            "brief",
            "configureApp in left.ts right.ts left.log right.log",
        ],
        0,
    );
    assert_eq!(out.matches("return 1").count(), 2, "{out}");
    assert_eq!(out.matches("buffer overflow").count(), 2, "{out}");
    assert!(!out.contains("identical to"));
}
