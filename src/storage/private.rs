use super::{check_folder, create, protection, regular};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
};

const MAGIC: &[u8] = b"YE-DATA\x01";
pub(crate) const NOTES: u64 = 64 * 1024 * 1024;
pub(crate) const KIT: u64 = 8 * 1024 * 1024;
type Records = BTreeMap<String, String>;

fn present(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(m) => {
            ensure!(regular(&m) && m.is_file(), "unsafe private record");
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn lock(dir: &Path) -> Result<fs::File> {
    check_folder(dir)?;
    create(dir)?;
    let path = dir.join(".private.lock");
    present(&path)?;
    let file = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

fn bytes(path: &Path, cap: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(path)?.take(cap + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= cap, "oversized private record");
    Ok(data)
}

fn decode(path: &Path, data: &[u8]) -> Result<Records> {
    let sealed = data.strip_prefix(MAGIC).context("invalid private record")?;
    let (len, payload) = sealed
        .split_at_checked(4)
        .context("incomplete private record")?;
    ensure!(
        u32::from_le_bytes(len.try_into()?) as usize == payload.len(),
        "invalid private record size"
    );
    Ok(serde_json::from_slice(&protection::private(
        path, payload, false,
    )?)?)
}

pub(crate) fn load(path: &Path, cap: u64) -> Result<Option<Records>> {
    check_folder(path.parent().context("missing data directory")?)?;
    if !present(path)? {
        return Ok(None);
    }
    Ok(Some(decode(path, &bytes(path, cap)?)?))
}

pub(crate) fn save(path: &Path, values: &Records, cap: u64, replace: bool) -> Result<()> {
    let dir = path.parent().context("missing data directory")?;
    check_folder(dir)?;
    ensure!(!present(path)? || replace, "private record already exists");
    let payload = protection::private(path, &serde_json::to_vec(values)?, true)?;
    ensure!(
        (MAGIC.len() + 4 + payload.len()) as u64 <= cap,
        "oversized private record"
    );
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(MAGIC)?;
    tmp.write_all(&u32::try_from(payload.len())?.to_le_bytes())?;
    tmp.write_all(&payload)?;
    tmp.as_file().sync_all()?;
    if replace {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    Ok(())
}

pub(crate) fn migrate(
    path: &Path,
    cap: u64,
    validate: impl FnOnce(&Records) -> Result<()>,
) -> Result<()> {
    let old = path.with_extension("json");
    if !present(&old)? {
        return Ok(());
    }
    let _lock = lock(path.parent().context("missing data directory")?)?;
    if !present(&old)? {
        return Ok(());
    }
    let original = bytes(&old, cap)?;
    let values: Records = serde_json::from_slice(&original)?;
    validate(&values)?;
    if !present(path)? {
        save(path, &values, cap, false)?;
    }
    ensure!(
        load(path, cap)?.as_ref() == Some(&values)
            && present(&old)?
            && bytes(&old, cap)? == original,
        "private data changed during migration"
    );
    fs::remove_file(old)?;
    Ok(())
}

pub(crate) fn delete(path: &Path) -> Result<bool> {
    check_folder(path.parent().context("missing data directory")?)?;
    if !present(path)? {
        return Ok(false);
    }
    fs::remove_file(path)?;
    Ok(true)
}
