#!/usr/bin/env python3
"""Bake user/font.bin: printable ASCII (32-126) from DejaVu Sans Mono as
8-bit coverage, rendered at three real sizes so no size is a scaled-up
bitmap: 7x14, 14x28 and 21x42 cells (12, 24 and 36 px type). The sizes
follow each other in the file, glyphs row by row. user/syl.rs draws it
(Canvas::text, scale 1-3). Needs Pillow. Output is committed."""
import sys
from PIL import Image, ImageDraw, ImageFont

BASE_W, BASE_H, BASE_SIZE = 7, 14, 12
src = sys.argv[1] if len(sys.argv) > 1 else "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"
out = sys.argv[2] if len(sys.argv) > 2 else "user/font.bin"
data = bytearray()
for scale in (1, 2, 3):
    w, h = BASE_W * scale, BASE_H * scale
    font = ImageFont.truetype(src, BASE_SIZE * scale)
    ascent, _ = font.getmetrics()
    for code in range(32, 127):
        img = Image.new("L", (w, h), 0)
        ImageDraw.Draw(img).text((0, h - 3 * scale - ascent), chr(code), font=font, fill=255)
        data += img.tobytes()
assert len(data) == 95 * BASE_W * BASE_H * (1 + 4 + 9)
open(out, "wb").write(data)
print(out, len(data), "bytes")
