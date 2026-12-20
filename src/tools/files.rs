use super::Output;
use crate::archive_limits as limits;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub fn entries(dir: &Path, recurse: bool, hidden: bool) -> Result<Vec<PathBuf>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| dir.display().to_string())? {
        let entry = entry?;
        if !hidden && entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if recurse && entry.file_type()?.is_dir() {
            entries.extend(self::entries(&path, true, hidden)?);
        }
        entries.push(path);
    }
    entries.sort_unstable();
    Ok(entries)
}

pub fn remove(path: &Path, recurse: bool, force: bool) -> Result<()> {
    let metadata = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if force && e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if metadata.is_dir() {
        ensure!(recurse, "{} is a directory", path.display());
        let resolved = path.canonicalize()?;
        ensure!(
            resolved.parent().is_some()
                && !std::env::current_dir()?
                    .canonicalize()?
                    .starts_with(&resolved),
            "refusing to remove root or the active directory"
        );
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub fn copy(from: &Path, to: &Path, recursive: bool) -> Result<()> {
    if from.is_dir() {
        ensure!(recursive, "directory copy needs -r");
        let root = from.canonicalize()?;
        let items = entries(from, true, true)?;
        fs::create_dir_all(to)?;
        ensure!(
            !to.canonicalize()?.starts_with(&root),
            "destination inside source"
        );
        for path in items {
            ensure!(
                !path.is_symlink(),
                "symlink in recursive copy: {}",
                path.display()
            );
            let dest = to.join(path.strip_prefix(from)?);
            if path.is_dir() {
                fs::create_dir_all(dest)?;
            } else {
                copy(&path, &dest, false)?;
            }
        }
    } else {
        ensure!(
            !to.exists() || from.canonicalize()? != to.canonicalize()?,
            "source equals destination"
        );
        fs::copy(from, to)?;
    }
    Ok(())
}

fn archive(args: &[String]) -> Result<Output> {
    let mut print = false;
    let mut list = false;
    let mut overwrite = false;
    let mut dir = PathBuf::from(".");
    let mut files = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-p" => print = true,
            "-l" | "-Z1" => list = true,
            "-o" => overwrite = true,
            "-q" => {}
            "-d" => dir = it.next().context("-d needs a directory")?.into(),
            _ if arg.starts_with('-') => bail!("unsupported unzip option {arg}"),
            _ => files.push(arg),
        }
    }
    let (archive, selected) = files.split_first().context("unzip ARCHIVE [NAME...]")?;
    let mut archive = limits::zip(File::open(archive)?)?;
    let mut out = Vec::new();
    let mut pending = Vec::new();
    let mut left = if print { limits::MEMORY } else { limits::DISK };
    for i in 0..archive.len() {
        let member = archive.by_index_raw(i)?;
        let name = member.name()?;
        if !selected.is_empty() && !selected.iter().any(|s| s.as_str() == name) {
            continue;
        }
        if list {
            writeln!(out, "{name}")?;
            continue;
        }
        limits::charge(&mut left, member.size())?;
        pending.push(i);
    }
    for i in pending {
        let mut member = archive.by_index(i)?;
        let size = member.size();
        if print {
            limits::copy(&mut member, &mut out, size)?;
            continue;
        }
        let name = member.enclosed_name().context("unsafe archive path")?;
        let mut target = dir.clone();
        for component in name.components() {
            ensure!(
                matches!(component, std::path::Component::Normal(_))
                    && !component.as_os_str().to_string_lossy().contains(':'),
                "unsafe archive entry"
            );
            target.push(component);
            ensure!(!target.is_symlink(), "symlink at {}", target.display());
        }
        ensure!(!member.is_symlink(), "archive symlinks are unsupported");
        if member.is_dir() {
            fs::create_dir_all(target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file =
                tempfile::NamedTempFile::new_in(target.parent().context("invalid archive path")?)?;
            limits::copy(&mut member, file.as_file_mut(), size)?;
            if overwrite {
                file.persist(target)?;
            } else {
                file.persist_noclobber(target)?;
            }
        }
    }
    Ok(Output::bytes(out))
}

type FileIds = HashSet<(u64, u64)>;

#[cfg(windows)]
fn allocated(path: &Path, _: &fs::Metadata, seen: &mut FileIds) -> io::Result<Option<u64>> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = FILE_STANDARD_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if info.NumberOfLinks > 1 && !info.Directory {
        let mut id = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut id) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let index = ((id.nFileIndexHigh as u64) << 32) | id.nFileIndexLow as u64;
        if !seen.insert((u64::from(id.dwVolumeSerialNumber), index)) {
            return Ok(None);
        }
    }
    Ok(Some(
        (info.AllocationSize.max(0) as u64).div_ceil(1024) * 1024,
    ))
}

