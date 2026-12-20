use rayon::prelude::*;
use std::{
    env,
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows_sys::Win32::{
    Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES},
    System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW},
};

fn directory(get: unsafe extern "system" fn(*mut u16, u32) -> u32) -> Option<PathBuf> {
    let mut buf = [0u16; 260];
    let len = unsafe { get(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (1..buf.len())
        .contains(&len)
        .then(|| OsString::from_wide(&buf[..len]).into())
}

fn local(path: &Path, drive: u8) -> bool {
    let bytes = path.as_os_str().as_encoded_bytes();
    (3..240).contains(&bytes.len())
        && path.is_absolute()
        && bytes[0].eq_ignore_ascii_case(&drive)
        && bytes[1] == b':'
        && !bytes[2..]
            .iter()
            .any(|c| matches!(c, b':' | b'*' | b'?' | b'"'))
        && !bytes
            .split(|c| *c == b'/' || *c == b'\\')
            .any(|part| part.ends_with(b".") || part.ends_with(b" "))
}

fn first(paths: &[PathBuf], test: impl Fn(&PathBuf) -> bool + Send + Sync) -> Option<usize> {
    static WORKERS: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    if !(9..=256).contains(&paths.len()) {
        return None;
    }
    let windows = directory(GetWindowsDirectoryW)?;
    let drive = *windows.as_os_str().as_encoded_bytes().first()?;
    if !drive.is_ascii_alphabetic() || !paths.iter().all(|p| local(p, drive)) {
        return None;
    }
    let pool = WORKERS
        .get_or_init(|| {
            let n = std::thread::available_parallelism().ok()?.get().min(4);
            if n < 2 {
                return None;
            }
            rayon::ThreadPoolBuilder::new().num_threads(n).build().ok()
        })
        .as_ref()?;
    pool.install(|| paths.par_iter().position_first(test))
}

pub(super) fn filtered(
    raw: &OsStr,
    possible: impl Fn(&PathBuf) -> bool + Send + Sync,
) -> Option<OsString> {
    let paths = env::split_paths(raw).collect::<Vec<_>>();
    let index = first(&paths, possible)?;
    env::join_paths(&paths[index..]).ok()
}

pub(crate) fn launcher(name: &OsStr) -> Option<PathBuf> {
    let exe = match name.to_str()? {
        "uv" => "uv.exe",
        "py" => "py.exe",
        _ => return None,
    };
    let mut paths = vec![
        env::current_exe().ok()?.parent()?.to_owned(),
        directory(GetSystemDirectoryW)?,
        directory(GetWindowsDirectoryW)?,
    ];
    paths.extend(env::split_paths(&env::var_os("PATH")?).filter(|p| !p.as_os_str().is_empty()));
    let i = first(&paths, |dir| {
        let path = dir.join(exe);
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe { GetFileAttributesW(wide.as_ptr()) != INVALID_FILE_ATTRIBUTES }
    })?;
    Some(paths[i].join(exe))
}

#[test]
fn mixed_or_ambiguous_search_paths_use_the_standard_launcher() {
    for path in [
        "",
        r"tools",
        r"C:tools",
        r"C:\x\..\bin",
        r"C:\x.\tools",
        r"C:\x \tools",
        r"\\server\share\bin",
        r"\\?\C:\bin",
        r"D:\tools",
        r"C:\bad*",
    ] {
        assert!(!local(Path::new(path), b'C'), "{path}");
    }
    assert!(local(Path::new(r"c:\Program Files\工具"), b'C'));
    assert!(first(&[PathBuf::from(r"C:\bin")], |_| true).is_none());
    assert!(launcher(OsStr::new("custom")).is_none());
}

#[test]
fn fresh_search_keeps_the_earliest_match_and_rechecks_shadowing() {
    let windows = directory(GetWindowsDirectoryW).unwrap();
    let dirs = (0..32)
        .map(|i| windows.join(i.to_string()))
        .collect::<Vec<_>>();
    let mut matches = [false; 32];
    for (index, present, expected) in [
        (28, true, 28),
        (10, true, 10),
        (4, true, 4),
        (4, false, 10),
        (10, false, 28),
    ] {
        matches[index] = present;
        let found = first(&dirs, |path| {
            let i = path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .parse::<usize>()
                .unwrap();
            matches[i]
        });
        if std::thread::available_parallelism().is_ok_and(|n| n.get() > 1) {
            assert_eq!(found, Some(expected));
        } else {
            assert_eq!(found, None);
        }
    }
}
