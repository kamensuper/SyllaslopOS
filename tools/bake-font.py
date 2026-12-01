#!/usr/bin/env python3
"""Bake the proportional interface font (DejaVu Sans, regular and bold)
into anti-aliased glyph bitmaps for the desktop.

Output (committed): kernel/desktop/assets/sans.bin
    b"SFN1", u8 face count, then per face:
        u8 line height, u8 ascent,
        95 glyphs (ASCII 32..126): u8 advance, i8 left bearing,
        u8 top (rows below the line top), u8 width, u8 height,
        u32 offset into this face's coverage bytes (little endian),
        u32 coverage length, coverage bytes (one 0..255 value per pixel).

Requires Pillow. Run `make font` after changing the size or the faces.
"""
import struct
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
FACES = [("DejaVuSans.ttf", 12), ("DejaVuSans-Bold.ttf", 12)]

def face(path, size):
    font = ImageFont.truetype(str(ROOT / "assets" / "fonts" / path), size)
    ascent, descent = font.getmetrics()
    line = ascent + descent
    head, cover = b"", bytearray()
    for code in range(32, 127):
        ch = chr(code)
        advance = round(font.getlength(ch))
        box = font.getbbox(ch)  # relative to the drawing origin (top of ascent)
        if box[2] <= box[0] or box[3] <= box[1]:
            head += struct.pack("<BbBBBI", advance, 0, 0, 0, 0, len(cover))
            continue
        w, h = box[2] - box[0], box[3] - box[1]
        im = Image.new("L", (w, h), 0)
        ImageDraw.Draw(im).text((-box[0], -box[1]), ch, font=font, fill=255)
        head += struct.pack("<BbBBBI", advance, box[0], box[1], w, h, len(cover))
        cover += im.tobytes()
    return struct.pack("<BB", line, ascent) + head + struct.pack("<I", len(cover)) + bytes(cover)

if __name__ == "__main__":
    out = b"SFN1" + bytes([len(FACES)]) + b"".join(face(p, s) for p, s in FACES)
    (ROOT / "kernel" / "desktop" / "assets" / "sans.bin").write_bytes(out)
    print(len(out), "bytes")
