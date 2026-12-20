use crate::{Report, brief, storage, storage::private};
use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

pub(super) type Files = BTreeMap<String, String>;
type Sources = &'static [(&'static str, &'static str)];

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Profile {
    Web,
    Desktop,
    Roblox,
    Blender,
    Video,
}

const BUILTINS: &[(&str, &str, Sources)] = &[
    (
        "node-http",
        "Local web server, JSON routes, in-process checks and PNG tools",
        &[
            ("http.cjs", include_str!("kits/http.cjs")),
            ("raster.cjs", include_str!("kits/raster.cjs")),
        ],
    ),
    (
        "tauri-ipc",
        "Rust command and Tauri frontend",
        &[
            ("src-tauri/src/main.rs", include_str!("kits/desktop.rs")),
            ("ui/index.html", include_str!("kits/desktop.html")),
        ],
    ),
    (
        "luau-signal",
        "Typed event wrapper for Roblox",
        &[("src/shared/Signal.luau", include_str!("kits/Signal.luau"))],
    ),
    (
        "blender-shapes",
        "Materials, beveled boxes and cylinders for bpy",
        &[
            ("ye_shapes.py", include_str!("kits/ye_shapes.py")),
            ("ye_scene.py", include_str!("scene.py")),
        ],
    ),
    (
        "blender-relief",
        "Extruded artwork from alpha contours, with UVs and an orthographic camera",
        &[
            ("ye_relief.py", include_str!("kits/ye_relief.py")),
            ("ye_scene.py", include_str!("scene.py")),
        ],
    ),
    (
        "python-exact",
        "Exact matrix arithmetic and grouped checks using Python's standard library",
        &[("ye_exact.py", include_str!("kits/ye_exact.py"))],
    ),
    (
        "video-encode",
        "Encode RGB frames, mux WAV audio and verify the result with FFmpeg",
        &[
            ("ye_encode.py", include_str!("kits/ye_encode.py")),
            ("ye_inspect.py", include_str!("inspect.py")),
        ],
    ),
];

impl Profile {
    fn kit(self) -> &'static str {
        match self {
            Self::Web => "node-http",
            Self::Desktop => "tauri-ipc",
            Self::Roblox => "luau-signal",
            Self::Blender => "blender-shapes",
            Self::Video => "video-encode",
        }
    }

    pub(super) fn files(self) -> Files {
        let (recipe, files): (&str, Sources) = match self {
            Self::Web => (
                r#"[["node","--check","server.js"],["node","smoke.test.cjs"]]"#,
                &[
                    ("server.js", include_str!("kits/server.js")),
                    ("public/index.html", include_str!("kits/web.html")),
                    ("smoke.test.cjs", include_str!("kits/smoke.test.cjs")),
                    (
                        "package.json",
                        r#"{"private":true,"scripts":{"start":"node server.js","test":"node smoke.test.cjs"}}
"#,
                    ),
                ],
            ),
            Self::Desktop => (
                r#"[["cargo","build","--manifest-path","src-tauri/Cargo.toml"]]"#,
                &[
                    ("src-tauri/Cargo.toml", include_str!("kits/desktop.toml")),
                    ("src-tauri/build.rs", include_str!("kits/desktop-build.rs")),
                    (
                        "src-tauri/tauri.conf.json",
                        include_str!("kits/tauri.conf.json"),
                    ),
                ],
            ),
            Self::Roblox => (
                r#"[["rojo","build","default.project.json","-o","place.rbxlx"]]"#,
                &[
                    (
                        "default.project.json",
                        include_str!("kits/default.project.json"),
                    ),
                    (
                        "src/server/main.server.luau",
                        include_str!("kits/main.server.luau"),
                    ),
                ],
            ),
            Self::Blender => (
                r#"[["ye","blender","build","model.py","--studio","--render","--glb","--validate"]]"#,
                &[("model.py", include_str!("kits/model.py"))],
            ),
            Self::Video => (
                r#"[["python","build.py"]]"#,
                &[("build.py", include_str!("kits/video.py"))],
            ),
        };
        let mut result = builtin(self.kit()).unwrap();
        result.extend(owned(files));
        result.insert("ye.build.json".into(), format!("{recipe}\n"));
        result
    }
}

fn owned(files: Sources) -> Files {
    files
        .iter()
        .map(|&(p, s)| (p.to_owned(), s.to_owned()))
        .collect()
}

