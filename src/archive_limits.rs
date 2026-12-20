use anyhow::{Result, ensure};
use std::io::{self, Read, Seek, Write};

pub const ENTRIES: usize = 10_000;
pub const DISK: u64 = 512 * 1024 * 1024;
pub const MEMORY: u64 = 64 * 1024 * 1024;
pub const NAMES: usize = 16 * 1024 * 1024;

pub fn zip<R: Read + Seek>(reader: R) -> Result<zip::ZipArchive<R>> {
    let mut archive = zip::ZipArchive::new(reader)?;
    ensure!(
        archive.len() <= ENTRIES,
        "archive exceeds {ENTRIES} entries"
    );
    let mut left = NAMES;
    for name in archive.file_names() {
        let n = name?.len() + 1;
        ensure!(n <= left, "archive names exceed 16 MiB");
        left -= n;
    }
    archive.validate_header_consistency()?;
    Ok(archive)
}

pub fn charge(left: &mut u64, size: u64) -> Result<()> {
    ensure!(size <= *left, "expanded archive exceeds byte limit");
    *left -= size;
    Ok(())
}

pub fn copy(reader: &mut dyn Read, out: &mut impl Write, size: u64) -> Result<()> {
    ensure!(
        io::copy(&mut reader.take(size), out)? == size,
        "short archive entry"
    );
    ensure!(
        reader.read(&mut [0])? == 0,
        "archive entry exceeds declared size"
    );
    Ok(())
}

pub fn append(mut reader: impl Read, out: &mut Vec<u8>, limit: u64) -> Result<()> {
    let left = limit.saturating_sub(out.len() as u64);
    io::copy(&mut reader.by_ref().take(left), out)?;
    ensure!(
        reader.read(&mut [0])? == 0,
        "expanded output exceeds byte limit"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_apply_to_total_and_actual_bytes() {
        let mut left = 5;
        charge(&mut left, 4).unwrap();
        assert!(charge(&mut left, 2).is_err());
        charge(&mut left, 1).unwrap();
        let mut out = vec![];
        assert!(copy(&mut &b"abc"[..], &mut out, 2).is_err());
        assert_eq!(out, b"ab");
        assert!(copy(&mut &b""[..], &mut out, 1).is_err());
        append(&b"cd"[..], &mut out, 4).unwrap();
        assert!(append(&b"x"[..], &mut out, 4).is_err());
        assert_eq!(out, b"abcd");
    }
}
