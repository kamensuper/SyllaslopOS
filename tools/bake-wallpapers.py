#!/usr/bin/env python3
"""Bake the photographic wallpapers in assets/wallpapers into the kernel.

Each JPEG is cropped to 4:3 around a chosen focus point, resized to
1024x768 with Lanczos filtering and reduced to its own 256-colour
palette with Floyd-Steinberg dithering. The kernel then only has to look
pixels up in a palette, and each wallpaper costs 769 KiB instead of 2.3
MiB. Output (committed, so building the kernel needs no Python imaging):

    kernel/desktop/assets/wall-<name>.bin
        b"SWP1", u16 width, u16 height (little endian),
        256 x (r, g, b) palette, width*height palette indices

Requires Pillow. Run `make wallpapers` after changing a source image.
"""
import struct, sys
from pathlib import Path
from PIL import Image, ImageOps, ImageEnhance

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "assets" / "wallpapers"
OUT = ROOT / "kernel" / "desktop" / "assets"
W, H = 1024, 768
# name -> (horizontal, vertical) focus of the crop, and a saturation tweak.
WALLS = {
    "orion": ((0.45, 0.5), 1.05),
    "tatra": ((0.5, 0.55), 1.0),
    "boundary": ((0.5, 0.45), 1.0),
}

def bake(name, focus, sat):
    im = Image.open(SRC / f"{name}.jpg").convert("RGB")
    im = ImageOps.fit(im, (W, H), Image.LANCZOS, centering=focus)
    if sat != 1.0:
        im = ImageEnhance.Color(im).enhance(sat)
    q = im.quantize(256, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.FLOYDSTEINBERG)
    pal = (q.getpalette() + [0] * 768)[:768]
    data = b"SWP1" + struct.pack("<HH", W, H) + bytes(pal) + q.tobytes()
    (OUT / f"wall-{name}.bin").write_bytes(data)
    return len(data)

if __name__ == "__main__":
    for name, (focus, sat) in WALLS.items():
        print(name, bake(name, focus, sat), file=sys.stderr)
