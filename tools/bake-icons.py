#!/usr/bin/env python3
"""Bake the desktop icons into the raw RGBA table the kernel embeds.

Reads assets/icons/tango/<name>-16.png and <name>-32.png for each name in
ORDER (the order of the `Icon` variants that use bitmaps in
kernel/desktop/icons.rs) and writes kernel/desktop/assets/icons.bin: for
each icon, 16x16 then 32x32 pixels, 4 bytes each (R, G, B, straight
alpha), rows top to bottom. PNG decoding uses only the standard library,
so the build needs no extra packages. Run `make icons` after changing an
icon; the output is committed like the baked font outlines.
"""
import struct
import sys
import zlib
from pathlib import Path

ORDER = ["computer", "terminal", "calculator", "clock", "appearance", "about", "games", "restart", "shutdown", "browser", "folder", "textfile", "audiofile", "htmlfile", "files", "editor", "media", "imagefile", "viewer"]
SIZES = [16, 32]


def decode(path):
    data = path.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        sys.exit(f"{path}: not a PNG")
    pos, idat, palette, trns = 8, b"", None, None
    while pos < len(data):
        (length,) = struct.unpack(">I", data[pos : pos + 4])
        kind = data[pos + 4 : pos + 8]
        body = data[pos + 8 : pos + 8 + length]
        if kind == b"IHDR":
            width, height, depth, colour, _, _, interlace = struct.unpack(">IIBBBBB", body)
        elif kind == b"PLTE":
            palette = body
        elif kind == b"tRNS":
            trns = body
        elif kind == b"IDAT":
            idat += body
        pos += 12 + length
    if depth != 8 or interlace != 0 or colour not in (2, 3, 6):
        sys.exit(f"{path}: needs 8-bit, non-interlaced RGB, RGBA or indexed")
    channels = {2: 3, 3: 1, 6: 4}[colour]
    stride = width * channels
    raw = zlib.decompress(idat)
    rows, prev, at = [], bytearray(stride), 0
    for _ in range(height):
        kind = raw[at]
        line = bytearray(raw[at + 1 : at + 1 + stride])
        at += 1 + stride
        for i in range(stride):
            a = line[i - channels] if i >= channels else 0
            b = prev[i]
            c = prev[i - channels] if i >= channels else 0
            if kind == 1:
                line[i] = (line[i] + a) & 255
            elif kind == 2:
                line[i] = (line[i] + b) & 255
            elif kind == 3:
                line[i] = (line[i] + (a + b) // 2) & 255
            elif kind == 4:
                pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        rows.append(line)
        prev = line
    out = bytearray()
    for line in rows:
        for x in range(width):
            if colour == 6:
                out += line[x * 4 : x * 4 + 4]
            elif colour == 2:
                out += line[x * 3 : x * 3 + 3] + b"\xff"
            else:
                index = line[x]
                alpha = trns[index] if trns and index < len(trns) else 255
                out += palette[index * 3 : index * 3 + 3] + bytes([alpha])
    return width, height, bytes(out)


def main():
    root = Path(__file__).resolve().parent.parent
    source = root / "assets" / "icons" / "tango"
    table = bytearray()
    for name in ORDER:
        for size in SIZES:
            path = source / f"{name}-{size}.png"
            width, height, pixels = decode(path)
            if (width, height) != (size, size):
                sys.exit(f"{path}: expected {size}x{size}, got {width}x{height}")
            table += pixels
    target = root / "kernel" / "desktop" / "assets" / "icons.bin"
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(table)
    print(f"{target.relative_to(root)}: {len(ORDER)} icons, {len(table)} bytes")


if __name__ == "__main__":
    main()
