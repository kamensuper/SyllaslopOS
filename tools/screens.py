"""Publish QEMU screenshots from CI.

On pull-request runs under GitHub Actions, the screenshots named in
ci-screens.txt are encoded as PNG, uploaded to a temporary image host, and
their links are reported as check-run notices, so a change to the desktop
can be seen from the pull request. Locally, on other runs and for unlisted
names, nothing happens. Publishing is best effort and never fails a test.
"""
import json
import os
from pathlib import Path
import re
import struct
import urllib.request
import zlib

PUBLISH = Path(__file__).with_name("ci-screens.txt")
AGENT = "Mozilla/5.0 (syllaslopos-ci)"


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


def post(url, field, name, data, extra=()):
    boundary = "----syllaslop" + os.urandom(8).hex()
    body = bytearray()
    for key, value in extra:
        body += (f"--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n"
                 f"{value}\r\n").encode()
    body += (f"--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; "
             f"filename=\"{name}.png\"\r\nContent-Type: image/png\r\n\r\n").encode()
    body += data + f"\r\n--{boundary}--\r\n".encode()
    request = urllib.request.Request(
        url, data=bytes(body), method="POST",
        headers={"Content-Type": f"multipart/form-data; boundary={boundary}",
                 "User-Agent": AGENT, "Accept": "*/*"})
    with urllib.request.urlopen(request, timeout=40) as response:
        return response.read().decode().strip()


def uguu(name, data):
    reply = json.loads(post("https://uguu.se/upload", "files[]", name, data))
    return reply["files"][0]["url"]


def tmpfiles(name, data):
    reply = json.loads(post("https://tmpfiles.org/api/v1/upload", "file", name, data))
    page = reply["data"]["url"]
    request = urllib.request.Request(page, headers={"User-Agent": AGENT})
    with urllib.request.urlopen(request, timeout=40) as response:
        html = response.read().decode("utf-8", "replace")
    # The download page links the file under /dl/ with a token.
    found = re.search(r'href="(https://tmpfiles\.org/dl/[^"]+)"', html)
    return found.group(1) if found else page


def catbox(name, data):
    return post("https://catbox.moe/user/api.php", "fileToUpload", name, data,
                extra=(("reqtype", "fileupload"),))


HOSTS = (uguu, tmpfiles, catbox)


def publish(name, ppm):
    """Upload the screenshot `name` if ci-screens.txt lists it, and report
    the link as a check-run notice."""
    if os.environ.get("GITHUB_EVENT_NAME") != "pull_request" or not PUBLISH.exists():
        return
    listed = [word for line in PUBLISH.read_text().splitlines() if not line.lstrip().startswith("#") for word in line.split()]
    if name not in listed:
        return
    data = png(ppm)
    errors = []
    for host in HOSTS:
        try:
            url = host(name, data)
        except Exception as error:
            errors.append(f"{host.__name__}: {error}")
            continue
        if url.startswith("https://") or url.startswith("http://"):
            print(f"::notice title=shot {name}::{url}", flush=True)
            return
        errors.append(f"{host.__name__}: {url[:80]}")
    print(f"::warning title=shot {name}::upload failed: {'; '.join(errors)}", flush=True)
