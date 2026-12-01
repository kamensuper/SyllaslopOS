#!/usr/bin/env python3
"""Bake user/font.bin: printable ASCII (32-126) from DejaVu Sans Mono as
8-bit coverage, one W x H cell per glyph, row by row. user/syl.rs draws
it (Canvas::text). Needs Pillow. Output is committed."""
import sys
from PIL import Image, ImageDraw, ImageFont

W, H, SIZE = 7, 14, 12
src = sys.argv[1] if len(sys.argv) > 1 else "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"
out = sys.argv[2] if len(sys.argv) > 2 else "user/font.bin"
font = ImageFont.truetype(src, SIZE)
ascent, _ = font.getmetrics()
data = bytearray()
for code in range(32, 127):
    img = Image.new("L", (W, H), 0)
    ImageDraw.Draw(img).text((0, H - 3 - ascent), chr(code), font=font, fill=255)
    data += img.tobytes()
assert len(data) == 95 * W * H
open(out, "wb").write(data)
print(out, len(data), "bytes")
