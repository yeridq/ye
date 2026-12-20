use h264_reader::{avcc::AvcDecoderConfigurationRecord, nal::sps::ChromaFormat};
use mp4parse::{AudioCodecSpecific, CodecType, SampleEntry, VideoCodecSpecific};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

fn header(file: &mut File, len: u64) -> Option<Vec<u8>> {
    let mut index = Vec::new();
    let mut pos = 0u64;
    let mut media = false;
    let mut movie = false;
    for _ in 0..256 {
        if pos == len {
            break;
        }
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut head = [0u8; 8];
        file.read_exact(&mut head).ok()?;
        let (size, header_size) = match u32::from_be_bytes(head[..4].try_into().ok()?) {
            0 => (len - pos, 8),
            1 => {
                let mut ext = [0; 8];
                file.read_exact(&mut ext).ok()?;
                (u64::from_be_bytes(ext), 16)
            }
            n => (n as u64, 8),
        };
        if size < header_size || size > len - pos {
            return None;
        }
        match &head[4..] {
            b"ftyp" | b"moov" => {
                if size > 32 * 1024 * 1024 || header_size != 8 {
                    return None;
                }
                if &head[4..] == b"ftyp" {
                    if !index.is_empty() || size > 4096 {
                        return None;
                    }
                } else {
                    if index.is_empty() || movie {
                        return None;
                    }
                    movie = true;
                }
                index.extend_from_slice(&head);
                let from = index.len();
                index.resize(from + size as usize - 8, 0);
                file.read_exact(&mut index[from..]).ok()?;
            }
            b"mdat" => media = true,
            b"free" | b"skip" | b"wide" => (),
            _ => return None,
        }
        pos += size;
    }
    (media && movie && pos == len).then_some(index)
}

fn ratio(mut n: u64, mut d: u64) -> String {
    let (a, b) = (n, d);
    while d != 0 {
        (n, d) = (d, n % d);
    }
    format!("{}/{}", a / n, b / n)
}

fn pixel_format(config: &[u8], w: u16, h: u16) -> Option<&'static str> {
    let avc = AvcDecoderConfigurationRecord::try_from(config).ok()?;
    if avc.num_of_sequence_parameter_sets() != 1 {
        return None;
    }
    let ctx = avc.create_context().ok()?;
    let s = ctx.sps().next()?;
    if s.pixel_dimensions().ok()? != (w.into(), h.into()) {
        return None;
    }
    let full = s
        .vui_parameters
        .as_ref()
        .and_then(|v| v.video_signal_type.as_ref())
        .is_some_and(|v| v.video_full_range_flag);
    if s.chroma_info.bit_depth_luma_minus8 != s.chroma_info.bit_depth_chroma_minus8 {
        return None;
    }
    Some(
        match (
            &s.chroma_info.chroma_format,
            s.chroma_info.bit_depth_luma_minus8,
            full,
        ) {
            (ChromaFormat::YUV420, 0, false) => "yuv420p",
            (ChromaFormat::YUV420, 0, true) => "yuvj420p",
            (ChromaFormat::YUV422, 0, false) => "yuv422p",
            (ChromaFormat::YUV420, 2, false) => "yuv420p10le",
            _ => return None,
        },
    )
}

pub(crate) fn metadata(path: &Path) -> Option<Value> {
    if !matches!(
        path.extension()?.to_str()?.to_ascii_lowercase().as_str(),
        "mp4" | "m4v" | "m4a" | "mov"
    ) {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let index = header(&mut file, size)?;
    let ctx = mp4parse::read_mp4(&mut &index[..]).ok()?;
    let scale = ctx.timescale?.0;
    if scale == 0 || ctx.mvex.is_some() || !ctx.psshs.is_empty() || ctx.tracks.is_empty() {
        return None;
    }
    let mut streams = Vec::new();
    let mut duration = 0;
    for (i, t) in ctx.tracks.iter().enumerate() {
        let ticks = t.duration?.0;
        let hz = t.timescale?.0;
        let span = t.tkhd.as_ref()?.duration;
        if span == 0
            || hz == 0
            || ticks == 0
            || t.looped == Some(true)
            || t.empty_duration.is_some_and(|v| v.0 != 0)
        {
            return None;
        }
        let samples = &t.stts.as_ref()?.samples;
        let count = samples
            .iter()
            .try_fold(0u64, |acc, s| acc.checked_add(s.sample_count as u64))?;
        let sizes = t.stsz.as_ref()?;
        let bytes = if sizes.sample_size == 0 {
            if sizes.sample_sizes.len() as u64 != count {
                return None;
            }
            sizes
                .sample_sizes
                .iter()
                .map(|&v| u64::from(v))
                .sum::<u64>()
        } else {
            count.checked_mul(u64::from(sizes.sample_size))?
        };
        if count == 0 || bytes > size {
            return None;
        }
        let bit_rate = (bytes as u128 * 8 * hz as u128 / ticks as u128).to_string();
        let shown = (span as f64 / scale as f64).min(ticks as f64 / hz as f64);
        let mut stream = json!({"index":i,"duration":format!("{shown:.6}"),"bit_rate":bit_rate});
        let [entry] = &t.stsd.as_ref()?.descriptions[..] else {
            return None;
        };
        match entry {
            SampleEntry::Video(v)
                if v.codec_type == CodecType::H264 && v.protection_info.is_empty() =>
            {
                let VideoCodecSpecific::AVCConfig(cfg) = &v.codec_specific else {
                    return None;
                };
                if (span as f64 / scale as f64 - ticks as f64 / hz as f64).abs()
                    > 1.0 / scale as f64
                {
                    return None;
                }
                stream["codec_type"] = json!("video");
                stream["codec_name"] = json!("h264");
                stream["constant_rate"] = json!(
                    samples.len() == 1
                        && samples[0].sample_delta > 0
                        && u64::from(samples[0].sample_delta) * count == ticks
                );
                stream["width"] = json!(v.width);
                stream["height"] = json!(v.height);
                stream["pix_fmt"] = json!(pixel_format(cfg, v.width, v.height)?);
                stream["nb_frames"] = json!(count.to_string());
                stream["avg_frame_rate"] = json!(ratio(count.checked_mul(hz)?, ticks));
            }
            SampleEntry::Audio(a)
                if a.codec_type == CodecType::AAC && a.protection_info.is_empty() =>
            {
                let AudioCodecSpecific::ES_Descriptor(desc) = &a.codec_specific else {
                    return None;
                };
                if desc.audio_object_type != Some(2) {
                    return None;
                }
                stream["codec_type"] = json!("audio");
                stream["codec_name"] = json!("aac");
                stream["sample_rate"] = json!(desc.audio_sample_rate?.to_string());
                stream["channels"] = json!(desc.audio_channel_count?);
            }
            _ => return None,
        }
        streams.push(stream);
        duration = duration.max(span);
    }
    let micros = (duration as u128 * 1_000_000 + scale as u128 / 2) / scale as u128;
    if micros == 0 {
        return None;
    }
    Some(
        json!({"streams":streams,"format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":format!("{:.6}",micros as f64/1e6),"size":size.to_string(),"bit_rate":(size as u128*8_000_000/micros).to_string()}}),
    )
}
