use super::Output;
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;

#[cfg(windows)]
mod bridge;

#[derive(Default)]
struct Edit {
    scale: Option<(i32, i32)>,
    seek: f64,
    duration: Option<f64>,
    overwrite: bool,
}

impl Edit {
    fn dimensions(&self, width: u32, height: u32) -> Result<(u32, u32)> {
        let Some((w, h)) = self.scale else {
            return Ok((width, height));
        };
        let scale = |v: i32, other: i32, src: u32, opposite: u32| -> Result<u32> {
            if v > 0 {
                return Ok(v as u32);
            }
            if v == 0 {
                return Ok(src);
            }
            ensure!(other > 0 && opposite > 0 && v >= -2, "unsupported scale");
            let n = (other as f64 * src as f64 / opposite as f64).round() as u32;
            Ok(if v == -2 { n & !1 } else { n })
        };
        let (w, h) = (scale(w, h, width, height)?, scale(h, w, height, width)?);
        ensure!(
            w > 0 && h > 0 && w as u64 * h as u64 <= 100_000_000,
            "invalid output size"
        );
        Ok((w, h))
    }
    fn image(&self, mut img: image::DynamicImage, dest: &Path) -> Result<()> {
        if self.scale.is_some() {
            let (w, h) = self.dimensions(img.width(), img.height())?;
            img = img.resize_exact(w, h, image::imageops::FilterType::Lanczos3);
        }
        if image::ImageFormat::from_path(dest)? == image::ImageFormat::Jpeg {
            img.to_rgb8().save(dest)?;
        } else {
            img.save(dest)?;
        }
        Ok(())
    }
}

fn seconds(text: &str) -> Result<f64> {
    let mut seconds = 0.;
    for part in text.split(':') {
        seconds = seconds * 60. + part.parse::<f64>()?;
    }
    ensure!(seconds >= 0. && seconds.is_finite(), "invalid time");
    Ok(seconds)
}

pub(super) fn external(args: &[std::ffi::OsString]) -> bool {
    args.iter().enumerate().any(|(i, raw)| {
        let arg = raw.to_string_lossy();
        let value = args.get(i + 1).and_then(|v| v.to_str()).unwrap_or("");
        match arg.as_ref() {
            "-vf" => {
                !value.starts_with("scale=")
                    || value.contains([',', ';'])
                    || value.matches('=').count() > 1
            }
            "-frames:v" | "-vframes" => value != "1",
            "-c" | "-codec" | "-crf" | "-preset" | "-filter_complex" | "-af" | "-map"
            | "-pix_fmt" | "-movflags" | "-an" | "-vn" | "-f" | "-to" | "-r" | "-threads"
            | "-nostdin" | "-nostats" | "-progress" | "-hwaccel" | "-shortest" | "-stream_loop"
            | "-tune" | "-stats" => true,
            _ => ["-c:", "-b:", "-q:", "-codec:", "-filter:"]
                .iter()
                .any(|s| arg.starts_with(s)),
        }
    })
}

pub(super) enum ShortDecode {
    #[cfg(windows)]
    Complete,
    External(Vec<std::ffi::OsString>),
}

pub(super) fn short_decode(args: &[std::ffi::OsString], inline: bool) -> Option<ShortDecode> {
    let mut input = None;
    let mut short = false;
    let mut long_output_seek = false;
    let mut i = 0;
    while i + 1 < args.len() {
        let key = args[i].to_str()?;
        let value = args[i + 1].to_str()?;
        match key {
            "-i" if input.is_none() => input = Some(i),
            "-frames:v" | "-vframes" if input.is_some() && value == "1" => short = true,
            "-t" if input.is_some() && seconds(value).ok()? <= 1.0 => short = true,
            "-ss" => long_output_seek |= input.is_some() && seconds(value).ok()? > 1.0,
            "-loglevel" | "-v" => (),
            "-q:v" | "-crf" | "-preset" | "-pix_fmt" | "-movflags" if input.is_some() => (),
            "-c:v" if input.is_some() && matches!(value, "libx264" | "mjpeg" | "png") => (),
            "-y" | "-n" | "-hide_banner" | "-nostdin" | "-nostats" | "-an" => {
                i += 1;
                continue;
            }
            _ => return None,
        }
        i += 2;
    }
    if !short || i + 1 != args.len() {
        return None;
    }
    let index = input?;
    let p = Path::new(&args[index + 1]);
    if p.metadata().ok()?.len() > 128 * 1024 * 1024 {
        return None;
    }
    let meta = crate::ops::mp4::metadata(p)?;
    let mut video = meta["streams"]
        .as_array()?
        .iter()
        .filter(|s| s["codec_type"] == "video");
    let stream = video.next()?;
    if video.next().is_some()
        || stream["width"].as_u64()? * stream["height"].as_u64()? > 1920 * 1080
    {
        return None;
    }
    #[cfg(windows)]
    if inline
        && stream["constant_rate"] == true
        && stream["pix_fmt"] == "yuv420p"
        && bridge::try_export(args, index).is_some()
    {
        return Some(ShortDecode::Complete);
    }
    #[cfg(not(windows))]
    let _ = inline;
    if long_output_seek {
        return None;
    }
    let mut tuned = Vec::with_capacity(args.len() + 4);
    tuned.extend_from_slice(&args[..index]);
    tuned.extend(["-filter_threads", "1", "-threads:v", "1"].map(Into::into));
    tuned.extend_from_slice(&args[index..]);
    Some(ShortDecode::External(tuned))
}