pub(super) fn builtin(name: &str) -> Option<Files> {
    BUILTINS.iter().find(|b| b.0 == name).map(|b| owned(b.2))
}

fn local_path(path: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for component in path.components() {
        let Component::Normal(part) = component else {
            bail!("expected a relative file path")
        };
        let part = part.to_str().context("expected a UTF-8 file path")?;
        let base = part.split('.').next().unwrap().to_ascii_lowercase();
        ensure!(
            !part.starts_with('.')
                && !part.ends_with([' ', '.'])
                && !part.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
                && !part.chars().any(char::is_control)
                && !matches!(base.as_str(), "con" | "prn" | "aux" | "nul")
                && !["com", "lpt"].iter().any(|s| base
                    .strip_prefix(s)
                    .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())),
            "invalid file name: {part}"
        );
        parts.push(part);
    }
    ensure!(!parts.is_empty(), "expected a file path");
    Ok(parts.join("/"))
}

pub(super) fn regular(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.is_symlink()
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(regular(&meta), "refusing link: {}", path.display());
            Ok(Some(meta))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn validate(files: &Files) -> Result<()> {
    ensure!((1..=64).contains(&files.len()), "expected 1–64 files");
    let mut names = std::collections::BTreeSet::new();
    for name in files.keys() {
        let path = Path::new(name);
        ensure!(
            local_path(path)? == *name && names.insert(name.to_ascii_lowercase()),
            "invalid or duplicate path: {name}"
        );
        ensure!(
            !path
                .ancestors()
                .skip(1)
                .any(|p| names.contains(&p.to_string_lossy().to_ascii_lowercase())),
            "conflicting path: {name}"
        );
    }
    Ok(())
}

fn write(path: &Path, data: &[u8], replace: bool) -> Result<()> {
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(data)?;
    if replace {
        tmp.as_file()
            .set_permissions(fs::metadata(path)?.permissions())?;
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

pub(super) fn install(files: Files, dir: &Path, plan: bool, repair: bool) -> Result<Report> {
    validate(&files)?;
    let mut changes = vec![];
    for (name, source) in files {
        let target = dir.join(&name);
        for parent in target
            .ancestors()
            .skip(1)
            .filter(|p| !p.as_os_str().is_empty())
        {
            if let Some(m) = metadata(parent)? {
                ensure!(m.is_dir(), "expected a directory: {}", parent.display());
            }
        }
        if let Some(meta) = metadata(&target)? {
            ensure!(
                repair && meta.is_file(),
                "already exists: {}",
                target.display()
            );
            ensure!(meta.len() <= 2 * 1024 * 1024, "too large to format: {name}");
            let current = fs::read_to_string(&target)?;
            ensure!(!current.contains('\0'), "binary file: {name}");
            let mut clean = current.trim_start_matches('\u{feff}').to_string();
            if !clean.is_empty() && !clean.ends_with('\n') {
                clean.push_str(if clean.contains("\r\n") { "\r\n" } else { "\n" });
            }
            if current != clean {
                changes.push((target, clean, true));
            }
        } else {
            changes.push((target, source, false));
        }
    }
    let mut report = Vec::new();
    for (target, source, replace) in changes {
        if !plan {
            write(&target, source.as_bytes(), replace)
                .with_context(|| target.display().to_string())?;
        }
        report.push(format!(
            "{}{} {}",
            if plan { "would " } else { "" },
            if replace { "format" } else { "create" },
            target.display()
        ));
    }
    Ok(Report::ok(if report.is_empty() {
        "no changes".into()
    } else {
        report.join("\n")
    }))
}

pub fn init(profile: Profile, dir: &Path, plan: bool) -> Result<Report> {
    install(profile.files(), dir, plan, false)
}

pub fn fix(profile: Option<Profile>, plan: bool) -> Result<Report> {
    let profile = if let Some(profile) = profile {
        profile
    } else {
        let recipe = Path::new("ye.build.json");
        ensure!(
            metadata(recipe)?.is_some_and(|m| m.is_file() && m.len() < 65536),
            "specify a starter profile to repair"
        );
        let text = fs::read_to_string(recipe)?;
        let parsed: Vec<Vec<String>> = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
        Profile::value_variants()
            .iter()
            .copied()
            .find(|profile| {
                serde_json::from_str::<Vec<Vec<String>>>(&profile.files()["ye.build.json"])
                    .is_ok_and(|p| p == parsed)
            })
            .context("custom build recipe · specify a starter profile to repair")?
    };
    install(profile.files(), Path::new("."), plan, true)
}

fn kit_path(name: &str) -> Result<PathBuf> {
    ensure!(
        (1..=48).contains(&name.len())
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
        "use lowercase kit names beginning with a letter, optionally with numbers and hyphens"
    );
    local_path(Path::new(name))?;
    ensure!(builtin(name).is_none(), "reserved kit name: {name}");
    Ok(storage::base_dir()?.join("kits").join(format!("{name}.ye")))
}

fn saved_paths(extension: &str) -> Result<Vec<PathBuf>> {
    let dir = storage::base_dir()?.join("kits");
    storage::check_folder(&dir)?;
    let mut paths = Vec::new();
    if dir.is_dir() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == extension)
                && let Some(name) = path.file_stem().and_then(|v| v.to_str())
                && let Ok(target) = kit_path(name)
                && target.with_extension(extension) == path
                && metadata(&path)?.is_some_and(|m| m.is_file())
            {
                paths.push(target);
            }
        }
    }
    Ok(paths)
}

