import subprocess
from fractions import Fraction
from pathlib import Path
from uuid import uuid4


def encode(frames, size, fps, output, wav=None, threads=3, *, verify=False):
    width, height = size
    rate = Fraction(str(fps))
    if rate <= 0:
        raise ValueError("Expected a positive frame rate")
    output = Path(output).resolve()
    if wav is not None and Path(wav).resolve() == output:
        raise ValueError("Use a video output separate from the audio source")
    sheet = None
    if verify and verify is not True:
        sheet = Path(verify).resolve()
        if sheet.suffix.lower() != ".png" or sheet == output or (wav and sheet == Path(wav).resolve()):
            raise ValueError("Use a separate PNG for the contact sheet")
        sheet.parent.mkdir(parents=True, exist_ok=True)
    path = output.with_name(".ye-" + uuid4().hex + ".mp4")
    muxed = path.with_suffix(".audio.mp4")
    preview = sheet.with_name(path.stem + ".png") if sheet else None
    try:
        args = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-f", "rawvideo",
                "-pix_fmt", "rgb24", "-s", f"{width}x{height}", "-r", str(fps), "-i", "-"]
        args.extend(["-c:v", "libx264", "-threads", str(threads), "-crf", "17",
                     "-pix_fmt", "yuv420p", "-movflags", "+faststart", str(path)])
        count = 0
        with subprocess.Popen(args, stdin=subprocess.PIPE) as proc:
            try:
                for frame in frames:
                    rgb = memoryview(frame).cast("B")
                    if rgb.nbytes != width * height * 3:
                        raise ValueError(f"Wrong frame size at frame {count}")
                    proc.stdin.write(rgb)
                    count += 1
                proc.stdin.close()
            except BaseException:
                proc.kill()
                raise
        if not count or proc.returncode:
            raise RuntimeError(f"Encoder failed after {count} frames, exit {proc.returncode}")
        final = path
        if wav is not None:
            samples = round(count * 48000 / rate)
            subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin",
                            "-i", str(path), "-i", str(wav), "-map", "0:v", "-map", "1:a:0",
                            "-c:v", "copy", "-af", f"aresample=48000,apad,atrim=end_sample={samples}",
                            "-c:a", "aac", "-ac", "2", "-threads", str(threads),
                            "-movflags", "+faststart", str(muxed)], check=True)
            final = muxed
        report = f"{count} frames, {width}x{height} at {fps} fps"
        if verify:
            from ye_inspect import video
            lines, actual, stream, audio = video(final, preview, dict(width=960, height=360, threads=threads))
            if (actual, stream["width"], stream["height"], stream["codec_name"], stream["pix_fmt"]) != (
                    count, width, height, "h264", "yuv420p"):
                raise ValueError("Unexpected video output: " + lines[0])
            if abs(Fraction(stream["avg_frame_rate"]) - rate) > 0.001:
                raise ValueError("Unexpected frame rate: " + lines[0])
            duration = float(count / rate)
            if abs(float(stream["duration"]) - duration) > 0.001:
                raise ValueError("Unexpected video duration: " + lines[0])
            if wav is not None and (not audio or audio["codec_name"] != "aac" or
                                    audio["channels"] != 2 or int(audio["sample_rate"]) != 48000):
                raise ValueError("Expected stereo AAC at 48000 Hz")
            if audio and abs(float(audio["duration"]) - duration) > 1024 / 48000:
                raise ValueError("Audio and video durations differ by more than an AAC frame")
            if sheet:
                if not preview.stat().st_size:
                    raise ValueError("Empty contact sheet")
                preview.replace(sheet)
                lines.append(str(sheet))
            report = " · ".join(lines)
        final.replace(output)
        print(f"{output.name}: {report}")
    finally:
        path.unlink(missing_ok=True)
        muxed.unlink(missing_ok=True)
        if preview:
            preview.unlink(missing_ok=True)