#[cfg(unix)]
fn allocated(_: &Path, meta: &fs::Metadata, seen: &mut FileIds) -> io::Result<Option<u64>> {
    use std::os::unix::fs::MetadataExt;
    if !meta.is_dir() && meta.nlink() > 1 && !seen.insert((meta.dev(), meta.ino())) {
        return Ok(None);
    }
    Ok(Some(meta.blocks() * 512))
}

#[cfg(not(any(windows, unix)))]
fn allocated(_: &Path, meta: &fs::Metadata, _: &mut FileIds) -> io::Result<Option<u64>> {
    Ok(Some(meta.len()))
}

fn disk_size(bytes: u64, human: bool) -> String {
    if !human {
        return bytes.div_ceil(1024).to_string();
    }
    let mut unit = 1_u64;
    let mut suffix = "";
    for scale in ["K", "M", "G", "T", "P", "E"] {
        if bytes / unit < 1024 {
            break;
        }
        unit *= 1024;
        suffix = scale;
    }
    if unit > 1 && bytes / unit < 10 {
        let tenths = (u128::from(bytes) * 10).div_ceil(u128::from(unit));
        if tenths < 100 {
            return format!("{}.{}{suffix}", tenths / 10, tenths % 10);
        }
    }
    format!("{}{suffix}", bytes.div_ceil(unit))
}

fn du(path: &Path, flags: &str, root: bool, seen: &mut FileIds, out: &mut Vec<u8>) -> Result<u64> {
    let metadata = path.symlink_metadata()?;
    let Some(mut size) = allocated(path, &metadata, seen)? else {
        return Ok(0);
    };
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            size = size
                .checked_add(du(&entry?.path(), flags, false, seen, out)?)
                .context("disk usage overflow")?;
        }
    }
    if root || !flags.contains('s') && (metadata.is_dir() || flags.contains('a')) {
        let n = disk_size(size, flags.contains('h'));
        let label = path.to_string_lossy();
        #[cfg(windows)]
        let label = label.replace('\\', "/");
        writeln!(out, "{n}\t{label}")?;
    }
    Ok(size)
}

