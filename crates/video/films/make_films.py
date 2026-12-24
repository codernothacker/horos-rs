"""Makes the films of this folder. All of it is made up.

Run with numpy: python -I make_films.py FFMPEG FOLDER

160 x 90 pixels, 60 frames. The top row of eight fields shows the number of
the frame in binary, white for 1, the highest bit at the left. Below are
colours that move.

NAME.grid is what ffmpeg decodes: for each frame the mean red, green and blue
of 8 x 5 fields of 20 x 18 pixels, in rows. nv12.nv12 and nv12.grid are one
frame before and after the conversion to RGB, for a test without a decoder.
"""

import subprocess
import sys
from pathlib import Path

import numpy as np

WIDTH, HEIGHT, FRAMES = 160, 90, 60
ffmpeg, folder = sys.argv[1], Path(sys.argv[2])


def run(arguments, data=None):
    command = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *arguments]
    return subprocess.run(command, input=data, capture_output=True, check=True).stdout


def frame(n):
    y, x = np.mgrid[0:HEIGHT, 0:WIDTH]
    phase = 2 * np.pi * n / FRAMES
    r = 128 + 90 * np.sin(x / 25 + phase)
    g = 128 + 90 * np.cos(y / 18 - phase)
    b = 128 + 90 * np.sin((x + y) / 40 + 2 * phase)
    out = np.stack([r, g, b], -1)
    for bit in range(8):
        out[:18, bit * 20 : bit * 20 + 20] = 235 if n >> (7 - bit) & 1 else 20
    return out.round().astype("u1")


raw = b"".join(frame(n).tobytes() for n in range(FRAMES))
BT709 = ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"]
H264 = ["-c:v", "libx264", "-preset", "veryslow", "-crf", "20", "-g", "24", "-bf", "3"]
MPEG2 = ["-c:v", "mpeg2video", "-q:v", "3", "-g", "12", "-bf", "2"]
HEVC = ["-c:v", "libx265", "-crf", "22", "-tag:v", "hvc1"]
HEVC += ["-x265-params", "log-level=error:keyint=24:info=0"]
FILMS = [
    ("h264_25.mp4", "25", H264, "bt601"),
    ("h264_29.mp4", "30000/1001", [*H264, *BT709], "bt709"),
    ("h264_25.ts", "25", H264, "bt601"),
    ("mpeg2_25.ts", "25", MPEG2, "bt601"),
    ("mpeg2_29.mpg", "30000/1001", [*MPEG2, "-f", "vob"], "bt601"),
    ("hevc_25.mp4", "25", HEVC, "bt601"),
    ("hevc_25.ts", "25", ["-c:v", "libx265", *HEVC[-2:], "-crf", "22"], "bt601"),
]
SCALE = "flags=accurate_rnd+full_chroma_int+full_chroma_inp+bitexact"


def grid(rgb):
    fields = np.frombuffer(rgb, "u1").reshape(-1, 5, 18, 8, 20, 3)
    return fields.mean(axis=(2, 4)).round().astype("u1").tobytes()


for name, rate, options, matrix in FILMS:
    path = folder / name
    source = ["-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{WIDTH}x{HEIGHT}", "-r", rate]
    scale = f"scale=out_color_matrix={matrix}:out_range=tv:{SCALE},format=yuv420p"
    exact = ["-map_metadata", "-1", "-fflags", "+bitexact", "-flags:v", "+bitexact"]
    run([*source, "-i", "-", "-vf", scale, *options, *exact, str(path)], raw)
    back = f"scale=in_color_matrix={matrix}:in_range=tv:{SCALE},format=rgb24"
    rgb = run(["-i", str(path), "-vf", back, "-fps_mode", "passthrough", "-f", "rawvideo", "-"])
    assert len(rgb) == len(raw), (name, len(rgb))
    numbers = np.frombuffer(grid(rgb), "u1").reshape(FRAMES, 5, 8, 3)[:, 0, :, 1] > 128
    assert [int("".join("01"[int(b)] for b in n), 2) for n in numbers] == list(range(FRAMES))
    (folder / f"{name}.grid").write_bytes(grid(rgb))
    print(name, path.stat().st_size)

one = ["-i", str(folder / "h264_25.mp4"), "-frames:v", "1"]
(folder / "nv12.nv12").write_bytes(run([*one, "-pix_fmt", "nv12", "-f", "rawvideo", "-"]))
back = f"scale=in_color_matrix=bt601:in_range=tv:{SCALE},format=rgb24"
(folder / "nv12.grid").write_bytes(grid(run([*one, "-vf", back, "-f", "rawvideo", "-"])))
