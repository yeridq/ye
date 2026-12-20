use super::Output;
use crate::archive_limits as limits;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

fn destination(key: &str) -> Result<PathBuf> {
    let mut parts = key.split('/');
    let mut out = PathBuf::new();
    while let Some(folder) = parts.next() {
        ensure!(
            folder == "node_modules",
            "expected node_modules path in lockfile"
        );
        let first = parts.next().context("missing package name")?;
        let mut names = vec![first];
        if first.starts_with('@') {
            names.push(parts.next().context("missing scoped package name")?);
        }
        out.push(folder);
        for name in names {
            ensure!(
                !name.is_empty()
                    && !name.starts_with('.')
                    && !name.ends_with('.')
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-@.".contains(&b)),
                "invalid package path"
            );
            out.push(name);
        }
    }
    Ok(out)
}

fn bytes(resolved: &str) -> Result<Vec<u8>> {
    let data = if let Some(path) = resolved.strip_prefix("file:") {
        ensure!(
            Path::new(path)
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
            "expected a relative package tarball"
        );
        fs::read(path)?
    } else {
        let uri = url::Url::parse(resolved)?;
        ensure!(
            uri.scheme() == "https" && uri.host_str() == Some("registry.npmjs.org"),
            "only the public npm registry and relative file tarballs are supported"
        );
        ureq::get(uri.as_str())
            .call()?
            .body_mut()
            .with_config()
            .limit(128 * 1024 * 1024)
            .read_to_vec()?
    };
    Ok(data)
}

fn unpack(entry: &Value, dir: &Path) -> Result<()> {
    let digest = entry["integrity"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha512-"))
        .context("lockfile needs sha512 integrity")?;
    let archive = bytes(
        entry["resolved"]
            .as_str()
            .context("missing resolved tarball")?,
    )?;
    ensure!(
        Sha512::digest(&archive)[..] == STANDARD.decode(digest)?,
        "package checksum mismatch"
    );
    let gz = flate2::read::GzDecoder::new(archive.as_slice());
    let mut tar = tar::Archive::new(gz.take(limits::DISK));
    let mut left = limits::DISK;
    for (index, item) in tar.entries()?.enumerate() {
        ensure!(
            index < limits::ENTRIES,
            "package archive exceeds {} entries",
            limits::ENTRIES
        );
        let mut item = item?;
        let size = item.size();
        limits::charge(&mut left, size)?;
        let path = item.path()?;
        let relative = path
            .strip_prefix("package")
            .context("expected package/ in tarball")?;
        ensure!(
            relative
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
            "invalid archive entry"
        );
        let target = dir.join(relative);
        if item.header().entry_type().is_dir() {
            fs::create_dir_all(target)?;
            continue;
        }
        ensure!(
            item.header().entry_type().is_file(),
            "expected ordinary package contents"
        );
        fs::create_dir_all(target.parent().context("invalid package file")?)?;
        let mut file = fs::File::create_new(target)?;
        limits::copy(&mut item, &mut file, size)?;
    }
    let manifest: Value = serde_json::from_slice(&fs::read(dir.join("package.json"))?)?;
    ensure!(
        manifest["version"].is_string() && manifest["version"] == entry["version"],
        "version differs from lockfile"
    );
    Ok(())
}

pub(super) fn install(args: &[String]) -> Result<Output> {
    ensure!(
        args.iter().all(|s| matches!(
            s.as_str(),
            "--ignore-scripts" | "--no-fund" | "--no-audit" | "--dry-run"
        )),
        "expected npm install or ci with an existing package-lock.json"
    );
    let pkg: Value = serde_json::from_slice(&fs::read("package.json")?)?;
    let lock: Value = serde_json::from_slice(
        &fs::read("package-lock.json").context("expected package-lock.json v2 or v3")?,
    )?;
    let packages = lock["packages"]
        .as_object()
        .context("expected a v2 or v3 package lock")?;
    let root = packages.get("").context("missing root package")?;
    for key in ["dependencies", "devDependencies", "optionalDependencies"] {
        ensure!(
            pkg[key] == root[key],
            "package.json and lockfile disagree on {key}"
        );
        if let Some(deps) = pkg[key].as_object() {
            for dep in deps.keys() {
                ensure!(
                    packages.contains_key(&format!("node_modules/{dep}")),
                    "missing locked package {dep}"
                );
            }
        }
    }
    let mut pending = Vec::new();
    for (key, entry) in packages {
        if key.is_empty() {
            continue;
        }
        let path = destination(key)?;
        if let Some(systems) = entry["os"].as_array() {
            let os = match std::env::consts::OS {
                "windows" => "win32",
                "macos" => "darwin",
                s => s,
            };
            if !systems.iter().any(|s| s == os) {
                ensure!(
                    entry["optional"] == true,
                    "package {key} needs another operating system"
                );
                continue;
            }
        }
        pending.push((path, entry));
    }
    if args.iter().any(|s| s == "--dry-run") {
        return Ok(Output::line(format!("{} locked packages", pending.len())));
    }
    let modules = Path::new("node_modules");
    ensure!(
        !modules.try_exists()? && !modules.is_symlink(),
        "node_modules exists · locked installs require a fresh directory"
    );
    let stage = tempfile::Builder::new()
        .prefix(".ye-install-")
        .tempdir_in(".")?;
    fs::create_dir(stage.path().join(modules))?;
    for (path, entry) in &pending {
        unpack(entry, &stage.path().join(path)).with_context(|| path.display().to_string())?;
    }
    fs::rename(stage.path().join(modules), modules)?;
    Ok(Output::line(format!(
        "{} installed · lifecycle scripts skipped",
        pending.len()
    )))
}
