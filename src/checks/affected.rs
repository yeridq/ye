use super::{Check, Project};
use crate::changes::Impact;
use anyhow::{Result, ensure};
use std::{collections::BTreeSet, fs, path::Path};

pub(super) fn select(impact: Impact) -> Result<(Vec<Check>, String)> {
    ensure!(
        std::env::current_dir()?.canonicalize()? == crate::storage::project()?,
        "Run verify --affected from the repository root"
    );
    let mut tests: Vec<_> = Project::detect()?
        .checks
        .into_iter()
        .filter(|c| c.kind == "test")
        .collect();
    ensure!(
        !tests.is_empty(),
        "No test commands detected here · use ye verify --file checks.json"
    );
    let full = "Affected tests uncertain · using all detected tests".to_owned();
    if tests.len() != 1
        || impact.incomplete
        || impact.tests.is_empty()
        || impact.tests.len() > 128
        || impact
            .tests
            .iter()
            .any(|file| !Path::new(file).is_file() || file.chars().any(char::is_control))
    {
        return Ok((tests, full));
    }
    let Some(extra) = arguments(&tests[0].args[0], &impact.tests) else {
        return Ok((tests, full));
    };
    if extra.is_empty() || extra.iter().map(|s| s.len() + 3).sum::<usize>() > 6000 {
        return Ok((tests, full));
    }
    tests[0].args.extend(extra);
    Ok((
        tests,
        format!(
            "{} changed · {} affected test files",
            impact.changed.len(),
            impact.tests.len()
        ),
    ))
}

fn arguments(runner: &str, files: &BTreeSet<String>) -> Option<Vec<String>> {
    let paths = || files.iter().map(|s| format!("./{s}"));
    let mut args = Vec::new();
    match runner {
        "cargo" => {
            let mut targets = BTreeSet::new();
            let mut unit = false;
            for file in files {
                let stem = file.strip_suffix(".rs")?;
                if stem.starts_with("src/") {
                    unit = true;
                } else {
                    let name = stem.strip_prefix("tests/")?.split('/').next()?;
                    if name.starts_with('-')
                        || !(Path::new(&format!("tests/{name}.rs")).is_file()
                            || Path::new(&format!("tests/{name}/main.rs")).is_file())
                    {
                        return None;
                    }
                    targets.insert(name);
                }
            }
            if unit {
                if targets.is_empty() && Path::new("tests").is_dir() {
                    return None;
                }
                if Path::new("src/lib.rs").is_file() {
                    args.push("--lib".into());
                }
                if Path::new("src/main.rs").is_file() || Path::new("src/bin").is_dir() {
                    args.push("--bins".into());
                }
                if args.is_empty() {
                    return None;
                }
            }
            for name in targets {
                args.extend(["--test".into(), name.to_owned()]);
            }
        }
        "python" | "python3" if files.iter().all(|s| s.ends_with(".py")) => {
            args.push("--".into());
            args.extend(paths());
        }
        "npm" | "yarn" | "pnpm" | "bun" => {
            if !files.iter().all(|s| {
                s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
                    && matches!(
                        s.rsplit('.').next(),
                        Some("ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts")
                    )
            }) {
                return None;
            }
            let raw = fs::read("package.json").ok()?;
            let pkg: serde_json::Value =
                serde_json::from_slice(raw.strip_prefix(&[239, 187, 191]).unwrap_or(&raw)).ok()?;
            if runner == "npm" {
                args.push("--".into());
            }
            match pkg["scripts"]["test"].as_str()?.trim() {
                "jest" | "jest --runInBand" => args.push("--runTestsByPath".into()),
                "vitest" => args.push("--run".into()),
                "vitest run" | "node --test" | "bun test" => {}
                _ => return None,
            }
            args.extend(paths());
        }
        _ => return None,
    }
    Some(args)
}
