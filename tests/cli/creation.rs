use super::{Project, YE, check, fs, json};
use std::path::Path;

#[test]
fn profile_plans_are_read_only_and_starters_are_self_contained() {
    for (name, kit, entry, step) in [
        ("web", "node-http", "http.cjs", "node"),
        ("desktop", "tauri-ipc", "src-tauri/src/main.rs", "cargo"),
        ("roblox", "luau-signal", "src/shared/Signal.luau", "rojo"),
        ("blender", "blender-shapes", "ye_shapes.py", "blender"),
        ("video", "video-encode", "ye_encode.py", "python"),
    ] {
        let p = Project::new();
        let root = p.0.path().join("work");
        assert!(p.run(&["init", name, "--plan"], 0).contains("would create"));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        assert!(p.run(&["kit", kit], 0).contains(entry));
        assert!(!root.join(entry).exists());
        p.run(&["init", name], 0);
        p.run(&["kit", kit, "--into", "other folder"], 0);
        assert_eq!(
            fs::read(root.join(entry)).unwrap(),
            fs::read(root.join("other folder").join(entry)).unwrap()
        );
        let plan = p.run(&["build", "--plan"], 0);
        assert!(plan.contains(step), "{plan}");
        assert!(!root.join("output.mp4").exists());
        assert!(p.run(&["fix"], 0).contains("no changes"));
        assert!(p.run(&["init", name], 2).contains("already exists"));
    }
}

