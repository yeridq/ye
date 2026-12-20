use anyhow::{Context, Result};
use git2::{Repository, StatusOptions};
use std::{collections::BTreeSet, env, fs, path::Path, process::Command};

fn locked_version(version: &str) -> bool {
    fs::read_to_string("Cargo.lock")
        .ok()
        .and_then(|s| s.parse::<toml::Table>().ok())
        .is_some_and(|lock| {
            lock.get("package")
                .and_then(toml::Value::as_array)
                .is_some_and(|packages| {
                    packages.iter().any(|p| {
                        p.get("name").and_then(toml::Value::as_str) == Some("ye")
                            && p.get("version").and_then(toml::Value::as_str) == Some(version)
                            && p.get("source").is_none()
                    })
                })
        })
}

pub(super) fn inspect(
    lines: &mut Vec<String>,
    tools: &mut BTreeSet<&str>,
    manifests: &[&str],
) -> Result<bool> {
    let mut blocked = false;
    let mut check = |ok: bool, subject: String| {
        blocked |= !ok;
        lines.push(format!("{} {subject}", if ok { "ok" } else { "blocked" }));
    };
    check(!manifests.is_empty(), "project manifest".into());
    let mut version = None;
    let mut ye = false;
    if manifests.contains(&"Cargo.toml") {
        let cargo = fs::read_to_string("Cargo.toml")?
            .parse::<toml::Table>()
            .context("invalid Cargo.toml")?;
        if let Some(pkg) = cargo.get("package") {
            let inherited = pkg
                .get("version")
                .and_then(|v| v.get("workspace"))
                .and_then(toml::Value::as_bool)
                == Some(true);
            version = pkg
                .get("version")
                .and_then(toml::Value::as_str)
                .or_else(|| {
                    if !inherited {
                        return None;
                    }
                    cargo
                        .get("workspace")?
                        .get("package")?
                        .get("version")?
                        .as_str()
                })
                .map(str::to_owned);
            ye = pkg.get("name").and_then(toml::Value::as_str) == Some("ye");
            check(version.is_some(), "Cargo package version".into());
        }
    } else if manifests.contains(&"package.json") {
        let pkg = fs::read_to_string("package.json")?;
        let data: serde_json::Value = serde_json::from_str(pkg.trim_start_matches('\u{feff}'))?;
        version = data["version"].as_str().map(str::to_owned);
        check(version.is_some(), "npm package version".into());
    } else if manifests.contains(&"pyproject.toml") {
        let py = fs::read_to_string("pyproject.toml")?.parse::<toml::Table>()?;
        version = py
            .get("project")
            .and_then(|p| p.get("version"))
            .and_then(toml::Value::as_str)
            .map(str::to_owned);
    }
    match Repository::discover(".") {
        Ok(repo) => {
            let head = repo.head().and_then(|h| h.peel_to_commit()).ok();
            check(head.is_some(), "committed Git baseline".into());
            let mut opts = StatusOptions::new();
            opts.include_untracked(true)
                .recurse_untracked_dirs(true)
                .include_ignored(false);
            let changes = repo.statuses(Some(&mut opts))?;
            check(
                changes.is_empty(),
                format!("Git worktree · {} pending paths", changes.len()),
            );
            check(
                repo.state() == git2::RepositoryState::Clean,
                "no unfinished Git operation".into(),
            );
            if let Some(v) = &version {
                let tag = format!("v{v}");
                let valid =
                    !v.is_empty() && git2::Reference::is_valid_name(&format!("refs/tags/{tag}"));
                check(valid, format!("release tag {tag}"));
                if valid {
                    match repo.find_reference(&format!("refs/tags/{tag}")) {
                        Ok(existing) => {
                            let same = head.as_ref().is_some_and(|h| {
                                existing.peel_to_commit().is_ok_and(|c| c.id() == h.id())
                            });
                            check(same, format!("{tag} already exists · must point to HEAD"));
                        }
                        Err(e) if e.code() == git2::ErrorCode::NotFound => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                if let Ok(reference) = env::var("GITHUB_REF")
                    && let Some(actual) = reference.strip_prefix("refs/tags/")
                {
                    check(actual == tag, format!("workflow tag must match {tag}"));
                }
            }
        }
        Err(e) => check(false, format!("Git repository · {}", e.message())),
    }
    if ye {
        tools.extend([
            "git",
            "pwsh",
            "powershell",
            "node",
            "python",
            "rg",
            "rustup",
            "rustfmt",
            "rust-analyzer",
        ]);
        for file in [
            "scripts/package.ps1",
            "scripts/publish.ps1",
            "scripts/release-checks.ps1",
            ".github/workflows/publish.yml",
        ] {
            check(
                fs::metadata(file).is_ok_and(|m| m.is_file() && m.len() > 0),
                file.into(),
            );
        }
        let version = version.as_deref().unwrap_or_default();
        check(
            locked_version(version),
            format!("Cargo.lock matches Ye {version}"),
        );
        check(
            fs::read_to_string("docs/RELEASE_NOTES.md")
                .is_ok_and(|notes| crate::updates::notes_fit_manifest(version, &notes)),
            "docs/RELEASE_NOTES.md · nonempty notes within the 64 KiB update manifest limit".into(),
        );
        check(
            crate::updates::version(version).is_ok(),
            "stable Ye version X.Y.Z".into(),
        );
        let toolchain = which::which("rustup")
            .ok()
            .filter(|path| {
                path.is_absolute() && !path.starts_with(env::current_dir().unwrap_or_default())
            })
            .and_then(|rustup| {
                Command::new(rustup)
                    .args(["which", "--toolchain", "stable", "rustc"])
                    .output()
                    .ok()
            })
            .filter(|v| v.status.success())
            .and_then(|v| {
                Path::new(String::from_utf8_lossy(&v.stdout).trim())
                    .parent()?
                    .parent()
                    .map(Path::to_owned)
            });
        for (label, path) in [
            ("rust-src", "lib/rustlib/src/rust/library/core/src/lib.rs"),
            ("rust-analyzer", "bin/rust-analyzer.exe"),
        ] {
            check(
                toolchain
                    .as_ref()
                    .is_some_and(|root| root.join(path).is_file()),
                format!("stable component {label}"),
            );
        }
        lines.push(
            "GitHub release environment and credentials require workflow verification".into(),
        );
    }
    Ok(blocked)
}
