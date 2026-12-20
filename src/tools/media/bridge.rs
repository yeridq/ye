use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};
use std::{
    ffi::{CString, OsString, c_char},
    path::Path,
};

type Export =
    unsafe extern "C" fn(*const c_char, *const c_char, i64, i64, i32, *const c_char) -> i32;

fn micros(text: &str) -> Option<i64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if (whole.is_empty() && fraction.is_empty())
        || fraction.len() > 6
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || !whole.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let secs: u32 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let us: u32 = if fraction.is_empty() {
        0
    } else {
        fraction.parse().ok()?
    };
    Some(i64::from(secs) * 1_000_000 + i64::from(us) * 10i64.pow(6 - fraction.len() as u32))
}

fn local(path: &Path) -> Option<CString> {
    let absolute = std::path::absolute(path).ok()?;
    CString::new(absolute.to_str()?).ok()
}

pub(super) fn try_export(args: &[OsString], input: usize) -> Option<()> {
    let source = Path::new(&args[input + 1]);
    let target = Path::new(args.last()?);
    let ext = target.extension()?.to_str()?.to_ascii_lowercase();
    let jpeg = matches!(ext.as_str(), "jpg" | "jpeg");
    if !jpeg && ext != "mp4"
        || target.to_str()?.contains('%')
        || target.as_os_str().as_encoded_bytes().starts_with(b"-")
    {
        return None;
    }
    let mut start = None;
    let mut duration = None;
    let mut preset = None;
    let mut quality = None;
    let mut one_frame = false;
    let mut video_only = false;
    let mut quiet = false;
    let mut overwrite = None;
    let mut codec = None;
    let mut i = 0;
    while i + 1 < args.len() {
        let key = args[i].to_str()?;
        let value = args[i + 1].to_str()?;
        match key {
            "-i" if input == i => (),
            "-ss" if start.is_none() && (i < input) == jpeg => start = Some(micros(value)?),
            "-t" if !jpeg && duration.is_none() => duration = Some(micros(value)?),
            "-loglevel" | "-v" if matches!(value, "error" | "quiet") => quiet = true,
            "-frames:v" | "-vframes" if jpeg && value == "1" && !one_frame => one_frame = true,
            "-q:v" if jpeg && quality.is_none() => quality = Some(value.parse::<u8>().ok()?),
            "-crf" if !jpeg && quality.is_none() => quality = Some(value.parse::<u8>().ok()?),
            "-preset"
                if !jpeg
                    && preset.is_none()
                    && matches!(
                        value,
                        "ultrafast"
                            | "superfast"
                            | "veryfast"
                            | "faster"
                            | "fast"
                            | "medium"
                            | "slow"
                            | "slower"
                            | "veryslow"
                    ) =>
            {
                preset = Some(CString::new(value).ok()?);
            }
            "-c:v" if codec.is_none() => codec = Some(value),
            "-y" | "-n" if overwrite.is_none() => {
                overwrite = Some(key == "-y");
                i += 1;
                continue;
            }
            "-an" => {
                video_only = true;
                i += 1;
                continue;
            }
            "-nostdin" | "-nostats" | "-hide_banner" => {
                i += 1;
                continue;
            }
            _ => return None,
        }
        i += 2;
    }
    if !quiet || i + 1 != args.len() {
        return None;
    }
    let quality = quality?;
    if jpeg {
        if !one_frame || !matches!(codec, None | Some("mjpeg")) || !(2..=31).contains(&quality) {
            return None;
        }
    } else if !video_only
        || codec != Some("libx264")
        || preset.is_none()
        || quality > 51
        || !matches!(duration, Some(1..=1_000_000))
    {
        return None;
    }
    if target.try_exists().ok()? {
        if overwrite != Some(true)
            || !target.is_file()
            || target.is_symlink()
            || file_id::get_file_id(source).ok()? == file_id::get_file_id(target).ok()?
        {
            return None;
        }
    } else if target.is_symlink() {
        return None;
    }
    let dll = std::env::current_exe()
        .ok()?
        .parent()?
        .join("ye-media-9")
        .join("ye_media.dll");
    if !dll.is_file() {
        return None;
    }
    let library = unsafe {
        Library::load_with_flags(
            dll,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }
    .ok()?;
    let export = unsafe { library.get::<Export>(b"ye_media_v1\0") }.ok()?;
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = tempfile::Builder::new()
        .suffix(if jpeg { ".jpg" } else { ".mp4" })
        .tempfile_in(parent)
        .ok()?
        .into_temp_path();
    let src = local(source)?;
    let dst = local(&temp)?;
    let code = unsafe {
        export(
            src.as_ptr(),
            dst.as_ptr(),
            start.unwrap_or(0),
            duration.unwrap_or(0),
            i32::from(quality),
            preset.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
        )
    };
    if code != 0 || temp.metadata().ok()?.len() == 0 {
        return None;
    }
    if overwrite == Some(true) {
        temp.persist(target).ok()?
    } else {
        temp.persist_noclobber(target).ok()?
    }
    Some(())
}