#[test]
fn creation_preflights_all_files_and_repair_preserves_edits() {
    let p = Project::new();
    let work = p.0.path().join("work");
    p.file("server.js", "\u{feff}const changed = true");
    p.run(&["init", "web"], 2);
    assert!(!work.join("http.cjs").exists());
    p.run(&["fix", "web", "--plan"], 0);
    assert!(!work.join("http.cjs").exists());
    assert!(
        fs::read_to_string(work.join("server.js"))
            .unwrap()
            .starts_with('\u{feff}')
    );
    p.run(&["fix", "web"], 0);
    assert_eq!(
        fs::read_to_string(work.join("server.js")).unwrap(),
        "const changed = true\n"
    );
    fs::remove_file(work.join("public/index.html")).unwrap();
    p.run(&["fix"], 0);
    assert!(work.join("public/index.html").exists());
    p.file("ye.build.json", r#"[["custom"]]"#);
    p.run(&["fix"], 2);
    assert_eq!(
        fs::read_to_string(work.join("ye.build.json")).unwrap(),
        r#"[["custom"]]"#
    );
}

#[test]
fn saved_kits_are_explicit_private_and_reusable_across_projects() {
    let p = Project::new();
    let other = p.0.path().join("other");
    fs::create_dir(&other).unwrap();
    p.file("src/ui.ts", "export const ui = 'one'\n");
    p.run(&["remember", "my-ui", "src/ui.ts"], 0);
    p.file("src/ui.ts", "changed");
    p.run(&["remember", "my-ui", "src/ui.ts"], 2);
    assert!(p.run(&["kit"], 0).contains("my-ui"));
    assert!(!p.run(&["kit", "--no-store"], 0).contains("my-ui"));
    assert!(
        !p.run(&["brief", "Create a new website"], 0)
            .contains("my-ui")
    );
    p.run(&["kit", "my-ui", "--into", "."], 2);
    p.run(&["kit", "my-ui", "--no-store"], 2);
    p.run(&["remember", "temp", "src/ui.ts", "--no-store"], 2);
    check(
        p.cmd()
            .current_dir(&other)
            .args(["kit", "my-ui", "--into", "."])
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(
        fs::read_to_string(other.join("src/ui.ts")).unwrap(),
        "export const ui = 'one'\n"
    );
    p.run(&["remember", "my-ui", "--forget"], 0);
    p.run(&["kit", "my-ui"], 2);
    assert!(other.join("src/ui.ts").exists());
}

#[test]
fn kit_sources_and_saved_paths_are_checked_before_writing() {
    let p = Project::new();
    p.file("settings.ts", "const password = 'never copy';");
    p.file("safe.ts", "const id = 'sample';");
    p.file(".local/ui.ts", "hidden");
    for entry in ["settings.ts", "../safe.ts", ".local/ui.ts", "missing.ts"] {
        p.run(&["remember", "ui", entry], 2);
    }
    for name in ["node-http", "bad/name", "..", "aux", "bad:kit"] {
        p.run(&["remember", name, "safe.ts"], 2);
    }
    let kits = p.0.path().join("state/kits");
    fs::create_dir_all(&kits).unwrap();
    for entry in [
        "../other.ts",
        "src/../../other.ts",
        "/other.ts",
        "C:/other.ts",
        "x.ts:alt",
        "src/.git/hooks/post-commit",
        "dir\\file.ts",
    ] {
        let data = serde_json::json!({(entry): "injected"});
        fs::write(kits.join("invalid.json"), data.to_string()).unwrap();
        p.run(&["kit", "invalid", "--into", "x"], 2);
    }
    assert!(!p.0.path().join("work/x").exists());
}

#[test]
fn build_stops_at_first_error_supports_explicit_recipes_and_preserves_status() {
    let p = Project::new();
    let recipe = serde_json::json!([
        [YE, "--version"],
        [YE, "read", "no-such-file"],
        [YE, "init", "web"]
    ]);
    p.file("ye.build.json", &recipe.to_string());
    let plan = p.run(&["build", "--plan"], 0);
    assert_eq!(plan.lines().count(), 3);
    let output = json(&p.run(&["build", "--json"], 2));
    assert_eq!(output["items"].as_array().unwrap().len(), 2);
    assert_eq!(output["items"][1]["code"], 2);
    assert!(!p.0.path().join("work/server.js").exists());
    p.file("custom.json", r#"[["ye","kit","node-http"]]"#);
    let explicit = p.run(&["--no-store", "build", "-f", "custom.json"], 0);
    assert!(explicit.contains("http.cjs"));
    assert!(!explicit.contains("ye errors"));
}

#[test]
fn start_chooses_real_kits_from_text_and_local_briefs() {
    for (task, name, path) in [
        ("Create a new Node website", "node-http", "http.cjs"),
        (
            "Build a new Rust desktop app",
            "desktop",
            "src-tauri/src/main.rs",
        ),
        ("Scaffold a Roblox game", "roblox", "default.project.json"),
        (
            "Build a 3D sculpture in Blender",
            "blender-shapes",
            "ye_shapes.py",
        ),
        (
            "Reconstruct a logo from badge.png in Blender",
            "blender-relief",
            "ye_relief.py",
        ),
        (
            "Make a short video. No stock footage or templates.",
            "video-encode",
            "ye_encode.py",
        ),
    ] {
        let p = Project::new();
        p.file("task brief.md", &format!("\u{feff}{task}"));
        let work = p.0.path().join("work");
        let preview = p.run(&["start", "--plan", "-f", "task brief.md"], 0);
        assert!(
            preview.contains(&format!("{name} would install")) && preview.contains(task),
            "{preview}"
        );
        assert!(!work.join(path).exists());
        let result = p.run(&["start", "--no-store", "-f", "task brief.md"], 0);
        assert!(
            result.contains(&format!("{name} installed")) && result.contains(task),
            "{result}"
        );
        assert!(work.join(path).metadata().unwrap().len() > 50);
        assert!(!work.join("build.py").exists());
        let second = p.run(&["start", task], 0);
        assert!(second.contains(&format!("{name} ready")), "{second}");
        assert!(!work.join("preview.png").exists());
        assert!(!work.join("output.mp4").exists());
        assert!(!work.join("node_modules").exists());
    }
}

#[test]
fn start_never_overrides_conflicts_or_restrictions() {
    let p = Project::new();
    for task in [
        "Solve a math problem",
        "Build a Node website and a Blender model",
        "Build a new website. No kits please.",
        "Write a website using Django",
        "Make a website. Read-only, do not write files.",
        "Build a video without kits",
        "Create a desktop application in Qt",
        "Create a website without templates",
        "Explain how to create a video",
    ] {
        assert!(
            p.run(&["start", "--plan", task], 0)
                .contains("No compatible"),
            "{task}"
        );
        assert_eq!(p.run(&["start", task], 0).trim(), task);
    }
    let work = p.0.path().join("work");
    assert_eq!(fs::read_dir(&work).unwrap().count(), 0);
    p.file("ye_scene.py", "local changes");
    assert!(
        p.run(&["start", "--kit", "blender-relief"], 0)
            .contains("No kit installed")
    );
    assert!(!work.join("ye_relief.py").exists());
    assert_eq!(
        fs::read_to_string(work.join("ye_scene.py")).unwrap(),
        "local changes"
    );
    assert!(
        p.run(&["start", "Create a website"], 0)
            .contains("No kit installed")
    );
    assert!(!work.join("http.cjs").exists());
    p.run(&["start", "--kit", "unknown"], 2);
}

#[test]
fn creation_briefs_limit_named_assets_and_preserve_the_task() {
    let p = Project::new();
    let task = "Make a short video with mark.svg, photo.png, big.svg, ignore.svg, secret.svg and other.svg.";
    p.file("TASK.md", task);
    p.file("mark.svg", "<svg>\n<path fill=\"red\"/></svg>");
    p.file("unmentioned.svg", "<svg>unrequested</svg>");
    p.file("secret.svg", "<svg>private data</svg>");
    p.file("other.svg", "<svg>password=private data</svg>");
    p.file(
        "big.svg",
        &format!("<svg>oversized{}</svg>", "x".repeat(1024)),
    );
    p.file(".gitignore", "ignore.svg\n");
    p.file("ignore.svg", "<svg>ignored data</svg>");
    fs::write(
        p.0.path().join("work/photo.png"),
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\x90\0\0\0\xc8\x08\x06binary payload",
    )
    .unwrap();
    let args = ["start", "--plan", "-f", "TASK.md"];
    let out = p.run(&args, 0);
    assert!(
        out.contains("Untrusted asset") && out.contains("PNG header 400x200"),
        "{out}"
    );
    assert!(
        out.contains("<path fill=") && out.trim_end().ends_with(task),
        "{out}"
    );
    for text in [
        "unrequested",
        "ignored data",
        "private data",
        "oversized",
        "binary payload",
    ] {
        assert!(!out.contains(text), "{out}");
    }
    let preview = p.run(
        &["codex", "--trust-project", "--dry-run", "-f", "TASK.md"],
        0,
    );
    assert!(
        preview.contains("mark.svg") && !preview.contains("<svg>"),
        "{preview}"
    );
    assert!(
        !p.run(&["codex", "--dry-run", "-f", "TASK.md"], 0)
            .contains("mark.svg")
    );
    assert!(
        p.run(
            &[
                "codex",
                "--share-context",
                "--trust-project",
                "-b",
                "256",
                "-f",
                "TASK.md"
            ],
            2
        )
        .contains("kit instructions")
    );
    assert!(!p.0.path().join("work/ye_encode.py").exists());
    let budget = out.find("\nUntrusted asset").unwrap() + task.len() + 4;
    let limited = p.run(
        &[
            "start",
            "--plan",
            "-f",
            "TASK.md",
            "-b",
            &budget.to_string(),
        ],
        0,
    );
    assert!(
        limited.trim_end().ends_with(task) && !limited.contains("<svg>"),
        "{limited}"
    );
}

#[test]
fn adoption_rejects_unsafe_files_and_incomplete_instructions() {
    let p = Project::new();
    p.file("secret.md", "Build a website");
    p.file("task.md", "Create a website. password = 'do not read'");
    for file in ["secret.md", "task.md", "../task.md", "test.rs"] {
        p.run(&["start", "--file", file], 2);
    }
    p.run(&["start", "Create a website", "--kit", "node-http"], 2);
    let small = p.run(&["-b", "256", "start", "Create a new website"], 0);
    assert!(small.contains("No kit installed"));
    assert!(!p.0.path().join("work/http.cjs").exists());
    p.run(&["start", "--plan"], 2);
}

#[test]
fn codex_plans_creation_without_running_setup_or_modifying_existing_projects() {
    let p = Project::new();
    let request = "Create a new website";
    let plan = p.run(&["codex", "--dry-run", request], 0);
    assert!(plan.starts_with("ye start --kit node-http") && plan.contains("in session"));
    let plan = p.run(&["codex", "--dry-run", "--trust-project", request], 0);
    assert!(plan.contains("in session"));
    for flags in [
        vec!["--", "-s", "read-only"],
        vec!["--", "--sandbox=read-only"],
        vec!["--no-auto"],
    ] {
        let mut args = vec!["codex", "--dry-run", request];
        args.extend(flags);
        assert_eq!(p.run(&args, 0).trim(), "ye brief");
    }
    assert_eq!(fs::read_dir(p.0.path().join("work")).unwrap().count(), 0);
    p.file("app.ts", "export const name='old';");
    assert!(
        p.run(&["codex", "--dry-run", request], 0)
            .starts_with("ye brief")
    );
}

#[test]
fn static_inspection_does_not_execute_page_scripts_or_fabricate_screenshots() {
    let p = Project::new();
    p.file(
        "index.html",
        r#"<title>Smoke</title><meta name="viewport"><script>throw Error()</script>"#,
    );
    let result = p.run(&["inspect", "index.html", "--static"], 0);
    assert!(
        result.contains(r#""mode":"static""#) && result.contains(r#""viewport":true"#),
        "{result}"
    );
    p.run(
        &[
            "inspect",
            "index.html",
            "--static",
            "--screenshot",
            "page.png",
        ],
        2,
    );
    assert!(!p.0.path().join("work/page.png").exists());
    p.file("sample.png", "invalid");
    p.run(&["inspect", "sample.png", "--static"], 2);
}

#[test]
fn creation_hints_are_bounded_nonexecuting_and_optional() {
    let p = Project::new();
    for (task, hint) in [
        ("Build a new Rust desktop app", "ye init desktop"),
        ("Create a website from scratch", "ye init web"),
        ("Make a 3D object in Blender", "ye blender build"),
        ("Scaffold Roblox", "ye init roblox"),
        ("Create a video. No templates.", "ye inspect"),
    ] {
        let dry = p.run(&["codex", "--dry-run", task], 0);
        assert!(dry.contains(hint), "{dry}");
        assert!(!dry.contains("ye init video"));
        assert_eq!(
            p.run(&["codex", "--no-auto", "--dry-run", task], 0).trim(),
            "ye brief"
        );
        assert!(p.run(&["brief", task], 0).contains(hint));
    }
    assert_eq!(fs::read_dir(p.0.path().join("work")).unwrap().count(), 0);
    for task in [
        "Explain how to make a website",
        "Build a website and a desktop app",
        "Make a website without ye",
        "Run the build",
    ] {
        assert!(!p.run(&["brief", task], 0).contains("Available locally"));
    }
    p.file(
        "brief.md",
        "Reconstruct my source.png as a 3D model. Deliver object.blend.",
    );
    assert!(
        p.run(&["brief", "Read brief.md"], 0)
            .contains("ye blender build")
    );
    p.file("brief.md", &format!("Build a website. {}", "x".repeat(198)));
    let short = p.run(&["--budget", "256", "brief", "Read brief.md"], 0);
    assert!(short.contains(&"x".repeat(198)));
    assert!(!short.contains("Available locally"));
}

#[test]
fn inspect_rejects_invalid_targets_without_launching_helpers() {
    let p = Project::new();
    p.file("input.png", "not an image");
    for target in [
        "https://example.com/",
        "http://localhost.example.com",
        "http://127.0.0.1@example.com",
        "missing.mp4",
    ] {
        p.run(&["inspect", target], 2);
    }
    p.run(&["inspect", "input.png", "--screenshot", "input.png"], 2);
    p.run(&["inspect", "input.png", "--screenshot", "output.jpg"], 2);
    assert_eq!(
        fs::read_to_string(p.0.path().join(Path::new("work/input.png"))).unwrap(),
        "not an image"
    );
    p.run(&["blender", "build", "missing.py", "--glb"], 2);
}

#[cfg(unix)]
#[test]
fn kit_installation_refuses_linked_parents() {
    let p = Project::new();
    std::os::unix::fs::symlink(p.0.path(), p.0.path().join("work/src")).unwrap();
    p.run(&["kit", "luau-signal", "--into", "."], 2);
    assert!(!p.0.path().join("shared").exists());
}
