use super::{Params, Rows, Value, commands};
use anyhow::{Context, Result, ensure};
use std::path::Path;

fn paths<'a>(p: &'a Params, rows: &'a Rows) -> Result<Vec<&'a str>> {
    if rows.is_empty() {
        return Ok(vec![p.require("path")?]);
    }
    ensure!(
        !p.has("path") && p.args.is_empty(),
        "specify the path only once"
    );
    rows.iter()
        .map(|row| {
            row.as_str()
                .or_else(|| row["FullName"].as_str())
                .context("expected a path or an item with FullName")
        })
        .collect()
}

pub(super) fn rename(p: &Params, rows: Rows) -> Result<Rows> {
    let paths = paths(p, &rows)?;
    let offset = usize::from(!p.has("path") && rows.is_empty());
    let name = p.at("newname", offset).context("expected -NewName NAME")?;
    ensure!(
        paths.len() == 1 && p.args.len() == offset + usize::from(!p.has("newname")),
        "Rename-Item expects one path and one new name"
    );
    ensure!(
        !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', ':', '*', '?', '\0']),
        "-NewName must be a single file or directory name"
    );
    let source = Path::new(paths[0]);
    ensure!(
        source.file_name().is_some() && !paths[0].contains('\0'),
        "expected a file or directory name"
    );
    let target = source.with_file_name(name);
    if p.has("whatif") {
        source.symlink_metadata()?;
        return Ok(vec![
            format!("Would rename {} to {}", source.display(), target.display()).into(),
        ]);
    }
    rename_new(source, &target)
        .with_context(|| format!("cannot rename {} to {}", source.display(), target.display()))?;
    if p.has("passthru") {
        Ok(vec![commands::record(&target)?])
    } else {
        Ok(Vec::new())
    }
}

#[cfg(windows)]
fn rename_new(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let (from, to) = (wide(source), wide(target));
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn rename_new(source: &Path, target: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(
        CWD,
        source,
        CWD,
        target,
        RenameFlags::NOREPLACE,
    )?)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn rename_new(source: &Path, target: &Path) -> std::io::Result<()> {
    match target.symlink_metadata() {
        Ok(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::rename(source, target),
        Err(e) => Err(e),
    }
}

fn pattern(s: &str) -> Result<globset::GlobMatcher> {
    Ok(globset::GlobBuilder::new(s)
        .case_insensitive(true)
        .build()?
        .compile_matcher())
}

fn file_properties(path: &Path, fields: &[(&str, globset::GlobMatcher)]) -> Result<Value> {
    let meta = path.symlink_metadata()?;
    let mut item = commands::file_record(path, &meta)?;
    let object = item.as_object_mut().context("expected a file record")?;
    let base = if meta.is_dir() {
        path.file_name()
    } else {
        path.file_stem()
    };
    object.insert(
        "BaseName".into(),
        base.unwrap_or_default().to_string_lossy().into(),
    );
    object.insert("IsReadOnly".into(), meta.permissions().readonly().into());
    if !meta.is_dir()
        && let Some(parent) = std::path::absolute(path)?.parent()
    {
        object.insert("DirectoryName".into(), parent.to_string_lossy().into());
    }
    for (key, time) in [
        ("CreationTime", meta.created()),
        ("LastAccessTime", meta.accessed()),
    ] {
        if let Ok(time) = time {
            let local: sad_chrono::DateTime<sad_chrono::Local> = time.into();
            object.insert(key.into(), local.to_rfc3339().into());
        }
    }
    if !fields.is_empty() {
        for (name, filter) in fields {
            ensure!(
                object.keys().any(|k| filter.is_match(k)),
                "property {name} not found"
            );
        }
        object.retain(|key, _| fields.iter().any(|(_, f)| f.is_match(key)));
    }
    Ok(item)
}

pub(super) fn properties(p: &Params, rows: Rows) -> Result<Rows> {
    let offset = usize::from(!p.has("path") && rows.is_empty());
    ensure!(
        p.args.len() <= offset + usize::from(!p.has("name")),
        "expected a path and optional property names"
    );
    let names: Vec<_> = p
        .at("name", offset)
        .into_iter()
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .collect();
    ensure!(!names.contains(&""), "expected a property name");
    let mut out = Rows::new();
    let mut fields = Vec::new();
    for path in paths(p, &rows)? {
        #[cfg(windows)]
        if let Some(values) = registry::read(path, &names, p.literal_path, p.silent())? {
            out.extend(values);
            continue;
        }
        if fields.is_empty() {
            for &name in &names {
                fields.push((name, pattern(name)?));
            }
        }
        let path = Path::new(path);
        if !p.literal_path
            && let Some(leaf) = path.file_name().and_then(|n| n.to_str())
            && leaf.contains(['*', '?'])
        {
            let filter = pattern(leaf)?;
            let parent = path
                .parent()
                .filter(|s| !s.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            for entry in crate::tools::files::entries(parent, false, p.has("force"))? {
                if entry.file_name().is_some_and(|s| filter.is_match(s)) {
                    out.push(file_properties(&entry, &fields)?);
                }
            }
        } else {
            out.push(file_properties(path, &fields)?);
        }
    }
    Ok(out)
}

#[cfg(windows)]
mod registry;
