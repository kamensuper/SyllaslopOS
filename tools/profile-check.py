"""Boot one desktop profile and check the guest really runs at its resolution.

The desktop prints `SLC DESKTOP READY WxHxD pointer ps2` on COM1 once it is
up, with the size the framebuffer actually has. This script waits for that
line, takes a QMP screendump and checks three things:

1. the serial line reports the requested resolution (GRUB did not fall back
   to the 1024x768 mode in the gfxpayload list);
2. the screendump has the same width and height;
3. for a profile larger than 1024x768, the area outside the 1024x768 corner
   is painted, not left black (a layout that still assumes 1024x768 fails).

It reuses Guest from console-check.py and does not change that script.
"""
import argparse
import importlib.util
from pathlib import Path
import re
import shlex
import time

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("console_check", HERE / "console-check.py")
console_check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(console_check)

READY = re.compile(rb"SLC DESKTOP READY (\S+) pointer")
# The size every earlier layout assumed.
OLD_W, OLD_H = 1024, 768
BLACK_LIMIT = 0.5


def ppm_size(ppm):
    magic, size, _, _ = ppm.split(b"\n", 3)
    assert magic == b"P6", "screendump is not a binary PPM"
    width, height = map(int, size.split())
    return width, height


def black_outside_corner(ppm, width, height):
    """Fraction of sampled pixels outside the top-left 1024x768 that are pure black."""
    pixels = ppm.split(b"\n", 3)[3]
    total = black = 0
    for y in range(0, height, 4):
        row = pixels[y * width * 3:(y + 1) * width * 3]
        for x in range(0 if y >= OLD_H else OLD_W, width, 4):
            total += 1
            if row[x * 3:x * 3 + 3] == b"\0\0\0":
                black += 1
    return black / total if total else 0.0


def check(guest, resolution):
    wanted_w, wanted_h, _ = map(int, resolution.split("x"))
    try:
        guest.wait_for(b"SLC DESKTOP READY " + resolution.encode() + b" pointer ps2", 0, timeout=90)
    except RuntimeError:
        found = READY.search(bytes(guest.serial_log))
        reported = found.group(1).decode() if found else "nothing"
        raise AssertionError(f"expected {resolution}, the desktop reported {reported}")
    time.sleep(0.5)
    ppm = guest.screen(f"profile-{wanted_w}x{wanted_h}")
    width, height = ppm_size(ppm)
    assert (width, height) == (wanted_w, wanted_h), f"screendump is {width}x{height}, expected {wanted_w}x{wanted_h}"
    if wanted_w > OLD_W or wanted_h > OLD_H:
        fraction = black_outside_corner(ppm, width, height)
        assert fraction < BLACK_LIMIT, (
            f"{fraction:.1%} of the area outside {OLD_W}x{OLD_H} is unpainted black: "
            "the shell still assumes a 1024x768 screen")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--iso", required=True, type=Path)
    parser.add_argument("--resolution", required=True, help="e.g. 1600x900x32")
    parser.add_argument("--memory", default="256M")
    parser.add_argument("--disk", type=Path)
    parser.add_argument("--qemu", nargs=argparse.REMAINDER, required=True)
    options = parser.parse_args()
    folder = options.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    command = options.qemu + [
        "-machine", "pc-i440fx-7.2", "-accel", "tcg", "-cpu", "qemu64", "-m", options.memory,
        "-boot", "d", "-cdrom", str(options.iso.resolve()), "-nic", "none", "-no-reboot",
        "-display", "none", "-monitor", "none", "-serial", "pty", "-qmp", "stdio", "-S",
    ]
    if options.disk:
        command += ["-drive", f"file={options.disk.resolve()},format=raw,if=ide,index=0,snapshot=on"]
    print(shlex.join(command), flush=True)
    guest = console_check.Guest(command, folder)
    try:
        guest.connect()
        guest.wait_for(b"SYLLASLOPOS: x86_64 kernel entry ok", 0, timeout=90)
        check(guest, options.resolution)
        print(f"PASS: desktop boots at {options.resolution} on {options.memory}")
        return 0
    finally:
        guest.close()


if __name__ == "__main__":
    raise SystemExit(main())
