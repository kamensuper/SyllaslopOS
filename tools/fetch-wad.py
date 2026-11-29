"""Fetch Freedoom (Phase 1) for the desktop's DOOM, verified by SHA-256.

    python3 tools/fetch-wad.py OUTPUT.wad

Freedoom is free content under a BSD-style licence, a complete
replacement for DOOM's game data: https://freedoom.github.io/
The download is skipped if OUTPUT already holds the right file. A failed
download leaves no OUTPUT and exits 0 with a warning, so an offline build
still produces an image; DOOM then explains in its window what is missing.
"""
import hashlib
import io
import os
import sys
import urllib.request
import zipfile

URL = "https://github.com/freedoom/freedoom/releases/download/v0.13.0/freedoom-0.13.0.zip"
ZIP_SHA256 = "3f9b264f3e3ce503b4fb7f6bdcb1f419d93c7b546f4df3e874dd878db9688f59"
MEMBER = "freedoom-0.13.0/freedoom1.wad"
WAD_SHA256 = "7323bcc168c5a45ff10749b339960e98314740a734c30d4b9f3337001f9e703d"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def main():
    output = sys.argv[1]
    if os.path.exists(output):
        with open(output, "rb") as handle:
            if digest(handle.read()) == WAD_SHA256:
                return 0
    try:
        with urllib.request.urlopen(URL, timeout=120) as response:
            archive = response.read()
    except OSError as error:
        print(f"fetch-wad: warning: could not download Freedoom: {error}", file=sys.stderr)
        return 0
    if digest(archive) != ZIP_SHA256:
        print("fetch-wad: error: the Freedoom archive has the wrong checksum", file=sys.stderr)
        return 1
    wad = zipfile.ZipFile(io.BytesIO(archive)).read(MEMBER)
    if digest(wad) != WAD_SHA256:
        print("fetch-wad: error: freedoom1.wad has the wrong checksum", file=sys.stderr)
        return 1
    os.makedirs(os.path.dirname(output) or ".", exist_ok=True)
    temporary = output + ".part"
    with open(temporary, "wb") as handle:
        handle.write(wad)
    os.replace(temporary, output)
    print(f"fetch-wad: {output} ({len(wad)} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