pub fn run(args: &[String]) -> Result<Output> {
    let mut edit = Edit::default();
    let (mut input, mut output) = (None, None);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-version" | "--version" => {
                return Ok(Output::line(concat!(
                    "ye ffmpeg · image + Windows Media ",
                    env!("CARGO_PKG_VERSION")
                )));
            }
            "-y" => edit.overwrite = true,
            "-hide_banner" | "-n" => {}
            "-loglevel" | "-v" => {
                it.next().context("missing log level")?;
            }
            "-ss" => edit.seek = seconds(it.next().context("missing offset")?)?,
            "-t" => edit.duration = Some(seconds(it.next().context("missing duration")?)?),
            "-vframes" | "-frames:v" => ensure!(
                it.next().is_some_and(|s| s == "1"),
                "only single-frame export supported"
            ),
            "-vf" | "-s" => {
                let value = it.next().context("missing dimensions")?;
                let (a, b) = value
                    .strip_prefix("scale=")
                    .unwrap_or(value)
                    .split_once([':', 'x'])
                    .context("use scale=W:H")?;
                edit.scale = Some((a.parse()?, b.parse()?));
            }
            "-i" => {
                ensure!(input.is_none(), "one input supported");
                input = Some(Path::new(it.next().context("missing input")?));
            }
            _ if arg.starts_with('-') => bail!("unsupported ffmpeg option {arg}"),
            _ => {
                ensure!(output.is_none(), "one output supported");
                output = Some(Path::new(arg));
            }
        }
    }
    let input = input.context("expected -i INPUT")?;
    let output = output.context("expected OUTPUT")?;
    ensure!(
        edit.overwrite || !output.exists(),
        "output exists, use -y to replace"
    );
    ensure!(
        !output.exists() || input.canonicalize()? != output.canonicalize()?,
        "input equals output"
    );
    let ext = output
        .extension()
        .and_then(|s| s.to_str())
        .context("missing output extension")?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let file = tempfile::Builder::new()
        .suffix(&format!(".{ext}"))
        .tempfile_in(parent)?
        .into_temp_path();
    if image::ImageFormat::from_path(input).is_ok() && image::ImageFormat::from_path(output).is_ok()
    {
        edit.image(image::open(input)?, &file)?;
    } else {
        #[cfg(windows)]
        video(&edit, input, &file)?;
        #[cfg(not(windows))]
        bail!("video work requires Windows Media");
    }
    if edit.overwrite {
        file.persist(output)?;
    } else {
        file.persist_noclobber(output)?;
    }
    Ok(Output::line(format!(
        "{} · {} bytes",
        output.display(),
        output.metadata()?.len()
    )))
}

#[cfg(windows)]
fn video(edit: &Edit, src: &Path, dest: &Path) -> Result<()> {
    use windows::{
        Foundation::TimeSpan,
        Media::{
            Editing::{MediaClip, MediaComposition, MediaTrimmingPreference, VideoFramePrecision},
            MediaProperties::{MediaEncodingProfile, VideoEncodingQuality},
            Transcoding::TranscodeFailureReason,
        },
        Storage::{StorageFile, Streams::DataReader},
        Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        core::HSTRING,
    };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let _apartment = Apartment;
    let storage = |p: &Path| -> Result<StorageFile> {
        let path = std::path::absolute(p)?
            .display()
            .to_string()
            .replace('/', "\\");
        Ok(
            StorageFile::GetFileFromPathAsync(&HSTRING::from(path.trim_start_matches(r"\\?\")))?
                .join()?,
        )
    };
    let span = |seconds: f64| TimeSpan {
        Duration: (seconds * 10_000_000.).round() as i64,
    };
    let file = storage(src)?;
    let (clip, (width, height)) = if image::ImageFormat::from_path(src).is_ok() {
        let dimensions = image::image_dimensions(src)?;
        let clip = MediaClip::CreateFromImageFileAsync(&file, span(edit.duration.unwrap_or(1.)))?
            .join()
            .context("decode source image")?;
        (clip, dimensions)
    } else {
        let clip = MediaClip::CreateFromFileAsync(&file)?
            .join()
            .context("decode source video")?;
        let properties = clip.GetVideoEncodingProperties()?;
        (clip, (properties.Width()?, properties.Height()?))
    };
    let (w, h) = edit.dimensions(width, height)?;
    let duration = clip.OriginalDuration()?.Duration;
    let start = span(edit.seek);
    ensure!(start.Duration < duration, "offset exceeds duration");
    let timeline = MediaComposition::new()?;
    timeline.Clips()?.Append(&clip)?;
    if image::ImageFormat::from_path(dest).is_ok() {
        let stream = timeline
            .GetThumbnailAsync(start, w as i32, h as i32, VideoFramePrecision::NearestFrame)?
            .join()?;
        let size = u32::try_from(stream.Size()?)?;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        let loaded = reader.LoadAsync(size)?.join()?;
        let mut bytes = vec![0; loaded as usize];
        reader.ReadBytes(&mut bytes)?;
        return edit.image(image::load_from_memory(&bytes)?, dest);
    }
    ensure!(
        dest.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("mp4")),
        "expected image or MP4"
    );
    clip.SetTrimTimeFromStart(start)?;
    if let Some(len) = edit.duration {
        clip.SetTrimTimeFromEnd(TimeSpan {
            Duration: (duration - start.Duration - span(len).Duration).max(0),
        })?;
    }
    let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)?;
    profile.Video()?.SetWidth(w)?;
    profile.Video()?.SetHeight(h)?;
    let status = timeline
        .RenderToFileWithProfileAsync(&storage(dest)?, MediaTrimmingPreference::Precise, &profile)?
        .join()
        .context("encode MP4")?;
    ensure!(
        status == TranscodeFailureReason::None,
        "media encoding failed: {status:?}"
    );
    Ok(())
}