pub fn run(name: &str, args: &[String]) -> Result<Output> {
    let translated;
    let args = if matches!(name, "mkdir" | "mv")
        && args
            .iter()
            .take_while(|s| s.as_str() != "--")
            .any(|s| s.starts_with('-') && s.len() > 2)
    {
        let mut items = vec![];
        let mut source = None;
        let mut destination = None;
        let mut force = false;
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.to_ascii_lowercase().as_str() {
                "--" => {
                    items.extend(it.cloned());
                    break;
                }
                "-path" | "-literalpath" => {
                    ensure!(source.is_none(), "duplicate path");
                    source = Some(it.next().context("missing path")?.clone());
                }
                "-destination" if name == "mv" => {
                    ensure!(destination.is_none(), "duplicate destination");
                    destination = Some(it.next().context("missing destination")?.clone());
                }
                "-itemtype" | "-type" if name == "mkdir" => ensure!(
                    it.next()
                        .is_some_and(|s| s.eq_ignore_ascii_case("directory")),
                    "mkdir only supports directories"
                ),
                "-force" | "-p" if name == "mkdir" => force = true,
                "-force" | "-f" if name == "mv" => force = true,
                _ if arg.starts_with('-') => bail!("unsupported {name} option {arg}"),
                _ => items.push(arg.clone()),
            }
        }
        if let Some(s) = source {
            items.insert(0, s)
        }
        if let Some(d) = destination {
            items.push(d)
        }
        ensure!(!items.is_empty(), "expected path");
        if name == "mv" {
            ensure!(items.len() == 2, "expected one source and destination");
            if !force {
                let dest = Path::new(&items[1]);
                let final_path = if dest.is_dir() {
                    dest.join(
                        Path::new(&items[0])
                            .file_name()
                            .context("missing source name")?,
                    )
                } else {
                    dest.to_owned()
                };
                ensure!(!final_path.try_exists()?, "destination exists");
            }
        }
        items.insert(0, "--".into());
        if force {
            items.insert(
                0,
                if name == "mkdir" {
                    "-p".into()
                } else {
                    "-f".into()
                },
            );
        }
        translated = items;
        &translated
    } else {
        args
    };
    if name == "unzip" {
        return archive(args);
    }
    let valid = match name {
        "ls" => "lAah1RtSr",
        "mkdir" => "p",
        "cp" => "rRf",
        "mv" => "f",
        "rm" => "frR",
        "du" => "ahs",
        "zcat" => "f",
        _ => "",
    };
    let mut flags = String::new();
    let mut paths = Vec::new();
    let mut literal = false;
    for arg in args {
        if !literal && arg == "--" {
            literal = true;
            continue;
        }
        if !literal && arg.starts_with('-') && arg != "-" {
            ensure!(
                arg[1..].chars().all(|c| valid.contains(c)),
                "unsupported {name} option {arg}"
            );
            flags.push_str(&arg[1..]);
        } else {
            paths.push(Path::new(arg));
        }
    }
    if paths.is_empty() {
        match name {
            "ls" | "du" => paths.push(Path::new(".")),
            "zcat" => paths.push(Path::new("-")),
            _ => bail!("{name} needs a path"),
        }
    }
    let mut out = Vec::new();
    if matches!(name, "cp" | "mv") {
        ensure!(paths.len() >= 2, "expected SOURCE DESTINATION");
        let dest = paths.pop().unwrap();
        ensure!(
            paths.len() == 1 || dest.is_dir(),
            "destination must be a directory"
        );
        for source in paths {
            let target = if dest.is_dir() {
                dest.join(source.file_name().context("missing file name")?)
            } else {
                dest.to_owned()
            };
            if name == "mv" {
                if source.is_dir() {
                    ensure!(
                        source.canonicalize()?.parent().is_some(),
                        "refusing to move a root"
                    );
                }
                fs::rename(source, target)?;
            } else {
                copy(source, &target, flags.contains(['r', 'R']))?;
            }
        }
        return Ok(Output::default());
    }
    let mut seen = FileIds::new();
    for path in paths {
        match name {
            "cd" => {
                std::env::set_current_dir(path)?;
            }
            "mkdir" if flags.contains('p') => fs::create_dir_all(path)?,
            "mkdir" => fs::create_dir(path)?,
            "rm" => remove(path, flags.contains(['r', 'R']), flags.contains('f'))?,
            "ls" => {
                let mut files = if path.is_dir() {
                    entries(path, flags.contains('R'), flags.contains(['a', 'A']))?
                } else {
                    path.metadata()?;
                    vec![path.to_owned()]
                };
                if flags.contains('S') {
                    files.sort_by_cached_key(|p| {
                        std::cmp::Reverse(p.metadata().map_or(0, |m| m.len()))
                    });
                }
                if flags.contains('t') {
                    files.sort_by_cached_key(|p| {
                        std::cmp::Reverse(p.metadata().and_then(|m| m.modified()).ok())
                    });
                }
                if flags.contains('r') {
                    files.reverse();
                }
                for p in files {
                    let label = p
                        .strip_prefix(path)
                        .ok()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or(&p);
                    if flags.contains('l') {
                        let m = p.symlink_metadata()?;
                        let size = if flags.contains('h') {
                            format!("{:.1}K", m.len() as f64 / 1024.)
                        } else {
                            m.len().to_string()
                        };
                        write!(out, "{} {size} ", if m.is_dir() { "dir" } else { "file" })?;
                    }
                    writeln!(out, "{}", label.display())?;
                }
            }
            "du" => {
                du(path, &flags, true, &mut seen, &mut out)?;
            }
            "stat" => {
                let m = path.symlink_metadata()?;
                let when: sad_chrono::DateTime<sad_chrono::Local> = m.modified()?.into();
                writeln!(
                    out,
                    "{} {} B {} {}",
                    if m.is_dir() { "dir" } else { "file" },
                    m.len(),
                    when.format("%F %T"),
                    path.display()
                )?;
            }
            "zcat" => {
                let input: Box<dyn Read> = if path == Path::new("-") {
                    super::reader()
                } else {
                    Box::new(File::open(path)?)
                };
                limits::append(
                    flate2::read::MultiGzDecoder::new(input),
                    &mut out,
                    limits::MEMORY,
                )?;
            }
            _ => bail!("unsupported file operation {name}"),
        }
    }
    Ok(Output::bytes(out))
}
