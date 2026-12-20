import subprocess
import sys
import zlib
from pathlib import Path

import numpy as np

width, height, count = 184, 248, 303
video = subprocess.check_output([
    "ffmpeg", "-v", "error", "-i", sys.argv[1], "-an",
    "-vf", f"scale={width}:{height}:flags=area,format=rgb24",
    "-f", "rawvideo", "-"
])
pixels = np.frombuffer(video, np.uint8).reshape(count, height, width, 3).astype(np.int16)
red, green, blue = np.moveaxis(pixels, -1, 0)
pink = (red - green > 12) & (blue - green > 1)
value = np.maximum(red, green)
intensity = np.clip((value - 10 + 4) // 8, 0, 31)
intensity[value < 22] = 0
packed = intensity | ((pink & (intensity > 0)) << 5)
Path(__file__).with_name("wings.bin").write_bytes(zlib.compress(packed.astype(np.uint8).tobytes(), 9))
