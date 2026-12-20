use crate::Report;
use anyhow::Result;
use clap::Args;
use std::path::PathBuf;

#[cfg(any(windows, test))]
fn same_capture(path: &std::path::Path, image: &tempfile::NamedTempFile) -> Result<bool> {
    use std::{fs, io::Read};
    let meta = fs::symlink_metadata(path)?;
    let size = image.as_file().metadata()?.len();
    if !meta.is_file() || meta.len() != size {
        return Ok(false);
    }
    let old = fs::File::open(path)?.take(size.saturating_add(1));
    Ok(super::files::digest(old, false)? == super::files::digest(image.reopen()?, false)?)
}

#[derive(Args)]
pub struct Screenshot {
    file: PathBuf,
    #[arg(
        long,
        value_delimiter = ',',
        allow_hyphen_values = true,
        value_name = "X,Y,WIDTH,HEIGHT"
    )]
    region: Option<Vec<i32>>,
    #[arg(
        long,
        conflicts_with = "region",
        value_name = "HWND",
        help = "Capture a window's client area by decimal handle without activating it"
    )]
    window: Option<usize>,
    #[arg(long)]
    force: bool,
}
impl Screenshot {
    #[cfg(not(windows))]
    pub fn run(&self, _cli: &crate::Cli) -> Result<Report> {
        anyhow::bail!("desktop capture requires Windows")
    }

    #[cfg(windows)]
    pub fn run(&self, cli: &crate::Cli) -> Result<Report> {
        use anyhow::{Context, ensure};
        use std::ptr::null_mut;
        use windows_sys::Win32::{
            Foundation::{HWND, RECT},
            Graphics::Gdi::*,
            Storage::Xps::{PW_CLIENTONLY, PrintWindow},
            UI::{HiDpi::*, WindowsAndMessaging::*},
        };
        ensure!(
            self.file
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("png")),
            "expected PNG output"
        );
        ensure!(
            self.force || !self.file.try_exists()?,
            "output already exists, use --force"
        );
        let (w, h, mut pixels) = unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let window = self.window.unwrap_or(0) as HWND;
            let screen = if self.window.is_some() {
                let mut rect = RECT::default();
                ensure!(
                    !window.is_null()
                        && window != GetDesktopWindow()
                        && window != GetShellWindow()
                        && window != HWND_BROADCAST
                        && IsWindow(window) != 0
                        && GetClientRect(window, &mut rect) != 0,
                    "invalid window handle"
                );
                [0, 0, rect.right, rect.bottom]
            } else {
                [
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                    GetSystemMetrics(SM_CXVIRTUALSCREEN),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN),
                ]
            };
            let &[x, y, w, h] = self.region.as_deref().unwrap_or(&screen) else {
                anyhow::bail!("expected --region X,Y,WIDTH,HEIGHT")
            };
            ensure!(
                w > 0
                    && h > 0
                    && x >= screen[0]
                    && y >= screen[1]
                    && x as i64 + w as i64 <= (screen[0] + screen[2]) as i64
                    && y as i64 + h as i64 <= (screen[1] + screen[3]) as i64,
                "region outside desktop"
            );
            let length = (w as usize)
                .checked_mul(h as usize)
                .and_then(|n| n.checked_mul(4))
                .context("capture dimensions overflow")?;
            ensure!(
                self.window.is_none() || length <= 512 * 1024 * 1024,
                "window too large"
            );
            let mut pixels = vec![0u8; length];
            let dc = GetDC(window);
            ensure!(!dc.is_null(), "cannot open display");
            let mem = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, w, h);
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            info.bmiHeader.biHeight = -h;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let ok = if !mem.is_null() && !bitmap.is_null() {
                let old = SelectObject(mem, bitmap);
                let copied = if window.is_null() {
                    BitBlt(mem, 0, 0, w, h, dc, x, y, SRCCOPY | CAPTUREBLT) != 0
                } else {
                    let first = SetPixel(mem, 0, 0, 0x0057aa31);
                    let last = if w == 1 && h == 1 {
                        first
                    } else {
                        SetPixel(mem, w - 1, h - 1, 0x00d90153)
                    };
                    SendMessageTimeoutW(
                        window,
                        WM_NULL,
                        0,
                        0,
                        SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                        2000,
                        null_mut(),
                    ) != 0
                        && PrintWindow(window, mem, PW_CLIENTONLY) != 0
                        && (GetPixel(mem, 0, 0) != first || GetPixel(mem, w - 1, h - 1) != last)
                };
                SelectObject(mem, old);
                !old.is_null()
                    && copied
                    && GetDIBits(
                        mem,
                        bitmap,
                        0,
                        h as u32,
                        pixels.as_mut_ptr().cast(),
                        &mut info,
                        DIB_RGB_COLORS,
                    ) == h
            } else {
                false
            };
            DeleteObject(bitmap);
            DeleteDC(mem);
            ReleaseDC(window, dc);
            ensure!(
                ok,
                "capture failed, the target may not support offscreen drawing"
            );
            (w as u32, h as u32, pixels)
        };
        for p in pixels.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            p[3] = 255;
        }
        let dir = self
            .file
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        let image = image::RgbaImage::from_raw(w, h, pixels).context("invalid pixel buffer")?;
        image.write_to(&mut tmp, image::ImageFormat::Png)?;
        let unchanged = self.force
            && crate::optimized::codex_display(cli, "codex")
            && same_capture(&self.file, &tmp).unwrap_or(false);
        if self.force {
            tmp.persist(&self.file)?;
        } else {
            tmp.persist_noclobber(&self.file)?;
        }
        let note = if unchanged { " · unchanged PNG" } else { "" };
        Ok(Report::ok(format!(
            "{w}x{h} · {}{note}",
            self.file.display()
        )))
    }
}

#[cfg(test)]
#[test]
fn unchanged_capture_requires_matching_file_bytes() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("capture.png");
    let mut tmp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    tmp.write_all(b"same").unwrap();
    assert!(!same_capture(&path, &tmp).unwrap_or(false));
    for data in ["other", "diff", "same"] {
        std::fs::write(&path, data).unwrap();
        assert_eq!(same_capture(&path, &tmp).unwrap(), data == "same");
    }
}
