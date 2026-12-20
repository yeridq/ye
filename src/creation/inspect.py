import json
import re
import subprocess
import sys
from pathlib import Path


def image(path, target, view):
    from PIL import Image, ImageChops
    lines = []
    with Image.open(path) as source:
        rgba = source.convert("RGBA")
        lines.append(f"{source.format} {source.width}x{source.height} {source.mode}")
        bounds = rgba.getbbox()
        if not bounds:
            raise ValueError("Fully transparent image")
        if not ImageChops.difference(rgba, Image.new("RGBA", rgba.size, rgba.getpixel((0, 0)))).getbbox(alpha_only=False):
            lines.append("uniform image")
        if "A" in source.getbands() or "transparency" in source.info:
            left, top, right, bottom = bounds
            edges = [left, top, source.width - right, source.height - bottom]
            lines.append(f"alpha margins L/T/R/B: {edges}")
            if 0 in edges:
                lines.append("visible pixels touch canvas edge")
        if target:
            rgba.thumbnail((view["width"], view["height"]), Image.Resampling.LANCZOS)
            rgba.save(target)
    return lines


def contact_sheet(frames, stream, threads, target, view):
    indices = sorted({round(i * (frames - 1) / 5) for i in range(6)})
    select = "+".join(f"eq(n\\,{i})" for i in indices)
    w, h = max(2, view["width"] // 3), max(2, view["height"] // 2)
    filters = f"select={select},scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,tile=3x2"
    return ["-map", stream, "-vf", filters, "-threads", threads, "-update", "1", str(target)]


def video(path, target, view):
    lines = []
    probe = subprocess.check_output(["ffprobe", "-v", "error", "-show_streams",
                                     "-show_format", "-of", "json", str(path)])
    info = json.loads(probe)
    stream = next((s for s in info["streams"] if s["codec_type"] == "video"), None)
    if stream is None:
        raise ValueError("No video stream")
    video_id = f'0:{stream["index"]}'
    declared = stream.get("nb_frames", "")
    expected = int(declared) if declared.isdigit() else 0
    threads = str(view["threads"])
    source = ["ffmpeg", "-hide_banner", "-nostdin", "-nostats", "-y", "-threads", threads, "-i", str(path)]
    args = source + ["-progress", "pipe:1", "-map", video_id, "-fps_mode", "passthrough",
                     "-vf", "blackdetect=d=0.15,freezedetect=d=1"]
    audio = next((s for s in info["streams"] if s["codec_type"] == "audio"), None)
    if audio:
        args += ["-map", f'0:{audio["index"]}', "-af", "volumedetect"]
    args += ["-f", "null", "-"]
    if target and expected:
        args += contact_sheet(expected, video_id, threads, target, view)
    result = subprocess.run(args, capture_output=True, check=True)
    counts = re.findall(rb"^frame=\s*(\d+)", result.stdout, re.M)
    if not counts or not (frames := int(counts[-1])):
        raise ValueError("No decodable video frames")
    if target and frames != expected:
        subprocess.run(source + contact_sheet(frames, video_id, threads, target, view), stderr=subprocess.PIPE, check=True)
    duration = float(stream.get("duration", info["format"].get("duration", 0)))
    lines.append(f'{stream["codec_name"]} {stream["pix_fmt"]} {stream["width"]}x{stream["height"]} '
                 f'{frames} frames {stream["avg_frame_rate"]} fps {duration:g}s')
    if audio:
        lines.append(f'{audio["codec_name"]} {audio["channels"]}ch {audio["sample_rate"]} Hz')
    else:
        lines.append("no audio")
    log = result.stderr.decode(errors="replace")
    peak = re.search(r"max_volume: ([-.0-9]+) dB", log)
    if peak:
        level = float(peak[1])
        lines.append(f"audio peak {level} dB" + (" · possible clipping" if level >= 0 else " · near silent" if level < -60 else ""))
    lines.extend(re.findall(r"(?:black_start:|freeze_start: )[^\r\n]+", log)[:6])
    return lines, frames, stream, audio


if __name__ == "__main__":
    config, summary = map(Path, sys.argv[1:])
    options = json.loads(config.read_text("utf-8"))
    path = Path(options["target"]).resolve()
    target = options["screenshot"]
    view = options["view"]
    if target:
        target = Path(target).absolute()
        target.parent.mkdir(parents=True, exist_ok=True)
    if path.suffix.lower() in (".mp4", ".mov", ".mkv", ".webm", ".avi"):
        lines = video(path, target, view)[0]
    else:
        lines = image(path, target, view)
    if target:
        if not target.stat().st_size:
            raise ValueError("Empty screenshot")
        lines.append(str(target))
    text = "\n".join(lines)
    summary.write_text(text, encoding="utf-8")
    print(text)