pub(crate) fn migrate_kits() -> Result<()> {
    for path in saved_paths("json")? {
        private::migrate(&path, private::KIT, validate)?;
    }
    Ok(())
}

pub(crate) fn purge_kits() -> Result<usize> {
    migrate_kits()?;
    let dir = storage::base_dir()?.join("kits");
    if !dir.try_exists()? {
        return Ok(0);
    }
    let _lock = private::lock(&dir)?;
    let mut removed = 0;
    for path in saved_paths("ye")? {
        removed += usize::from(private::delete(&path)?);
    }
    Ok(removed)
}

pub fn remember(name: &str, paths: &[PathBuf], forget: bool, no_store: bool) -> Result<Report> {
    ensure!(!no_store, "remember requires storage");
    let path = kit_path(name)?;
    private::migrate(&path, private::KIT, validate)?;
    let _lock = private::lock(path.parent().context("missing kit directory")?)?;
    if forget {
        ensure!(private::delete(&path)?, "unknown kit: {name}");
        return Ok(Report::ok(format!("forgot {name}")));
    }
    ensure!((1..=64).contains(&paths.len()), "expected 1–64 files");
    ensure!(metadata(&path)?.is_none(), "kit already exists: {name}");
    let root = std::env::current_dir()?.canonicalize()?;
    let mut files = Files::new();
    let mut size = 0;
    for p in paths {
        let target = local_path(p)?;
        ensure!(brief::allowed(p), "unsupported or sensitive path: {target}");
        let data = brief::read(&root, p).with_context(|| {
            format!("refusing unreadable, linked, large or sensitive source: {target}")
        })?;
        size += data.len();
        ensure!(size <= 1024 * 1024, "kit exceeds 1 MiB");
        ensure!(files.insert(target, data).is_none(), "duplicate source");
    }
    validate(&files)?;
    private::save(&path, &files, private::KIT, false)?;
    Ok(Report::ok(format!(
        "saved {} files · ye kit {name} --into .",
        files.len()
    )))
}

pub fn kit(name: Option<&str>, into: Option<&Path>, no_store: bool) -> Result<Report> {
    let Some(name) = name else {
        let mut lines: Vec<_> = BUILTINS
            .iter()
            .map(|b| format!("{} · {}", b.0, b.1))
            .collect();
        if !no_store {
            migrate_kits()?;
            let mut paths = saved_paths("ye")?;
            paths.sort();
            for path in paths {
                let name = path
                    .file_stem()
                    .context("missing kit name")?
                    .to_string_lossy();
                lines.push(format!("{name} · saved"));
            }
        }
        return Ok(Report::ok(lines.join("\n")));
    };
    let files = if let Some(files) = builtin(name) {
        files
    } else {
        ensure!(!no_store, "saved kits require storage");
        let path = kit_path(name)?;
        private::migrate(&path, private::KIT, validate)?;
        private::load(&path, private::KIT)?
            .with_context(|| format!("unknown or invalid kit: {name}"))?
    };
    match into {
        Some(dir) => install(files, dir, false, false),
        None => {
            validate(&files)?;
            Ok(Report::ok(
                files
                    .into_iter()
                    .map(|(p, data)| format!("{p} · {} bytes", data.len()))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ))
        }
    }
}
