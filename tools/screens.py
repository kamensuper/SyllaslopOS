"""Publish QEMU screenshots from CI.

Under GitHub Actions, the screenshots named in ci-screens.txt are encoded
as PNG, uploaded to a temporary (72 hour) image host, and their links are
reported as check-run notices, so a change to the desktop can be seen from
the pull request. Locally, and for unlisted names, nothing happens.
"""
import os
from pathlib import Path
import struct
import urllib.request
import zlib

PUBLISH = Path(__file__).with_name("ci-screens.txt")
PUBLISH_HOST = "https://litterbox.catbox.moe/resources/internals/api.php"


def png(ppm):
    """Encode a binary PPM as an RGB PNG using only the standard library."""
    _, size, _, pixels = ppm.split(b"\n", 3)
    width, height = map(int, size.split())
    stride = width * 3
    raw = bytearray()
    previous = bytes(stride)
    cost = lambda data: sum(v if v < 128 else 256 - v for v in data)
    for y in range(height):
        row = pixels[y * stride:(y + 1) * stride]
        sub = bytes((row[i] - (row[i - 3] if i >= 3 else 0)) & 255 for i in range(stride))
        up = bytes((a - b) & 255 for a, b in zip(row, previous))
        kind, data = min(((1, sub), (2, up)), key=lambda item: cost(item[1]))
        raw.append(kind)
        raw += data
        previous = row

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(bytes(raw), 9)) + chunk(b"IEND", b""))


def upload(name, data):
    """Post a PNG to a temporary (72 hour) image host and return its URL."""
    boundary = "----syllaslop" + os.urandom(8).hex()
    body = bytearray()
    for key, value in (("reqtype", "fileupload"), ("time", "72h")):
        body += (f"--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n"
                 f"{value}\r\n").encode()
    body += (f"--{boundary}\r\nContent-Disposition: form-data; name=\"fileToUpload\"; "
             f"filename=\"{name}.png\"\r\nContent-Type: image/png\r\n\r\n").encode()
    body += data + f"\r\n--{boundary}--\r\n".encode()
    request = urllib.request.Request(
        PUBLISH_HOST, data=bytes(body), method="POST",
        headers={"Content-Type": f"multipart/form-data; boundary={boundary}",
                 "User-Agent": "syllaslopos-ci"})
    with urllib.request.urlopen(request, timeout=40) as response:
        return response.read().decode().strip()


def publish(name, ppm):
    """Under GitHub Actions, publish the screenshots named in ci-screens.txt
    and report each link as a check-run notice."""
    if os.environ.get("GITHUB_ACTIONS") != "true" or not PUBLISH.exists():
        return
    if name not in PUBLISH.read_text().split():
        return
    try:
        url = upload(name, png(ppm))
    except Exception as error:  # Publishing is best effort; the test goes on.
        print(f"::warning title=shot {name}::upload failed: {error}", flush=True)
        return
    print(f"::notice title=shot {name}::{url}", flush=True)
