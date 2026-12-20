use super::{Cli, Report};
use anyhow::Result;
use std::{fs::File, io::Read, path::PathBuf};

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Stamp {
    pub(crate) path: PathBuf,
    identity: (u64, u128),
    changed: i128,
    size: u64,
    modified: std::time::SystemTime,
}

impl Stamp {
    pub(crate) fn current() -> Option<Self> {
        let path = crate::route::executable("uv").ok()?;
        Self::read(path)
    }

    pub(crate) fn read(path: PathBuf) -> Option<Self> {
        let mut file = File::open(&path).ok()?;
        let info = file.metadata().ok()?;
        if !info.is_file() {
            return None;
        }
        let mut magic = [0; 4];
        file.read_exact(&mut magic).ok()?;
        let (identity, changed) = identity(&file, magic)?;
        Some(Self {
            path,
            identity,
            changed,
            size: info.len(),
            modified: info.modified().ok()?,
        })
    }
}

#[cfg(windows)]
fn identity(file: &File, magic: [u8; 4]) -> Option<((u64, u128), i128)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;
    if &magic[..2] != b"MZ" {
        return None;
    }
    let mut id = FILE_ID_INFO::default();
    let mut info = FILE_BASIC_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            std::ptr::from_mut(&mut id).cast(),
            std::mem::size_of_val(&id) as u32,
        ) != 0
            && GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileBasicInfo,
                std::ptr::from_mut(&mut info).cast(),
                std::mem::size_of_val(&info) as u32,
            ) != 0
    };
    let index = u128::from_le_bytes(id.FileId.Identifier);
    (ok && index != 0 && info.ChangeTime != 0)
        .then_some(((id.VolumeSerialNumber, index), i128::from(info.ChangeTime)))
}

#[cfg(unix)]
fn identity(file: &File, magic: [u8; 4]) -> Option<((u64, u128), i128)> {
    use std::os::unix::fs::MetadataExt;
    let info = file.metadata().ok()?;
    let changed = i128::from(info.ctime()) * 1_000_000_000 + i128::from(info.ctime_nsec());
    (magic == *b"\x7fELF" && info.ino() != 0)
        .then_some(((info.dev(), u128::from(info.ino())), changed))
}

#[derive(Default)]
pub(super) struct Cache(Option<(Stamp, String)>);

impl Cache {
    pub(super) fn query(&mut self, cli: &Cli) -> Result<Report> {
        let Some(stamp) = Stamp::current() else {
            self.0 = None;
            return crate::execute(cli);
        };
        if let Some((saved, text)) = &self.0
            && *saved == stamp
        {
            return Ok(Report::ok(text));
        }
        self.0 = None;
        let result = crate::ops::forward(stamp.path.as_os_str(), &["--version".into()], "uv", cli)?;
        if result.code == 0
            && !result.truncated
            && result.text.starts_with("uv ")
            && !result.text.contains(['\n', '\r'])
            && Stamp::current().as_ref() == Some(&stamp)
        {
            self.0 = Some((stamp, result.text.clone()));
        }
        Ok(result)
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
#[test]
fn same_size_replacement_cannot_reuse_a_version() {
    use std::fs::{self, FileTimes};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("version");
    let replacement = dir.path().join("new");
    let magic = if cfg!(windows) { b"MZ12" } else { b"\x7fELF" };
    fs::write(&path, magic).unwrap();
    let first = Stamp::read(path.clone()).unwrap();
    assert_eq!(Stamp::read(path.clone()).unwrap(), first);
    fs::write(&replacement, magic).unwrap();
    File::options()
        .write(true)
        .open(&replacement)
        .unwrap()
        .set_times(FileTimes::new().set_modified(first.modified))
        .unwrap();
    fs::remove_file(&path).unwrap();
    fs::rename(replacement, &path).unwrap();
    let second = Stamp::read(path).unwrap();
    assert_eq!((first.size, first.modified), (second.size, second.modified));
    assert_ne!(first.identity, second.identity);
}
